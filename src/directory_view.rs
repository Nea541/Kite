//! Versioned, VCS-aware directory views shared by interactive Kite windows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::fs::{DirectorySnapshot, SortSpec, load_directory_cached};
use crate::vcs::{apply_statuses, load_vcs_snapshot};

fn normalize_view_path(path: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(path.to_string_lossy().replace('/', "\\").to_lowercase())
    }
    #[cfg(not(target_os = "windows"))]
    {
        path.to_path_buf()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DirectoryViewKey {
    path: PathBuf,
    sort: SortSpec,
    directory_revision: u64,
    vcs_revision: u64,
}

const DIRECTORY_VIEW_CACHE_LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct InflightViewKey {
    path: PathBuf,
    sort: SortSpec,
    directory_revision: u64,
}

struct InflightView {
    result: Mutex<Option<Result<Arc<DirectorySnapshot>, String>>>,
    ready: Condvar,
}

#[derive(Default)]
struct DirectoryViewCache {
    entries: HashMap<DirectoryViewKey, Arc<DirectorySnapshot>>,
    inflight: HashMap<InflightViewKey, Arc<InflightView>>,
}

impl DirectoryViewCache {
    fn get(&self, key: &DirectoryViewKey) -> Option<Arc<DirectorySnapshot>> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: DirectoryViewKey, snapshot: Arc<DirectorySnapshot>) {
        if self.entries.len() >= DIRECTORY_VIEW_CACHE_LIMIT {
            self.entries.clear();
        }
        self.entries.insert(key, snapshot);
    }
}

fn directory_view_cache() -> &'static Mutex<DirectoryViewCache> {
    static CACHE: OnceLock<Mutex<DirectoryViewCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(DirectoryViewCache::default()))
}

/// Clears VCS-overlaid views without discarding the raw directory snapshot cache.
pub fn clear_directory_view_cache() {
    directory_view_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entries
        .clear();
}

/// Loads a directory through the typed Rust implementation, applies VCS status once, and reuses
/// the materialized `Arc<Vec<FileEntry>>` across window navigation.
///
/// The raw listing cache is invalidated by the directory watcher. This view cache is versioned by
/// both the raw directory revision and the VCS snapshot revision, so stale status overlays are
/// never returned.
pub fn load_directory_view(path: &Path, sort: SortSpec) -> Result<Arc<DirectorySnapshot>, String> {
    let raw = load_directory_cached(path, sort)?;
    let vcs = load_vcs_snapshot(&raw.path);
    let key = DirectoryViewKey {
        path: normalize_view_path(&raw.path),
        sort,
        directory_revision: raw.revision,
        vcs_revision: vcs.revision(),
    };
    let inflight_key = InflightViewKey {
        path: key.path.clone(),
        sort: key.sort,
        directory_revision: key.directory_revision,
    };
    let (inflight, is_owner) = {
        let mut cache = directory_view_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(snapshot) = cache.get(&key) {
            return Ok(snapshot);
        }
        if let Some(existing) = cache.inflight.get(&inflight_key).cloned() {
            (existing, false)
        } else {
            let load = Arc::new(InflightView {
                result: Mutex::new(None),
                ready: Condvar::new(),
            });
            cache
                .inflight
                .insert(inflight_key.clone(), Arc::clone(&load));
            (load, true)
        }
    };

    if !is_owner {
        let mut result = inflight
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while result.is_none() {
            result = inflight
                .ready
                .wait(result)
                .unwrap_or_else(|error| error.into_inner());
        }
        return result
            .as_ref()
            .expect("in-flight directory view must have a result")
            .clone();
    }

    let result: Result<Arc<DirectorySnapshot>, String> = {
        let mut entries = (*raw.entries).clone();
        apply_statuses(&mut entries, &raw.path, &vcs);
        Ok(Arc::new(DirectorySnapshot {
            path: raw.path.clone(),
            entries: Arc::new(entries),
            skipped: raw.skipped,
            revision: raw.revision,
            vcs_revision: vcs.revision(),
            git_available: vcs.git_available(),
            svn_available: vcs.svn_available(),
        }))
    };

    {
        let mut slot = inflight
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *slot = Some(result.clone());
        inflight.ready.notify_all();
    }

    let mut cache = directory_view_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if cache
        .inflight
        .get(&inflight_key)
        .is_some_and(|candidate| Arc::ptr_eq(candidate, &inflight))
    {
        cache.inflight.remove(&inflight_key);
    }
    if let Ok(snapshot) = &result {
        cache.insert(key, Arc::clone(snapshot));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Barrier;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn concurrent_view_loads_share_one_snapshot() {
        let _guard = crate::fs::DIRECTORY_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let root = std::env::temp_dir().join(format!(
            "kite-directory-view-coalesce-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create view fixture");
        for index in 0..256 {
            fs::write(root.join(format!("item-{index:04}.txt")), b"x").expect("write item");
        }
        crate::fs::clear_directory_cache();
        clear_directory_view_cache();

        let barrier = Arc::new(Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let root = root.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    load_directory_view(&root, SortSpec::default()).expect("view load")
                })
            })
            .collect::<Vec<_>>();
        let snapshots = handles
            .into_iter()
            .map(|handle| handle.join().expect("view thread"))
            .collect::<Vec<_>>();
        assert!(
            snapshots
                .iter()
                .all(|snapshot| Arc::ptr_eq(&snapshots[0], snapshot))
        );
        assert_eq!(snapshots[0].entries.len(), 256);

        clear_directory_view_cache();
        crate::fs::clear_directory_cache();
        fs::remove_dir_all(&root).expect("remove view fixture");
    }
}
