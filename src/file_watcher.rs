use std::collections::{BTreeSet, HashSet};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const COALESCE_WINDOW: Duration = Duration::from_millis(8);

pub fn trace_directory_refresh(message: &str) {
    let Some(path) = std::env::var_os("KITE_FILE_WATCH_TRACE") else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{message}");
    }
}

struct CoalescerState {
    pending: Vec<PathBuf>,
    pending_set: HashSet<PathBuf>,
    dispatching: bool,
    cooldown_until: Instant,
    closed: bool,
}

struct CoalescerShared {
    state: Mutex<CoalescerState>,
    ready: Condvar,
    callback: Mutex<Box<dyn FnMut(Vec<PathBuf>) + Send + 'static>>,
}

impl CoalescerShared {
    fn new(on_change: impl FnMut(Vec<PathBuf>) + Send + 'static) -> Self {
        Self {
            state: Mutex::new(CoalescerState {
                pending: Vec::new(),
                pending_set: HashSet::new(),
                dispatching: false,
                cooldown_until: Instant::now(),
                closed: false,
            }),
            ready: Condvar::new(),
            callback: Mutex::new(Box::new(on_change)),
        }
    }

    fn accept(&self, paths: Vec<PathBuf>) {
        let paths = unique_paths(paths);
        if paths.is_empty() {
            return;
        }

        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            return;
        }
        if !state.dispatching && state.pending.is_empty() && Instant::now() >= state.cooldown_until
        {
            state.dispatching = true;
            drop(state);
            self.invoke(paths);
            self.finish_dispatch();
            return;
        }

        for path in paths {
            if state.pending_set.insert(path.clone()) {
                state.pending.push(path);
            }
        }
        self.ready.notify_one();
    }

    fn run(self: Arc<Self>) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if state.closed {
                return;
            }

            if !state.dispatching && !state.pending.is_empty() {
                let now = Instant::now();
                if state.cooldown_until > now {
                    let wait = state.cooldown_until.duration_since(now);
                    let (next, _) = self
                        .ready
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|error| error.into_inner());
                    state = next;
                    continue;
                }

                let paths = std::mem::take(&mut state.pending);
                state.pending_set.clear();
                state.dispatching = true;
                drop(state);
                self.invoke(paths);
                self.finish_dispatch();
                state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                continue;
            }

            state = self
                .ready
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn invoke(&self, paths: Vec<PathBuf>) {
        // Invalidate typed caches once per coalesced batch instead of once per raw OS event.
        crate::fs::invalidate_directory_cache_for_paths(&paths);
        for path in &paths {
            crate::vcs::invalidate_vcs_cache_for_path(path);
        }
        let mut callback = self
            .callback
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        callback(paths);
    }

    fn finish_dispatch(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.dispatching = false;
        state.cooldown_until = Instant::now() + COALESCE_WINDOW;
        self.ready.notify_all();
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.closed = true;
        state.pending.clear();
        state.pending_set.clear();
        self.ready.notify_all();
    }
}

struct Coalescer {
    shared: Arc<CoalescerShared>,
    worker: Option<JoinHandle<()>>,
}

impl Coalescer {
    fn new(
        on_change: impl FnMut(Vec<PathBuf>) + Send + 'static,
    ) -> Result<(Self, Arc<CoalescerShared>), String> {
        let shared = Arc::new(CoalescerShared::new(on_change));
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("kite-directory-watch".to_string())
            .spawn(move || worker_shared.run())
            .map_err(|error| format!("cannot start directory watch coalescer: {error}"))?;
        Ok((
            Self {
                shared: Arc::clone(&shared),
                worker: Some(worker),
            },
            shared,
        ))
    }
}

impl Drop for Coalescer {
    fn drop(&mut self) {
        self.shared.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

enum WatcherCommand {
    SetPaths(Vec<PathBuf>),
    Shutdown,
}

/// Owns the platform watcher on a dedicated worker thread. Path probing,
/// canonicalization, and watch registration can touch slow network or removable
/// volumes, so UI callers only enqueue a reconciliation request.
pub struct DirectoryWatcher {
    commands: Sender<WatcherCommand>,
    watched_paths: Arc<Mutex<BTreeSet<PathBuf>>>,
    worker: Option<JoinHandle<()>>,
    _coalescer: Coalescer,
}

impl DirectoryWatcher {
    pub fn new(on_change: impl FnMut(Vec<PathBuf>) + Send + 'static) -> Result<Self, String> {
        let (coalescer, shared) = Coalescer::new(on_change)?;
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let (commands, command_rx) = mpsc::channel::<WatcherCommand>();
        let watched_paths = Arc::new(Mutex::new(BTreeSet::new()));
        let worker_watched = Arc::clone(&watched_paths);

        let worker = thread::Builder::new()
            .name("kite-directory-watch-config".to_string())
            .spawn(move || {
                let watcher =
                    notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                        let Ok(event) = result else {
                            return;
                        };
                        if matches!(event.kind, EventKind::Access(_)) {
                            return;
                        }
                        shared.accept(event.paths);
                    });
                let mut watcher = match watcher {
                    Ok(watcher) => {
                        let _ = ready_tx.send(Ok(()));
                        watcher
                    }
                    Err(error) => {
                        let _ =
                            ready_tx.send(Err(format!("cannot start directory watcher: {error}")));
                        return;
                    }
                };
                let mut registered = BTreeSet::new();
                while let Ok(mut command) = command_rx.recv() {
                    while let Ok(next) = command_rx.try_recv() {
                        match next {
                            WatcherCommand::Shutdown => {
                                command = WatcherCommand::Shutdown;
                                break;
                            }
                            WatcherCommand::SetPaths(_) => command = next,
                        }
                    }
                    match command {
                        WatcherCommand::SetPaths(paths) => {
                            reconcile_paths(&mut watcher, &mut registered, paths);
                            *worker_watched
                                .lock()
                                .unwrap_or_else(|error| error.into_inner()) = registered.clone();
                        }
                        WatcherCommand::Shutdown => break,
                    }
                }
            })
            .map_err(|error| format!("cannot start directory watch worker: {error}"))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                watched_paths,
                worker: Some(worker),
                _coalescer: coalescer,
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                let _ = worker.join();
                Err("directory watch worker exited during initialization".to_string())
            }
        }
    }

    pub fn set_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let _ = self
            .commands
            .send(WatcherCommand::SetPaths(paths.into_iter().collect()));
    }

    pub fn clear(&mut self) {
        self.set_paths(std::iter::empty());
    }

    pub fn rearm_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.set_paths(paths);
    }

    pub fn watched_paths(&self) -> impl Iterator<Item = PathBuf> {
        self.watched_paths
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
    }
}

impl Drop for DirectoryWatcher {
    fn drop(&mut self) {
        let _ = self.commands.send(WatcherCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn reconcile_paths(
    watcher: &mut RecommendedWatcher,
    registered: &mut BTreeSet<PathBuf>,
    paths: Vec<PathBuf>,
) {
    let desired = paths
        .into_iter()
        .filter(|path| path.is_dir())
        .map(|path| path.canonicalize().unwrap_or(path))
        .collect::<BTreeSet<_>>();

    let removed = registered.difference(&desired).cloned().collect::<Vec<_>>();
    for path in removed {
        let _ = watcher.unwatch(&path);
        registered.remove(&path);
    }

    for path in desired {
        if registered.contains(&path) {
            continue;
        }
        if watcher.watch(&path, RecursiveMode::NonRecursive).is_ok() {
            registered.insert(path);
        }
    }
}

fn unique_paths(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn wait_until_watched(watcher: &DirectoryWatcher, directory: &Path) {
        let expected = directory
            .canonicalize()
            .unwrap_or_else(|_| directory.to_path_buf());
        for _ in 0..200 {
            if watcher.watched_paths().any(|path| path == expected) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("directory watcher did not register {}", expected.display());
    }

    fn temporary_directory(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "kite-directory-watcher-{label}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn reports_immediate_directory_changes() {
        let directory = temporary_directory("immediate");
        fs::create_dir_all(&directory).expect("create watched directory");

        let (sender, receiver) = mpsc::channel();
        let mut watcher = DirectoryWatcher::new(move |_| {
            let _ = sender.send(());
        })
        .expect("create directory watcher");
        watcher.set_paths([directory.clone()]);
        wait_until_watched(&watcher, &directory);
        fs::write(directory.join("created.txt"), b"created").expect("create watched file");

        let changed = receiver.recv_timeout(Duration::from_secs(5)).is_ok();
        watcher.clear();
        fs::remove_dir_all(&directory).expect("remove watched directory");
        assert!(changed, "directory watcher did not report file creation");
    }

    #[test]
    fn coalesces_trailing_duplicates_without_dropping_paths() {
        let (sender, receiver) = mpsc::channel();
        let (coalescer, shared) = Coalescer::new(move |paths| {
            let _ = sender.send(paths);
        })
        .expect("create coalescer");

        let root = PathBuf::from("/tmp/kite-watch-coalescer");
        let first = root.join("first");
        let second = root.join("second");
        shared.accept(vec![first.clone(), first.clone()]);
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Ok(vec![first.clone()])
        );

        shared.accept(vec![second.clone(), first.clone()]);
        shared.accept(vec![second.clone()]);
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Ok(vec![second, first])
        );
        assert!(receiver.recv_timeout(Duration::from_millis(30)).is_err());
        drop(coalescer);
    }

    #[test]
    #[ignore = "manual watcher latency and burst-coalescing measurement"]
    fn manual_watch_latency_and_burst_benchmark() {
        let directory = temporary_directory("benchmark");
        fs::create_dir_all(&directory).expect("create watched directory");
        let (sender, receiver) = mpsc::channel();
        let mut watcher = DirectoryWatcher::new(move |paths| {
            let _ = sender.send((Instant::now(), paths));
        })
        .expect("create directory watcher");
        watcher.set_paths([directory.clone()]);
        wait_until_watched(&watcher, &directory);
        std::thread::sleep(Duration::from_millis(200));
        while receiver.try_recv().is_ok() {}

        let mut single_latencies = Vec::new();
        for iteration in 0..40 {
            let path = directory.join(format!("single-{iteration:04}.txt"));
            let started = Instant::now();
            fs::write(&path, b"created").expect("create single fixture");
            let (delivered_at, _) = receiver
                .recv_timeout(Duration::from_secs(2))
                .expect("single event timeout");
            single_latencies.push(delivered_at.saturating_duration_since(started));
            std::thread::sleep(Duration::from_millis(15));
            while receiver.try_recv().is_ok() {}
        }
        single_latencies.sort_unstable();
        let p50 = single_latencies[single_latencies.len() * 50 / 100];
        let p95 = single_latencies[single_latencies.len() * 95 / 100];

        let burst_started = Instant::now();
        for iteration in 0..500 {
            let path = directory.join(format!("burst-{iteration:04}.txt"));
            fs::write(path, b"created").expect("create burst fixture");
        }
        let write_elapsed = burst_started.elapsed();
        std::thread::sleep(Duration::from_millis(250));
        let mut callbacks = 0usize;
        let mut delivered_paths = HashSet::new();
        while let Ok((_, paths)) = receiver.try_recv() {
            callbacks += 1;
            delivered_paths.extend(paths);
        }
        assert!(callbacks > 0, "watch burst did not deliver any callback");
        assert!(!delivered_paths.is_empty(), "watch burst had no paths");

        eprintln!(
            "watch_single p50_us={:.1} p95_us={:.1}; watch_burst files=500 write_ms={:.1} callbacks={} delivered_paths={}",
            p50.as_secs_f64() * 1e6,
            p95.as_secs_f64() * 1e6,
            write_elapsed.as_secs_f64() * 1e3,
            callbacks,
            delivered_paths.len()
        );
        watcher.clear();
        fs::remove_dir_all(&directory).expect("remove watched directory");
    }

    #[test]
    fn deduplication_preserves_first_seen_path_order() {
        let first = PathBuf::from("/tmp/kite-watch-first");
        let second = PathBuf::from("/tmp/kite-watch-second");
        assert_eq!(
            unique_paths(vec![
                second.clone(),
                first.clone(),
                second.clone(),
                first.clone()
            ]),
            vec![second, first]
        );
    }
}
