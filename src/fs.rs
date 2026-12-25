use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
#[cfg(target_os = "windows")]
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
#[cfg(target_os = "macos")]
use std::time::UNIX_EPOCH;
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStringExt;

use chrono::{DateTime, Local};
use ignore::{WalkBuilder, WalkState};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use thread_priority::{ThreadPriority, get_current_thread_priority, set_current_thread_priority};

use crate::search_filters::SearchFilters;

pub const SEARCH_RESULT_LIMIT: usize = 1_000;

const DIRECTORY_SEARCH_THREADS: usize = 2;
const DIRECTORY_SEARCH_CACHE_LIMIT: usize = 8;
const DIRECTORY_SEARCH_QUERY_CACHE_LIMIT: usize = 24;
const GLOBAL_NAME_SEARCH_THREADS: usize = 1;
const GLOBAL_NAME_SEARCH_ROOT_THREADS: usize = 3;
const DIRECTORY_SNAPSHOT_CACHE_LIMIT: usize = 128;
const DIRECTORY_SNAPSHOT_CACHE_MAX_ENTRIES: usize = 1_000_000;
const DIRECTORY_SNAPSHOT_UNWATCHED_TTL: Duration = Duration::from_millis(750);

#[cfg(test)]
thread_local! {
    pub(crate) static GLOBAL_NAME_SEARCH_WALKS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(target_os = "macos")]
const VNODE_DIRECTORY: u32 = 2;
#[cfg(target_os = "macos")]
const VNODE_SYMLINK: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflicted,
    PropertyModified,
    Missing,
    External,
}

impl VcsStatus {
    pub fn rank(self) -> u8 {
        match self {
            Self::Ignored => 1,
            Self::External => 2,
            Self::Untracked => 3,
            Self::Modified => 4,
            Self::PropertyModified => 5,
            Self::Added => 6,
            Self::Renamed => 7,
            Self::Deleted => 8,
            Self::Missing => 9,
            Self::Conflicted => 10,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Ignored => "!",
            Self::Conflicted => "C",
            Self::PropertyModified => "P",
            Self::Missing => "!",
            Self::External => "X",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => "已修改",
            Self::Added => "已新增",
            Self::Deleted => "已删除",
            Self::Renamed => "已重命名",
            Self::Untracked => "未跟踪",
            Self::Ignored => "已忽略",
            Self::Conflicted => "存在冲突",
            Self::PropertyModified => "属性已修改",
            Self::Missing => "缺失",
            Self::External => "外部项目",
        }
    }
}

pub fn worse_status(left: Option<VcsStatus>, right: Option<VcsStatus>) -> Option<VcsStatus> {
    match (left, right) {
        (Some(left), Some(right)) => Some(if left.rank() >= right.rank() {
            left
        } else {
            right
        }),
        (Some(status), None) | (None, Some(status)) => Some(status),
        (None, None) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    Name,
    Vcs,
    Modified,
    Kind,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct SortSpec {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            ascending: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub extension: String,
    pub git_status: Option<VcsStatus>,
    pub svn_status: Option<VcsStatus>,
}

impl FileEntry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Directory
    }

    pub fn size_label(&self) -> String {
        if self.is_dir() {
            String::new()
        } else {
            format_size(self.size)
        }
    }

    pub fn modified_label(&self) -> String {
        self.modified
            .map(|value| {
                let value: DateTime<Local> = value.into();
                value.format("%Y/%m/%d %H:%M").to_string()
            })
            .unwrap_or_else(|| "未知".to_string())
    }

    pub fn type_label(&self) -> String {
        type_label(self.kind, &self.extension)
    }

    pub fn vcs_rank(&self) -> u8 {
        worse_status(self.git_status, self.svn_status).map_or(0, VcsStatus::rank)
    }
}

#[derive(Clone, Debug)]
pub struct DirectorySnapshot {
    pub path: PathBuf,
    pub entries: Arc<Vec<FileEntry>>,
    pub skipped: usize,
    /// Process-local revision. It changes whenever a fresh snapshot is enumerated.
    pub revision: u64,
    pub vcs_revision: u64,
    pub git_available: bool,
    pub svn_available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DirectoryCacheKey {
    path: PathBuf,
    sort: SortSpec,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DirectoryIdentity {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(target_os = "windows")]
    attributes: u32,
}

impl DirectoryIdentity {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(target_os = "windows")]
        use std::os::windows::fs::MetadataExt;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(unix)]
            ctime: metadata.ctime(),
            #[cfg(unix)]
            ctime_nsec: metadata.ctime_nsec(),
            #[cfg(target_os = "windows")]
            attributes: metadata.file_attributes(),
        })
    }
}

fn cached_directory_identity_matches(path: &Path, entry: &DirectoryCacheEntry) -> bool {
    #[cfg(target_os = "windows")]
    if crate::network::resolve_unc(path).is_some() {
        // Synchronous metadata on an offline SMB path can wait for the redirector timeout.
        // Network snapshots are instead invalidated by the watch hub and bounded by the TTL
        // when watching is unavailable, matching the last-known-first navigation model.
        return true;
    }
    DirectoryIdentity::read(path).is_some_and(|identity| identity == entry.identity)
}

struct DirectoryCacheEntry {
    snapshot: Arc<DirectorySnapshot>,
    identity: DirectoryIdentity,
    watch_root: PathBuf,
    watched: bool,
    stored_at: Instant,
    last_used: u64,
    entry_count: usize,
}

struct InflightDirectoryLoad {
    result: Mutex<Option<Result<Arc<DirectorySnapshot>, String>>>,
    ready: Condvar,
}

struct WatchedDirectoryRoot {
    revision: u64,
}

#[derive(Default)]
struct WatcherOps {
    watch: Vec<PathBuf>,
    unwatch: Vec<PathBuf>,
}

#[derive(Default)]
struct DirectorySnapshotCache {
    entries: HashMap<DirectoryCacheKey, DirectoryCacheEntry>,
    inflight: HashMap<DirectoryCacheKey, Arc<InflightDirectoryLoad>>,
    watched_roots: HashMap<PathBuf, WatchedDirectoryRoot>,
    root_aliases: HashMap<PathBuf, PathBuf>,
    watcher: Option<Arc<Mutex<RecommendedWatcher>>>,
    watcher_attempted: bool,
    clock: u64,
    total_entries: usize,
}

impl DirectorySnapshotCache {
    fn ensure_watcher(&mut self) {
        if self.watcher_attempted {
            return;
        }
        self.watcher_attempted = true;
        self.watcher = notify::recommended_watcher(|result: notify::Result<notify::Event>| {
            let Ok(event) = result else {
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            invalidate_directory_cache_from_watcher(&event.paths);
        })
        .ok()
        .map(|watcher| Arc::new(Mutex::new(watcher)));
    }

    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn ensure_watch(&mut self, root: &Path) -> Option<PathBuf> {
        if self.root_aliases.contains_key(root) {
            return None;
        }
        self.watcher.as_ref()?;
        let watch_root = canonical_cache_path(root);
        let needs_watch = !self.watched_roots.contains_key(&watch_root);
        if needs_watch {
            self.watched_roots
                .insert(watch_root.clone(), WatchedDirectoryRoot { revision: 0 });
        }
        self.root_aliases
            .insert(root.to_path_buf(), watch_root.clone());
        needs_watch.then_some(watch_root)
    }

    fn reconcile_watches(&mut self) -> WatcherOps {
        let mut ops = WatcherOps::default();
        let needed = self
            .entries
            .keys()
            .map(|key| key.path.clone())
            .chain(self.inflight.keys().map(|key| key.path.clone()))
            .collect::<HashSet<_>>();
        let stale_aliases = self
            .root_aliases
            .keys()
            .filter(|root| !needed.contains(*root))
            .cloned()
            .collect::<Vec<_>>();
        for root in stale_aliases {
            let Some(watch_root) = self.root_aliases.remove(&root) else {
                continue;
            };
            if self.root_aliases.values().any(|value| value == &watch_root) {
                continue;
            }
            if self.watcher.is_some() {
                ops.unwatch.push(watch_root.clone());
            }
            self.watched_roots.remove(&watch_root);
        }
        for root in needed {
            if let Some(watch_root) = self.ensure_watch(&root) {
                ops.watch.push(watch_root);
            }
        }
        ops
    }

    fn evict_to_budget(&mut self, keep: &DirectoryCacheKey, count: usize) {
        while self.entries.len() > DIRECTORY_SNAPSHOT_CACHE_LIMIT
            || self.total_entries.saturating_add(count) > DIRECTORY_SNAPSHOT_CACHE_MAX_ENTRIES
        {
            let victim = self
                .entries
                .iter()
                .filter(|(key, _)| *key != keep)
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(entry) = self.entries.remove(&victim) {
                self.total_entries = self.total_entries.saturating_sub(entry.entry_count);
            }
        }
    }

    fn insert(&mut self, key: DirectoryCacheKey, snapshot: Arc<DirectorySnapshot>) -> WatcherOps {
        let count = snapshot.entries.len();
        self.evict_to_budget(&key, count);
        if count > DIRECTORY_SNAPSHOT_CACHE_MAX_ENTRIES {
            return self.reconcile_watches();
        }
        let Some(identity) = DirectoryIdentity::read(&snapshot.path) else {
            return self.reconcile_watches();
        };
        let watch_root = self
            .root_aliases
            .get(&key.path)
            .cloned()
            .unwrap_or_else(|| key.path.clone());
        let watched = self.watched_roots.contains_key(&watch_root);
        let last_used = self.tick();
        if let Some(previous) = self.entries.insert(
            key,
            DirectoryCacheEntry {
                snapshot,
                identity,
                watch_root,
                watched,
                stored_at: Instant::now(),
                last_used,
                entry_count: count,
            },
        ) {
            self.total_entries = self.total_entries.saturating_sub(previous.entry_count);
        }
        self.total_entries = self.total_entries.saturating_add(count);
        self.reconcile_watches()
    }

    fn invalidate_paths(&mut self, paths: &[PathBuf], reconcile: bool) -> WatcherOps {
        let mut roots = HashSet::new();
        for changed in paths {
            let changed = normalize_cache_path(changed);
            let mut matched_alias = false;
            roots.insert(changed.clone());
            if let Some(parent) = changed.parent() {
                roots.insert(parent.to_path_buf());
                if let Some(alias) = self.root_aliases.get(parent) {
                    roots.insert(alias.clone());
                    matched_alias = true;
                }
            }
            if let Some(alias) = self.root_aliases.get(&changed) {
                roots.insert(alias.clone());
                matched_alias = true;
            }
            if matched_alias {
                continue;
            }
            if let Ok(canonical) = dunce::canonicalize(&changed) {
                let canonical = normalize_cache_path(&canonical);
                if let Some(parent) = canonical.parent() {
                    roots.insert(parent.to_path_buf());
                }
                roots.insert(canonical);
            } else if let Some(parent) = changed.parent()
                && let Ok(canonical) = dunce::canonicalize(parent)
            {
                roots.insert(normalize_cache_path(&canonical));
            }
        }
        for root in roots {
            if let Some(watched) = self.watched_roots.get_mut(&root) {
                watched.revision = watched.revision.wrapping_add(1);
            }
            let removed = self
                .entries
                .iter()
                .filter(|(key, entry)| key.path == root || entry.watch_root == root)
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            for key in removed {
                if let Some(entry) = self.entries.remove(&key) {
                    self.total_entries = self.total_entries.saturating_sub(entry.entry_count);
                }
            }
        }
        if reconcile {
            return self.reconcile_watches();
        }
        WatcherOps::default()
    }
}

fn apply_watcher_ops(watcher: Option<Arc<Mutex<RecommendedWatcher>>>, ops: WatcherOps) {
    if ops.unwatch.is_empty() && ops.watch.is_empty() {
        return;
    }
    let Some(watcher) = watcher else {
        return;
    };
    let mut watcher = watcher.lock().unwrap_or_else(|error| error.into_inner());
    for root in ops.unwatch {
        let _ = watcher.unwatch(&root);
    }
    for root in ops.watch {
        let _ = watcher.watch(&root, RecursiveMode::NonRecursive);
    }
}

#[cfg(test)]
pub(crate) static DIRECTORY_CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

fn directory_snapshot_cache() -> &'static Mutex<DirectorySnapshotCache> {
    static CACHE: OnceLock<Mutex<DirectorySnapshotCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(DirectorySnapshotCache::default()));
    let mut state = cache.lock().unwrap_or_else(|error| error.into_inner());
    state.ensure_watcher();
    drop(state);
    cache
}

fn normalize_cache_path(path: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(path.to_string_lossy().replace('/', "\\").to_lowercase())
    }
    #[cfg(not(target_os = "windows"))]
    {
        path.to_path_buf()
    }
}

fn canonical_cache_path(path: &Path) -> PathBuf {
    normalize_cache_path(&dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

fn absolute_directory_path(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map_err(|error| format!("无法确定当前文件夹：{error}"))
            .map(|current| current.join(path))
    }
}

static SNAPSHOT_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_snapshot_revision() -> u64 {
    SNAPSHOT_REVISION.fetch_add(1, AtomicOrdering::Relaxed)
}

/// Drops all cached directory snapshots. In-flight loads finish normally but are not cached.
pub fn clear_directory_cache() {
    let (watcher, ops) = {
        let mut cache = directory_snapshot_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        cache.entries.clear();
        cache.total_entries = 0;
        let ops = cache.reconcile_watches();
        (cache.watcher.clone(), ops)
    };
    apply_watcher_ops(watcher, ops);
}

/// Invalidates cached listings for one directory.
pub fn invalidate_directory_cache(path: &Path) {
    invalidate_directory_cache_for_paths(&[path.to_path_buf()]);
}

/// Invalidates cached parent and directory listings touched by watcher event paths.
pub fn invalidate_directory_cache_for_paths(paths: &[PathBuf]) {
    let normalized = paths
        .iter()
        .map(|path| normalize_cache_path(path))
        .collect::<Vec<_>>();
    let (watcher, ops) = {
        let Ok(mut cache) = directory_snapshot_cache().lock() else {
            return;
        };
        let ops = cache.invalidate_paths(&normalized, true);
        (cache.watcher.clone(), ops)
    };
    apply_watcher_ops(watcher, ops);
}

fn invalidate_directory_cache_from_watcher(paths: &[PathBuf]) {
    let normalized = paths
        .iter()
        .map(|path| normalize_cache_path(path))
        .collect::<Vec<_>>();
    if let Ok(mut cache) = directory_snapshot_cache().lock() {
        let _ = cache.invalidate_paths(&normalized, false);
    }
}

#[derive(Debug)]
pub struct SearchSnapshot {
    pub root: PathBuf,
    pub query: String,
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
}

struct IndexedDirectorySearchEntry {
    entry: FileEntry,
    name_lower: String,
    name_len: usize,
    depth: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DirectorySearchQueryKey {
    query: String,
    sort: SortSpec,
}

#[derive(Clone)]
struct CachedDirectorySearchQuery {
    key: DirectorySearchQueryKey,
    entries: Vec<FileEntry>,
    truncated: bool,
}

struct DirectorySearchIndexState {
    revision: Option<u64>,
    entries: Vec<IndexedDirectorySearchEntry>,
    queries: VecDeque<CachedDirectorySearchQuery>,
}

struct DirectorySearchIndexSlot {
    root: PathBuf,
    revision: Arc<AtomicU64>,
    _watcher: Mutex<RecommendedWatcher>,
    state: Mutex<DirectorySearchIndexState>,
}

struct CachedDirectorySearchSlot {
    slot: Arc<DirectorySearchIndexSlot>,
    last_used: u64,
}

#[derive(Default)]
struct DirectorySearchCacheRegistry {
    slots: HashMap<PathBuf, CachedDirectorySearchSlot>,
    clock: u64,
}

static DIRECTORY_SEARCH_CACHE: OnceLock<Mutex<DirectorySearchCacheRegistry>> = OnceLock::new();

impl DirectorySearchIndexSlot {
    fn new(root: &Path) -> Result<Self, String> {
        let revision = Arc::new(AtomicU64::new(0));
        let watched_revision = Arc::clone(&revision);
        let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
            let Ok(event) = result else {
                return;
            };
            if !matches!(event.kind, EventKind::Access(_)) {
                watched_revision.fetch_add(1, AtomicOrdering::AcqRel);
            }
        })
        .map_err(|error| format!("cannot start directory search watcher: {error}"))?;
        let mut watcher = watcher;
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|error| format!("cannot watch directory search root: {error}"))?;
        Ok(Self {
            root: root.to_path_buf(),
            revision,
            _watcher: Mutex::new(watcher),
            state: Mutex::new(DirectorySearchIndexState {
                revision: None,
                entries: Vec::new(),
                queries: VecDeque::new(),
            }),
        })
    }

    fn search(
        &self,
        query: &str,
        sort: SortSpec,
        cancel: &AtomicBool,
    ) -> Result<Option<SearchSnapshot>, String> {
        let key = DirectorySearchQueryKey {
            query: query.to_string(),
            sort,
        };
        for _ in 0..3 {
            if cancel.load(AtomicOrdering::Relaxed) {
                return Ok(None);
            }
            let revision = self.revision.load(AtomicOrdering::Acquire);
            let mut state = self
                .state
                .lock()
                .map_err(|_| "directory search cache lock is unavailable".to_string())?;

            if state.revision != Some(revision) {
                let entries = build_directory_search_index(&self.root, cancel);
                if cancel.load(AtomicOrdering::Relaxed) {
                    return Ok(None);
                }
                let after = self.revision.load(AtomicOrdering::Acquire);
                if after != revision {
                    continue;
                }
                state.entries = entries;
                state.revision = Some(revision);
                state.queries.clear();
            }

            if let Some(position) = state.queries.iter().position(|cached| cached.key == key) {
                let cached = state
                    .queries
                    .remove(position)
                    .ok_or_else(|| "directory search cache entry disappeared".to_string())?;
                let snapshot = SearchSnapshot {
                    root: self.root.clone(),
                    query: cached.key.query.clone(),
                    entries: cached.entries.clone(),
                    truncated: cached.truncated,
                };
                state.queries.push_back(cached);
                if self.revision.load(AtomicOrdering::Acquire) != revision {
                    continue;
                }
                if cancel.load(AtomicOrdering::Relaxed) {
                    return Ok(None);
                }
                return Ok(Some(snapshot));
            }

            let Some((entries, truncated)) =
                rank_indexed_search_entries(&state.entries, &key.query, sort, cancel)
            else {
                return Ok(None);
            };
            if self.revision.load(AtomicOrdering::Acquire) != revision {
                continue;
            }
            let cached = CachedDirectorySearchQuery {
                key: key.clone(),
                entries: entries.clone(),
                truncated,
            };
            state.queries.push_back(cached);
            while state.queries.len() > DIRECTORY_SEARCH_QUERY_CACHE_LIMIT {
                state.queries.pop_front();
            }
            drop(state);
            return Ok(Some(SearchSnapshot {
                root: self.root.clone(),
                query: key.query,
                entries,
                truncated,
            }));
        }
        Err("directory search changed repeatedly while building its index".to_string())
    }
}

fn directory_search_cache_slot(root: &Path) -> Option<Arc<DirectorySearchIndexSlot>> {
    let key = root.to_path_buf();
    let registry =
        DIRECTORY_SEARCH_CACHE.get_or_init(|| Mutex::new(DirectorySearchCacheRegistry::default()));
    {
        let mut registry = registry.lock().ok()?;
        registry.clock = registry.clock.wrapping_add(1);
        let now = registry.clock;
        if let Some(cached) = registry.slots.get_mut(&key) {
            cached.last_used = now;
            return Some(Arc::clone(&cached.slot));
        }
    }

    let slot = Arc::new(DirectorySearchIndexSlot::new(root).ok()?);
    let mut registry = registry.lock().ok()?;
    registry.clock = registry.clock.wrapping_add(1);
    let now = registry.clock;
    if let Some(cached) = registry.slots.get_mut(&key) {
        cached.last_used = now;
        return Some(Arc::clone(&cached.slot));
    }
    registry.slots.insert(
        key.clone(),
        CachedDirectorySearchSlot {
            slot: Arc::clone(&slot),
            last_used: now,
        },
    );
    while registry.slots.len() > DIRECTORY_SEARCH_CACHE_LIMIT {
        let evicted = registry
            .slots
            .iter()
            .filter(|(path, _)| path.as_path() != root)
            .min_by_key(|(_, cached)| cached.last_used)
            .map(|(path, _)| path.clone());
        let Some(evicted) = evicted else {
            break;
        };
        registry.slots.remove(&evicted);
    }
    Some(slot)
}

fn build_directory_search_index(
    root: &Path,
    cancel: &AtomicBool,
) -> Vec<IndexedDirectorySearchEntry> {
    let entries = Arc::new(Mutex::new(Vec::<IndexedDirectorySearchEntry>::new()));
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(true)
        .follow_links(false)
        .threads(DIRECTORY_SEARCH_THREADS)
        .same_file_system(false);
    builder.filter_entry(|entry| {
        entry.depth() == 0
            || !entry
                .file_type()
                .is_some_and(|file_type| file_type.is_dir())
            || !is_generated_search_directory(entry.path())
    });
    builder.build_parallel().run(|| {
        let entries = Arc::clone(&entries);
        Box::new(move |result| handle_directory_search_index_entry(result, root, &entries, cancel))
    });
    Arc::try_unwrap(entries)
        .map(|entries| entries.into_inner().unwrap_or_default())
        .unwrap_or_default()
}

fn handle_directory_search_index_entry(
    result: Result<ignore::DirEntry, ignore::Error>,
    root: &Path,
    entries: &Mutex<Vec<IndexedDirectorySearchEntry>>,
    cancel: &AtomicBool,
) -> WalkState {
    if cancel.load(AtomicOrdering::Relaxed) {
        return WalkState::Quit;
    }
    let Ok(item) = result else {
        return WalkState::Continue;
    };
    if item.depth() == 0 {
        return WalkState::Continue;
    }
    let name = item.file_name().to_string_lossy().into_owned();
    let is_dir = item.file_type().is_some_and(|file_type| file_type.is_dir());
    if is_hidden_name(&name) {
        return if is_dir {
            WalkState::Skip
        } else {
            WalkState::Continue
        };
    }
    let Ok(metadata) = item.metadata() else {
        return if is_dir {
            WalkState::Skip
        } else {
            WalkState::Continue
        };
    };
    if is_hidden(&metadata, &name) {
        return if is_dir {
            WalkState::Skip
        } else {
            WalkState::Continue
        };
    }

    let path = item.path().to_path_buf();
    let depth = path
        .strip_prefix(root)
        .map(|relative| relative.components().count().saturating_sub(1))
        .unwrap_or(usize::MAX);
    let name_lower = name.to_lowercase();
    let name_len = name_lower.chars().count();
    let entry = file_entry_from_metadata(path, name, &metadata);
    let Ok(mut entries) = entries.lock() else {
        return WalkState::Quit;
    };
    entries.push(IndexedDirectorySearchEntry {
        entry,
        name_lower,
        name_len,
        depth,
    });
    WalkState::Continue
}

fn rank_indexed_search_entries(
    entries: &[IndexedDirectorySearchEntry],
    query: &str,
    sort: SortSpec,
    cancel: &AtomicBool,
) -> Option<(Vec<FileEntry>, bool)> {
    let query_lower = query.to_lowercase();
    let mut ranked = Vec::<(SearchRank, &IndexedDirectorySearchEntry)>::new();
    for (index, entry) in entries.iter().enumerate() {
        if index & 0xff == 0 && cancel.load(AtomicOrdering::Relaxed) {
            return None;
        }
        let Some(position) = entry.name_lower.find(&query_lower) else {
            continue;
        };
        ranked.push((
            SearchRank {
                tier: search_match_tier(&entry.name_lower, &query_lower, position),
                depth: entry.depth,
                position,
                name_len: entry.name_len,
            },
            entry,
        ));
        if ranked.len() > SEARCH_RESULT_LIMIT {
            break;
        }
    }

    let truncated = ranked.len() > SEARCH_RESULT_LIMIT;
    ranked.sort_by(|(left_rank, left), (right_rank, right)| {
        left_rank
            .cmp(right_rank)
            .then_with(|| compare_entries(&left.entry, &right.entry, sort))
            .then_with(|| left.entry.path.cmp(&right.entry.path))
    });
    ranked.truncate(SEARCH_RESULT_LIMIT);
    Some((
        ranked
            .into_iter()
            .map(|(_, entry)| entry.entry.clone())
            .collect(),
        truncated,
    ))
}

#[derive(Clone, Debug)]
pub struct GlobalNameSearchSnapshot {
    pub roots: Vec<PathBuf>,
    pub query: String,
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
    pub partial: bool,
}

struct LowPriorityGuard(Option<ThreadPriority>);

impl LowPriorityGuard {
    fn new() -> Self {
        let previous = get_current_thread_priority().ok();
        if previous.is_some() {
            let _ = set_current_thread_priority(ThreadPriority::Min);
        }
        Self(previous)
    }
}

impl Drop for LowPriorityGuard {
    fn drop(&mut self) {
        if let Some(priority) = self.0 {
            let _ = set_current_thread_priority(priority);
        }
    }
}

/// Enumerates a directory without consulting the process-local snapshot cache.
pub fn load_directory(path: &Path, sort: SortSpec) -> Result<DirectorySnapshot, String> {
    load_directory_uncached(path, sort)
}

fn load_directory_uncached(path: &Path, sort: SortSpec) -> Result<DirectorySnapshot, String> {
    let path = absolute_directory_path(path)?;
    let (mut entries, skipped) = load_directory_entries(&path)?;
    sort_entries(&mut entries, sort);
    Ok(DirectorySnapshot {
        path,
        entries: Arc::new(entries),
        skipped,
        revision: next_snapshot_revision(),
        vcs_revision: 0,
        git_available: false,
        svn_available: false,
    })
}

/// Returns a shared, watcher-invalidated directory snapshot.
///
/// The snapshot keeps its `Arc<Vec<FileEntry>>`, so repeated navigation and tab switches can
/// reuse the materialized listing without copying every entry. Concurrent calls for the same
/// path and sort share one enumeration instead of issuing duplicate filesystem traffic.
pub fn load_directory_cached(
    path: &Path,
    sort: SortSpec,
) -> Result<Arc<DirectorySnapshot>, String> {
    let path = absolute_directory_path(path)?;
    let key = DirectoryCacheKey {
        path: normalize_cache_path(&path),
        sort,
    };
    let (watcher, watch_op, cached, load) = {
        let mut cache = directory_snapshot_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let watch_op = cache.ensure_watch(&key.path);
        let watcher = cache.watcher.clone();
        let start_revision = cache
            .root_aliases
            .get(&key.path)
            .and_then(|watch_root| cache.watched_roots.get(watch_root))
            .map_or(0, |root| root.revision);

        let cache_hit = cache.entries.get(&key).is_some_and(|entry| {
            let identity_ok = cached_directory_identity_matches(&path, entry);
            let freshness_ok =
                entry.watched || entry.stored_at.elapsed() <= DIRECTORY_SNAPSHOT_UNWATCHED_TTL;
            identity_ok && freshness_ok
        });
        if cache_hit {
            let tick = cache.clock.wrapping_add(1);
            cache.clock = tick;
            let entry = cache
                .entries
                .get_mut(&key)
                .expect("directory cache hit must still exist");
            entry.last_used = tick;
            (watcher, watch_op, Some(Arc::clone(&entry.snapshot)), None)
        } else {
            if let Some(entry) = cache.entries.remove(&key) {
                cache.total_entries = cache.total_entries.saturating_sub(entry.entry_count);
            }
            let (inflight, is_owner) = if let Some(existing) = cache.inflight.get(&key).cloned() {
                (existing, false)
            } else {
                let load = Arc::new(InflightDirectoryLoad {
                    result: Mutex::new(None),
                    ready: Condvar::new(),
                });
                cache.inflight.insert(key.clone(), Arc::clone(&load));
                (load, true)
            };
            (
                watcher,
                watch_op,
                None,
                Some((inflight, is_owner, start_revision)),
            )
        }
    };
    apply_watcher_ops(
        watcher,
        WatcherOps {
            watch: watch_op.into_iter().collect(),
            unwatch: Vec::new(),
        },
    );
    if let Some(snapshot) = cached {
        return Ok(snapshot);
    }
    let (inflight, is_owner, start_revision) =
        load.expect("cache lookup must return a load or hit");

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
            .expect("in-flight directory load must have a result")
            .clone();
    }

    let result = load_directory_uncached(&path, sort).map(Arc::new);
    {
        let mut slot = inflight
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *slot = Some(result.clone());
        inflight.ready.notify_all();
    }

    let (watcher, ops) = {
        let mut cache = directory_snapshot_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if cache
            .inflight
            .get(&key)
            .is_some_and(|candidate| Arc::ptr_eq(candidate, &inflight))
        {
            cache.inflight.remove(&key);
        }
        let ops = if let Ok(snapshot) = &result {
            let revision_unchanged = cache
                .root_aliases
                .get(&key.path)
                .and_then(|watch_root| cache.watched_roots.get(watch_root))
                .is_none_or(|root| root.revision == start_revision);
            if revision_unchanged {
                cache.insert(key, Arc::clone(snapshot))
            } else {
                cache.reconcile_watches()
            }
        } else {
            cache.reconcile_watches()
        };
        (cache.watcher.clone(), ops)
    };
    apply_watcher_ops(watcher, ops);
    result
}

fn load_directory_entries(path: &Path) -> Result<(Vec<FileEntry>, usize), String> {
    #[cfg(target_os = "windows")]
    if let Some(result) = load_network_directory_entries(path) {
        return result;
    }
    load_directory_entries_direct(path)
}

fn load_directory_entries_direct(path: &Path) -> Result<(Vec<FileEntry>, usize), String> {
    #[cfg(target_os = "windows")]
    if let Some(result) = crate::win_dir::load_directory(path) {
        return result;
    }
    #[cfg(target_os = "macos")]
    {
        // The bulk attribute API is an optimization, not a capability boundary. Some
        // mounted or protected directories reject it even when read_dir still works.
        if let Ok(Some(entries)) = load_directory_bulk(path) {
            return Ok(entries);
        }
    }
    load_directory_portable(path)
}

#[cfg(target_os = "windows")]
enum NetworkListEvent {
    Listing(Result<(Vec<FileEntry>, usize), String>),
    Reach(crate::network::Reach),
}

/// Opens SMB shares and network folders without letting an offline server stall the listing for
/// the default SMB timeout. The actual listing and the TCP reachability probe race: a completed
/// listing always wins, a negative probe gets a short grace period, and a server that still lists
/// is remembered as misjudged so later attempts skip the probe.
#[cfg(target_os = "windows")]
fn load_network_directory_entries(path: &Path) -> Option<Result<(Vec<FileEntry>, usize), String>> {
    let unc = crate::network::resolve_unc(path)?;
    let server = crate::network::server_of(&unc)?;

    if let Some(reconnected) = crate::network::reconnect_if_needed(path)
        && let Err(error) = reconnected
    {
        let (message, _) = crate::network::describe_io_error(&error, true);
        return Some(Err(message));
    }

    if crate::network::share_server(path).is_some() {
        let server_for_load = server.clone();
        return Some(load_network_with_probe(&server, move || {
            crate::network::list_shares(&server_for_load)
                .map(|shares| (crate::network::share_entries(&server_for_load, &shares), 0))
                .map_err(|error| crate::network::describe_io_error(&error, true).0)
        }));
    }

    let path_for_load = path.to_path_buf();
    Some(load_network_with_probe(&server, move || {
        load_directory_entries_direct(&path_for_load)
    }))
}

#[cfg(target_os = "windows")]
fn load_network_with_probe<F>(server: &str, load: F) -> Result<(Vec<FileEntry>, usize), String>
where
    F: FnOnce() -> Result<(Vec<FileEntry>, usize), String> + Send + 'static,
{
    if !crate::network::probe_trusted(server) {
        return load();
    }

    let (tx, rx) = mpsc::channel::<NetworkListEvent>();
    let probe_down = Arc::new(AtomicBool::new(false));
    let server = server.to_string();

    let list_tx = tx.clone();
    let list_server = server.clone();
    let list_down = Arc::clone(&probe_down);
    if std::thread::Builder::new()
        .name("kite-network-listing".into())
        .spawn(move || {
            let result = load();
            if result.is_ok() && list_down.load(AtomicOrdering::Acquire) {
                crate::network::probe_misjudged(&list_server);
            }
            let _ = list_tx.send(NetworkListEvent::Listing(result));
        })
        .is_err()
    {
        return Err("无法启动网络目录读取线程。".to_string());
    }

    let probe_tx = tx.clone();
    let probe_server = server.clone();
    let probe_down_writer = Arc::clone(&probe_down);
    if std::thread::Builder::new()
        .name("kite-network-probe".into())
        .spawn(move || {
            let reach = crate::network::probe_server(&probe_server);
            if reach == crate::network::Reach::Down {
                probe_down_writer.store(true, AtomicOrdering::Release);
            }
            let _ = probe_tx.send(NetworkListEvent::Reach(reach));
        })
        .is_err()
    {
        // The listing thread still completes and sends its result.
    }
    drop(tx);

    let mut probe_deadline: Option<Instant> = None;
    loop {
        let event = if let Some(deadline) = probe_deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                    break;
                }
            }
        } else {
            match rx.recv() {
                Ok(event) => event,
                Err(_) => return Err("网络目录读取意外中断。".to_string()),
            }
        };

        match event {
            NetworkListEvent::Listing(result) => {
                if result.is_ok() && probe_down.load(AtomicOrdering::Acquire) {
                    crate::network::probe_misjudged(&server);
                }
                return result;
            }
            NetworkListEvent::Reach(crate::network::Reach::Down)
                if crate::network::probe_trusted(&server) =>
            {
                probe_deadline = Some(Instant::now() + crate::network::PROBE_GRACE);
            }
            NetworkListEvent::Reach(_) => {}
        }
    }

    Err(
        crate::network::describe_reach(crate::network::Reach::Down, &server)
            .unwrap_or_else(|| format!("无法连接到网络服务器“{server}”。")),
    )
}

fn load_directory_portable(path: &Path) -> Result<(Vec<FileEntry>, usize), String> {
    let reader = fs::read_dir(path).map_err(|error| folder_error("读取", &error))?;
    let mut entries = Vec::with_capacity(reader.size_hint().0.max(16));
    let mut skipped = 0usize;

    for item in reader {
        let Ok(item) = item else {
            skipped += 1;
            continue;
        };
        let name = item.file_name().to_string_lossy().into_owned();
        #[cfg(not(target_os = "windows"))]
        if is_hidden_name(&name) {
            continue;
        }
        // DirEntry::metadata uses the directory entry's own file information and does not
        // follow symlinks. It avoids constructing a second path-based metadata lookup.
        let link_metadata = match item.metadata() {
            Ok(metadata) => metadata,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if is_hidden(&link_metadata, &name) {
            continue;
        }
        let entry_path = item.path();
        let metadata = if link_metadata.file_type().is_symlink() {
            fs::metadata(&entry_path)
        } else {
            Ok(link_metadata)
        };
        let Ok(metadata) = metadata else {
            skipped += 1;
            continue;
        };
        entries.push(file_entry_from_metadata(entry_path, name, &metadata));
    }

    Ok((entries, skipped))
}

/// macOS can return names, object types, modification times, and data lengths for many
/// directory entries in one `getattrlistbulk` call. This avoids one `lstat` per item while
/// preserving the directory listing's filtering and symlink-following behavior.
#[cfg(target_os = "macos")]
fn load_directory_bulk(path: &Path) -> io::Result<Option<(Vec<FileEntry>, usize)>> {
    const BUFFER_WORDS: usize = 32 * 1024;

    let directory = fs::File::open(path)?;
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS
            | libc::ATTR_CMN_NAME
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME,
        volattr: 0,
        dirattr: libc::ATTR_DIR_DATALENGTH,
        fileattr: libc::ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    let mut buffer = vec![0_u64; BUFFER_WORDS];
    let mut entries = Vec::new();
    let mut skipped = 0usize;

    loop {
        // SAFETY: the descriptor is open for the duration of the call; the attribute list and
        // word-aligned output buffer are valid for their full advertised sizes.
        let count = unsafe {
            libc::getattrlistbulk(
                directory.as_raw_fd(),
                (&raw mut attributes).cast(),
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(buffer.as_slice()),
                0,
            )
        };
        if count < 0 {
            let error = io::Error::last_os_error();
            if entries.is_empty()
                && matches!(
                    error.raw_os_error(),
                    Some(code)
                        if code == libc::ENOTSUP
                            || code == libc::EOPNOTSUPP
                            || code == libc::EINVAL
                )
            {
                return Ok(None);
            }
            return Err(error);
        }
        if count == 0 {
            break;
        }

        // SAFETY: getattrlistbulk initialized at least the returned records in the buffer; the
        // u64 backing storage is converted to bytes only for bounds-checked native-endian reads.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().cast::<u8>(),
                std::mem::size_of_val(buffer.as_slice()),
            )
        };
        let mut offset = 0usize;
        for _ in 0..count {
            let Some(length) = read_u32(bytes, offset) else {
                skipped += 1;
                break;
            };
            let length = length as usize;
            let end = match offset.checked_add(length) {
                Some(end) if length >= 24 && end <= bytes.len() => end,
                _ => {
                    skipped += 1;
                    break;
                }
            };
            match parse_bulk_entry(&bytes[offset..end], path) {
                Ok(Some(entry)) => entries.push(entry),
                Ok(None) => {}
                Err(_) => skipped += 1,
            }
            offset = end;
        }
    }

    Ok(Some((entries, skipped)))
}

#[cfg(target_os = "macos")]
fn parse_bulk_entry(record: &[u8], root: &Path) -> io::Result<Option<FileEntry>> {
    let returned_common = read_u32(record, 4).ok_or_else(invalid_attribute_data)?;
    let returned_dir = read_u32(record, 12).ok_or_else(invalid_attribute_data)?;
    let returned_file = read_u32(record, 16).ok_or_else(invalid_attribute_data)?;
    let mut offset = 24usize;

    let name_reference = offset;
    let name_pointer = record
        .get(offset..offset + 8)
        .ok_or_else(invalid_attribute_data)?;
    let name_offset = i32::from_ne_bytes(
        name_pointer[0..4]
            .try_into()
            .map_err(|_| invalid_attribute_data())?,
    );
    let name_length = u32::from_ne_bytes(
        name_pointer[4..8]
            .try_into()
            .map_err(|_| invalid_attribute_data())?,
    ) as usize;
    offset += 8;
    if returned_common & libc::ATTR_CMN_NAME == 0 || name_length == 0 {
        return Err(invalid_attribute_data());
    }
    let name_start = (name_reference as isize)
        .checked_add(name_offset as isize)
        .filter(|value| *value >= 0)
        .map(|value| value as usize)
        .ok_or_else(invalid_attribute_data)?;
    let name_end = name_start
        .checked_add(name_length)
        .filter(|value| *value <= record.len())
        .ok_or_else(invalid_attribute_data)?;
    let mut raw_name = record[name_start..name_end].to_vec();
    if raw_name.last() == Some(&0) {
        raw_name.pop();
    }
    let name = String::from_utf8_lossy(&raw_name).into_owned();
    if is_hidden_name(&name) {
        return Ok(None);
    }

    let object_type = if returned_common & libc::ATTR_CMN_OBJTYPE != 0 {
        let value = read_u32(record, offset).ok_or_else(invalid_attribute_data)?;
        offset += 4;
        Some(value)
    } else {
        None
    };
    let modified = if returned_common & libc::ATTR_CMN_MODTIME != 0 {
        let seconds = read_i64(record, offset).ok_or_else(invalid_attribute_data)?;
        let nanos = read_i64(record, offset + 8).ok_or_else(invalid_attribute_data)?;
        offset += 16;
        system_time_from_timespec(seconds, nanos)
    } else {
        None
    };
    let size = if returned_dir & libc::ATTR_DIR_DATALENGTH != 0
        || returned_file & libc::ATTR_FILE_DATALENGTH != 0
    {
        let value = read_i64(record, offset).ok_or_else(invalid_attribute_data)?;
        Some(value)
    } else {
        None
    };

    let mut entry_path = root.to_path_buf();
    entry_path.push(std::ffi::OsString::from_vec(raw_name));
    let is_symlink = object_type == Some(VNODE_SYMLINK);
    if is_symlink || size.is_none() || modified.is_none() {
        let Ok(metadata) = fs::metadata(&entry_path) else {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        };
        return Ok(Some(file_entry_from_metadata(entry_path, name, &metadata)));
    }

    let kind = if object_type == Some(VNODE_DIRECTORY) {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    let size = size
        .and_then(|value| u64::try_from(value).ok())
        .ok_or_else(invalid_attribute_data)?;
    let extension = entry_path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    Ok(Some(FileEntry {
        path: entry_path,
        name,
        kind,
        size,
        modified,
        extension,
        git_status: None,
        svn_status: None,
    }))
}

#[cfg(target_os = "macos")]
fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let value = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_ne_bytes(value.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn read_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let value = bytes.get(offset..offset.checked_add(8)?)?;
    Some(i64::from_ne_bytes(value.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn invalid_attribute_data() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

#[cfg(target_os = "macos")]
fn system_time_from_timespec(seconds: i64, nanos: i64) -> Option<SystemTime> {
    if !(0..1_000_000_000).contains(&nanos) {
        return None;
    }
    let total_nanos = i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    if total_nanos >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_nanos(total_nanos as u64))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_nanos((-total_nanos) as u64))
    }
}

fn folder_error(action: &str, error: &io::Error) -> String {
    let reason = match error.kind() {
        io::ErrorKind::PermissionDenied => "拒绝访问。此文件夹可能受系统保护",
        io::ErrorKind::NotFound => "路径不存在",
        _ => return format!("无法{action}文件夹：{error}"),
    };
    format!("无法{action}文件夹：{reason}。")
}

pub fn search_directory(
    root: &Path,
    query: &str,
    sort: SortSpec,
    cancel: &AtomicBool,
) -> Result<Option<SearchSnapshot>, String> {
    let query = query.trim();
    if query.is_empty() || cancel.load(AtomicOrdering::Relaxed) {
        return Ok(None);
    }
    if let Some(slot) = directory_search_cache_slot(root)
        && let Ok(result) = slot.search(query, sort, cancel)
    {
        return Ok(result);
    }
    search_directory_inner(
        root,
        query,
        sort,
        SearchFilters::default(),
        cancel,
        true,
        DIRECTORY_SEARCH_THREADS,
    )
}

pub fn search_global_names(
    roots: &[PathBuf],
    query: &str,
    cancel: &AtomicBool,
) -> Result<Option<GlobalNameSearchSnapshot>, String> {
    search_global_names_with_filters(roots, query, SearchFilters::default(), cancel)
}

pub fn search_global_names_with_filters(
    roots: &[PathBuf],
    query: &str,
    filters: SearchFilters,
    cancel: &AtomicBool,
) -> Result<Option<GlobalNameSearchSnapshot>, String> {
    #[cfg(test)]
    GLOBAL_NAME_SEARCH_WALKS.with(|count| count.set(count.get() + 1));
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let roots = normalize_search_roots(roots);
    if roots.is_empty() {
        return Err("没有可搜索的文件夹".to_string());
    }

    let mut snapshots = Vec::new();
    for roots in roots.chunks(GLOBAL_NAME_SEARCH_ROOT_THREADS) {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Ok(None);
        }
        let chunk = std::thread::scope(|scope| {
            let handles = roots
                .iter()
                .map(|root| {
                    scope.spawn(move || {
                        search_directory_inner(
                            root,
                            query,
                            SortSpec::default(),
                            filters,
                            cancel,
                            true,
                            GLOBAL_NAME_SEARCH_THREADS,
                        )
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .map_err(|_| "搜索任务未正确结束".to_string())?
                })
                .collect::<Result<Vec<_>, String>>()
        })?;
        snapshots.extend(chunk);
    }

    let mut entries = Vec::<FileEntry>::new();
    let mut truncated = false;
    for snapshot in snapshots.into_iter().flatten() {
        truncated |= snapshot.truncated;
        entries.extend(snapshot.entries);
    }

    sort_global_name_entries(&mut entries, query);
    let mut seen = HashSet::new();
    entries.retain(|entry| seen.insert(path_key(&entry.path)));
    truncated |= entries.len() > SEARCH_RESULT_LIMIT;
    entries.truncate(SEARCH_RESULT_LIMIT);

    if cancel.load(AtomicOrdering::Relaxed) {
        return Ok(None);
    }

    Ok(Some(GlobalNameSearchSnapshot {
        roots,
        query: query.to_string(),
        entries,
        truncated,
        partial: false,
    }))
}

fn search_directory_inner(
    root: &Path,
    query: &str,
    sort: SortSpec,
    filters: SearchFilters,
    cancel: &AtomicBool,
    prune_generated: bool,
    threads: usize,
) -> Result<Option<SearchSnapshot>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let query_lower = query.to_lowercase();
    let entries = Arc::new(Mutex::new(Vec::<FileEntry>::new()));
    let truncated = Arc::new(AtomicBool::new(false));

    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(true)
        .follow_links(false)
        .threads(threads.max(1))
        .same_file_system(false);
    if prune_generated {
        builder.filter_entry(|entry| {
            entry.depth() == 0
                || !entry
                    .file_type()
                    .is_some_and(|file_type| file_type.is_dir())
                || !is_generated_search_directory(entry.path())
        });
    }

    if threads <= 1 {
        let _priority_guard = LowPriorityGuard::new();
        for result in builder.build() {
            let state =
                handle_search_entry(result, &query_lower, filters, &entries, &truncated, cancel);
            if matches!(state, WalkState::Quit) {
                break;
            }
        }
    } else {
        builder.build_parallel().run(|| {
            let entries = Arc::clone(&entries);
            let truncated = Arc::clone(&truncated);
            let query_lower = query_lower.clone();
            Box::new(move |result| {
                handle_search_entry(result, &query_lower, filters, &entries, &truncated, cancel)
            })
        });
    }

    if cancel.load(AtomicOrdering::Relaxed) {
        return Ok(None);
    }
    let entries = Arc::try_unwrap(entries)
        .map_err(|_| "搜索任务未正确结束".to_string())?
        .into_inner()
        .map_err(|_| "搜索结果锁损坏".to_string())?;
    let has_more = entries.len() > SEARCH_RESULT_LIMIT;
    let mut entries = rank_search_entries(entries, root, query, sort);
    entries.truncate(SEARCH_RESULT_LIMIT);
    Ok(Some(SearchSnapshot {
        root: root.to_path_buf(),
        query: query.to_string(),
        entries,
        truncated: truncated.load(AtomicOrdering::Relaxed) || has_more,
    }))
}

fn handle_search_entry(
    result: Result<ignore::DirEntry, ignore::Error>,
    query_lower: &str,
    filters: SearchFilters,
    entries: &Mutex<Vec<FileEntry>>,
    truncated: &AtomicBool,
    cancel: &AtomicBool,
) -> WalkState {
    if cancel.load(AtomicOrdering::Relaxed) || truncated.load(AtomicOrdering::Relaxed) {
        return WalkState::Quit;
    }
    let Ok(item) = result else {
        return WalkState::Continue;
    };
    if item.depth() == 0 {
        return WalkState::Continue;
    }
    let name = item.file_name().to_string_lossy().into_owned();
    if is_hidden_name(&name) {
        let is_dir = item.file_type().is_some_and(|file_type| file_type.is_dir());
        return if is_dir {
            WalkState::Skip
        } else {
            WalkState::Continue
        };
    }
    if !name.to_lowercase().contains(query_lower) {
        return WalkState::Continue;
    }
    let is_dir = item.file_type().is_some_and(|file_type| file_type.is_dir());
    let Ok(metadata) = item.metadata() else {
        return if is_dir {
            WalkState::Skip
        } else {
            WalkState::Continue
        };
    };
    if is_hidden(&metadata, &name) {
        return if is_dir {
            WalkState::Skip
        } else {
            WalkState::Continue
        };
    }
    if !filters.matches(item.path(), is_dir, metadata.modified().ok()) {
        return WalkState::Continue;
    }

    let Ok(mut entries) = entries.lock() else {
        return WalkState::Quit;
    };
    if entries.len() > SEARCH_RESULT_LIMIT {
        truncated.store(true, AtomicOrdering::Relaxed);
        return WalkState::Quit;
    }
    entries.push(file_entry_from_metadata(
        item.path().to_path_buf(),
        name,
        &metadata,
    ));
    WalkState::Continue
}

fn normalize_search_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    roots
        .iter()
        .filter(|root| !root.as_os_str().is_empty())
        .filter(|root| seen.insert(path_key(root)))
        .cloned()
        .collect()
}

fn path_key(path: &Path) -> String {
    let value = path.to_string_lossy().to_string();
    if cfg!(windows) {
        value.to_lowercase()
    } else {
        value
    }
}

pub(crate) fn is_generated_search_directory(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_lowercase();
    if cfg!(target_os = "macos")
        && matches!(
            name.as_str(),
            "system"
                | "usr"
                | "bin"
                | "sbin"
                | "private"
                | "cores"
                | "dev"
                | "volumes"
                | "library"
                | ".spotlight-v100"
                | ".documentrevisions-v100"
                | ".fseventsd"
                | ".trashes"
        )
    {
        return true;
    }
    if cfg!(windows)
        && matches!(
            name.as_str(),
            "$recycle.bin"
                | "$windows.~bt"
                | "$windows.~ws"
                | "system volume information"
                | "recovery"
                | "perflogs"
                | "windows"
                | "program files"
                | "program files (x86)"
                | "programdata"
        )
    {
        return true;
    }
    matches!(
        name.as_str(),
        ".git"
            | ".svn"
            | ".hg"
            | "node_modules"
            | "target"
            | "build"
            | "dist"
            | ".cache"
            | "name-index-v2"
            | "name-index-v3"
            | "search-index-v1"
            | "search-index-v2"
    )
}

pub(crate) fn has_generated_parent(path: &Path, root: &Path) -> bool {
    let root_key = path_key(root);
    let mut current = path.parent();
    while let Some(parent) = current {
        if path_key(parent) == root_key {
            break;
        }
        if is_generated_search_directory(parent) {
            return true;
        }
        current = parent.parent();
    }
    false
}

pub(crate) fn sort_global_name_entries(entries: &mut [FileEntry], query: &str) {
    entries.sort_by(|left, right| {
        name_match_rank(&right.name, query)
            .cmp(&name_match_rank(&left.name, query))
            .then_with(|| right.is_dir().cmp(&left.is_dir()))
            .then_with(|| {
                search_path_quality_rank(&right.path).cmp(&search_path_quality_rank(&left.path))
            })
            .then_with(|| {
                left.path
                    .components()
                    .count()
                    .cmp(&right.path.components().count())
            })
            .then_with(|| right.modified.cmp(&left.modified))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.path.cmp(&right.path))
    });
}

fn name_match_rank(name: &str, query: &str) -> u8 {
    let name = name.to_lowercase();
    let query = query.to_lowercase();
    let stem = Path::new(&name)
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.clone());
    if name == query || stem == query {
        return 4;
    }
    if name.starts_with(&query) {
        return 3;
    }
    if name
        .split(|character: char| !character.is_alphanumeric())
        .any(|token| token == query)
    {
        return 2;
    }
    1
}

pub(crate) fn search_path_quality_rank(path: &Path) -> i16 {
    let mut score = 0i16;
    for component in path.components() {
        let Some(segment) = component.as_os_str().to_str() else {
            continue;
        };
        let segment = segment.to_lowercase();
        if matches!(
            segment.as_str(),
            "trunk" | "main" | "master" | "develop" | "development" | "active" | "src" | "source"
        ) {
            score += 2;
        } else if segment.starts_with("publish")
            || matches!(
                segment.as_str(),
                "release"
                    | "releases"
                    | "dist"
                    | "build"
                    | "target"
                    | "out"
                    | "output"
                    | "archive"
                    | "archives"
                    | "backup"
                    | "backups"
                    | "bak"
                    | "cache"
                    | "temp"
                    | "tmp"
            )
        {
            score -= 2;
        }
    }
    score.clamp(-6, 6)
}

pub(crate) fn file_entry_from_metadata(
    path: PathBuf,
    name: String,
    metadata: &Metadata,
) -> FileEntry {
    let kind = if metadata.is_dir() {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    FileEntry {
        path,
        name,
        kind,
        size: metadata.len(),
        modified: metadata.modified().ok(),
        extension,
        git_status: None,
        svn_status: None,
    }
}

fn compare_entries(left: &FileEntry, right: &FileEntry, spec: SortSpec) -> Ordering {
    group_order(left, right).then_with(|| {
        let order = match spec.key {
            SortKey::Name => compare_names(left, right),
            SortKey::Vcs => left.vcs_rank().cmp(&right.vcs_rank()),
            SortKey::Modified => left.modified.cmp(&right.modified),
            SortKey::Kind => left
                .extension
                .cmp(&right.extension)
                .then_with(|| compare_names(left, right)),
            SortKey::Size => left.size.cmp(&right.size),
        };
        if spec.ascending {
            order
        } else {
            order.reverse()
        }
    })
}

struct PreparedSortEntry<'a> {
    is_dir: bool,
    name_lower: Cow<'a, str>,
    name: &'a str,
    extension: &'a str,
    size: u64,
    modified: Option<SystemTime>,
    vcs_rank: u8,
}

impl<'a> PreparedSortEntry<'a> {
    fn new(entry: &'a FileEntry) -> Self {
        let name_lower = if entry.name.chars().any(char::is_uppercase) {
            Cow::Owned(entry.name.to_lowercase())
        } else {
            Cow::Borrowed(entry.name.as_str())
        };
        Self {
            is_dir: entry.is_dir(),
            name_lower,
            name: &entry.name,
            extension: &entry.extension,
            size: entry.size,
            modified: entry.modified,
            vcs_rank: entry.vcs_rank(),
        }
    }
}

fn compare_prepared_entries(
    left: &PreparedSortEntry<'_>,
    right: &PreparedSortEntry<'_>,
    spec: SortSpec,
) -> Ordering {
    let group = match (left.is_dir, right.is_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => Ordering::Equal,
    };
    group.then_with(|| {
        let order = match spec.key {
            SortKey::Name => left
                .name_lower
                .cmp(&right.name_lower)
                .then_with(|| left.name.cmp(right.name)),
            SortKey::Vcs => left.vcs_rank.cmp(&right.vcs_rank),
            SortKey::Modified => left.modified.cmp(&right.modified),
            SortKey::Kind => left.extension.cmp(right.extension).then_with(|| {
                left.name_lower
                    .cmp(&right.name_lower)
                    .then_with(|| left.name.cmp(right.name))
            }),
            SortKey::Size => left.size.cmp(&right.size),
        };
        if spec.ascending {
            order
        } else {
            order.reverse()
        }
    })
}

fn apply_permutation<T>(values: &mut [T], mut order: Vec<usize>) {
    // `order[new_index]` is the old index that moves here. Invert it before applying swaps:
    // `order[old_index]` then says where that value currently needs to go.
    let mut source_at_destination = order;
    order = vec![0; source_at_destination.len()];
    for (destination, source) in source_at_destination.drain(..).enumerate() {
        order[source] = destination;
    }
    for index in 0..order.len() {
        while order[index] != index {
            let target = order[index];
            values.swap(index, target);
            order.swap(index, target);
        }
    }
}

fn prepared_order(keys: &[PreparedSortEntry<'_>], spec: SortSpec) -> Vec<usize> {
    let mut order = (0..keys.len()).collect::<Vec<_>>();
    order.sort_by(|left, right| compare_prepared_entries(&keys[*left], &keys[*right], spec));
    order
}

pub fn sort_entries(entries: &mut [FileEntry], spec: SortSpec) {
    if entries.len() < 2 {
        return;
    }

    // Comparison-based sorting otherwise lowercases both names at every comparison. Prepare
    // the expensive keys once, sort indices, then apply the permutation without cloning entries.
    let order = {
        let keys = entries
            .iter()
            .map(PreparedSortEntry::new)
            .collect::<Vec<_>>();
        prepared_order(&keys, spec)
    };
    apply_permutation(entries, order);
}

/// Sorts only when the prepared comparison keys are not already monotonic. UI layers receive
/// listings already sorted by the core loader, so this avoids preparing and sorting them again.
#[cfg_attr(not(feature = "windows-ui"), allow(dead_code))]
pub fn sort_entries_if_needed(entries: &mut [FileEntry], spec: SortSpec) -> bool {
    if entries.len() < 2 {
        return false;
    }
    let order = {
        let keys = entries
            .iter()
            .map(PreparedSortEntry::new)
            .collect::<Vec<_>>();
        if keys
            .windows(2)
            .all(|pair| compare_prepared_entries(&pair[0], &pair[1], spec).is_le())
        {
            None
        } else {
            Some(prepared_order(&keys, spec))
        }
    };
    let Some(order) = order else {
        return false;
    };
    apply_permutation(entries, order);
    true
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct SearchRank {
    tier: u8,
    depth: usize,
    position: usize,
    name_len: usize,
}

fn search_match_tier(name_lower: &str, query_lower: &str, position: usize) -> u8 {
    if name_lower == query_lower {
        0
    } else if position == 0 {
        1
    } else if name_lower[..position]
        .chars()
        .next_back()
        .is_some_and(is_name_separator)
    {
        2
    } else {
        3
    }
}

fn is_name_separator(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character,
            '-' | '_' | '.' | ',' | '(' | ')' | '[' | ']' | '{' | '}' | '+' | '&' | '@' | '#'
        )
}

fn search_rank(entry: &FileEntry, root: &Path, query_lower: &str) -> SearchRank {
    let name_lower = entry.name.to_lowercase();
    let position = name_lower.find(query_lower).unwrap_or(usize::MAX);
    let depth = entry
        .path
        .strip_prefix(root)
        .map(|relative| relative.components().count().saturating_sub(1))
        .unwrap_or(usize::MAX);
    SearchRank {
        tier: if position == usize::MAX {
            4
        } else {
            search_match_tier(&name_lower, query_lower, position)
        },
        depth,
        position,
        name_len: name_lower.chars().count(),
    }
}

fn rank_search_entries(
    entries: Vec<FileEntry>,
    root: &Path,
    query: &str,
    spec: SortSpec,
) -> Vec<FileEntry> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return entries;
    }
    let mut ranked = entries
        .into_iter()
        .map(|entry| (search_rank(&entry, root, &query_lower), entry))
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_rank, left), (right_rank, right)| {
        left_rank
            .cmp(right_rank)
            .then_with(|| compare_entries(left, right, spec))
            .then_with(|| left.path.cmp(&right.path))
    });
    ranked
        .into_iter()
        .map(|(_, entry)| entry)
        .collect::<Vec<_>>()
}

fn group_order(left: &FileEntry, right: &FileEntry) -> Ordering {
    match (left.is_dir(), right.is_dir()) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

fn compare_names(left: &FileEntry, right: &FileEntry) -> Ordering {
    left.name
        .to_lowercase()
        .cmp(&right.name.to_lowercase())
        .then_with(|| left.name.cmp(&right.name))
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let bytes_f = bytes as f64;
    if bytes_f < KB {
        format!("{bytes} B")
    } else if bytes_f < MB {
        format!("{:.1} KB", bytes_f / KB)
    } else if bytes_f < GB {
        format!("{:.1} MB", bytes_f / MB)
    } else if bytes_f < TB {
        format!("{:.1} GB", bytes_f / GB)
    } else {
        format!("{:.1} TB", bytes_f / TB)
    }
}

pub fn type_label(kind: EntryKind, extension: &str) -> String {
    if kind == EntryKind::Directory {
        return "文件夹".to_string();
    }
    let category = match extension {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => "图像",
        "txt" | "md" | "log" | "ini" | "toml" | "yaml" | "yml" | "json" => "文本文档",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" => "文档",
        "xmind" | "mm" | "freemind" | "opml" | "opmlm" => "思维导图",
        "zip" | "7z" | "rar" | "tar" | "gz" => "压缩文件",
        "exe" | "msi" => "应用",
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "html" | "css" | "c" | "cpp" | "h" | "cs"
        | "java" | "go" | "kt" => "源代码",
        "mp3" | "wav" | "flac" | "aac" | "ogg" => "音频",
        "mp4" | "mkv" | "mov" | "avi" | "webm" => "视频",
        _ => return "文件".to_string(),
    };
    if extension.is_empty() {
        category.to_string()
    } else {
        format!("{} {}", extension.to_uppercase(), category)
    }
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let target = parent.join(name.trim());
    if target.exists() {
        return Err("同名项目已经存在".to_string());
    }
    fs::create_dir(&target).map_err(|error| format!("新建文件夹失败：{error}"))?;
    Ok(target)
}

pub fn create_file(parent: &Path, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let target = parent.join(name.trim());
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                "同名项目已经存在".to_string()
            } else {
                format!("新建文件失败：{error}")
            }
        })?;
    Ok(target)
}

pub fn rename_entry(path: &Path, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let Some(parent) = path.parent() else {
        return Err("不能重命名根目录".to_string());
    };
    let target = parent.join(name.trim());
    if target == path {
        return Ok(target);
    }
    if target.exists() {
        return Err("同名项目已经存在".to_string());
    }
    fs::rename(path, &target).map_err(|error| format!("重命名失败：{error}"))?;
    Ok(target)
}

pub fn recycle_entry(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::recycle_bin::recycle(path)
    }
    #[cfg(not(windows))]
    {
        trash::delete(path).map_err(|error| format!("移到回收站失败：{error}"))
    }
}

#[cfg(target_os = "windows")]
pub fn open_file(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let operation = "open\0".encode_utf16().collect::<Vec<_>>();
    let file = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let directory = directory
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR(directory.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code > 32 {
        return Ok(());
    }
    let reason = match code {
        0 => "系统资源不足",
        2 => "文件或文件夹不存在",
        3 => "路径不存在",
        5 => "拒绝访问",
        31 => "没有关联的默认程序",
        _ => return Err(format!("打开文件失败：Windows 错误 {code}")),
    };
    Err(format!("打开文件失败：{reason}"))
}

#[cfg(not(target_os = "windows"))]
pub fn open_file(path: &Path) -> Result<(), String> {
    open::that(path).map_err(|error| format!("打开文件失败：{error}"))
}

pub fn validate_name(name: &str) -> Result<(), String> {
    crate::platform::validate_file_name(name)
}

#[cfg(target_os = "windows")]
pub(crate) fn is_hidden(metadata: &Metadata, _name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
    metadata.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn is_hidden(_metadata: &Metadata, name: &str) -> bool {
    is_hidden_name(name)
}

fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(name: &str, kind: EntryKind, size: u64) -> FileEntry {
        FileEntry {
            path: PathBuf::from(name),
            name: name.to_string(),
            kind,
            size,
            modified: None,
            extension: Path::new(name)
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            git_status: None,
            svn_status: None,
        }
    }

    fn entry_at(path: &str) -> FileEntry {
        let path = PathBuf::from(path);
        FileEntry {
            name: path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default(),
            extension: path
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            path,
            kind: EntryKind::File,
            size: 0,
            modified: None,
            git_status: None,
            svn_status: None,
        }
    }

    #[test]
    fn ranks_search_results_by_match_quality_then_depth() {
        let root = PathBuf::from("root");
        let entries = vec![
            entry_at("root/xtarget.txt"),
            entry_at("root/other/target.rs"),
            entry_at("root/my-target.txt"),
            entry_at("root/deep/target"),
            entry_at("root/target.rs"),
            entry_at("root/target"),
        ];
        let ranked = rank_search_entries(entries, &root, "target", SortSpec::default());
        let paths = ranked
            .iter()
            .map(|entry| entry.path.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            vec![
                "root/target",
                "root/deep/target",
                "root/target.rs",
                "root/other/target.rs",
                "root/my-target.txt",
                "root/xtarget.txt",
            ]
        );
    }

    #[test]
    fn ranks_case_insensitive_matches_and_shorter_names_first() {
        let root = PathBuf::from("root");
        let entries = vec![
            entry_at("root/targeting.md"),
            entry_at("root/TARGET.txt"),
            entry_at("root/Target"),
        ];
        let ranked = rank_search_entries(entries, &root, "target", SortSpec::default());
        let names = ranked
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["Target", "TARGET.txt", "targeting.md"]);
    }

    #[test]
    fn uses_column_sort_to_break_search_rank_ties() {
        let root = PathBuf::from("root");
        let entries = vec![entry_at("root/xa.txt"), entry_at("root/ya.txt")];
        let ascending = rank_search_entries(entries.clone(), &root, "a", SortSpec::default());
        assert_eq!(
            ascending
                .iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>(),
            vec!["xa.txt", "ya.txt"]
        );

        let descending = rank_search_entries(
            entries,
            &root,
            "a",
            SortSpec {
                key: SortKey::Name,
                ascending: false,
            },
        );
        assert_eq!(
            descending
                .iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>(),
            vec!["ya.txt", "xa.txt"]
        );
    }

    #[test]
    fn sorts_directories_before_files() {
        let mut entries = vec![
            entry("alpha.txt", EntryKind::File, 20),
            entry("zeta", EntryKind::Directory, 0),
            entry("beta.txt", EntryKind::File, 10),
        ];
        sort_entries(&mut entries, SortSpec::default());
        assert_eq!(entries[0].name, "zeta");
        assert_eq!(entries[1].name, "alpha.txt");
        assert_eq!(entries[2].name, "beta.txt");
    }

    #[test]
    fn optimized_sort_matches_reference_order_for_every_key() {
        let mut entries = vec![
            entry("delta.txt", EntryKind::File, 30),
            entry("Alpha.txt", EntryKind::File, 10),
            entry("folder-b", EntryKind::Directory, 5),
            entry("alpha.rs", EntryKind::File, 10),
            entry("Folder-A", EntryKind::Directory, 5),
            entry("beta.txt", EntryKind::File, 20),
        ];
        entries[0].modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(4));
        entries[1].modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(2));
        entries[2].modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1));
        entries[3].modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(3));
        entries[5].git_status = Some(VcsStatus::Modified);

        for key in [
            SortKey::Name,
            SortKey::Vcs,
            SortKey::Modified,
            SortKey::Kind,
            SortKey::Size,
        ] {
            for ascending in [true, false] {
                let spec = SortSpec { key, ascending };
                let mut expected = entries.clone();
                expected.sort_by(|left, right| compare_entries(left, right, spec));
                let mut actual = entries.clone();
                sort_entries(&mut actual, spec);
                assert_eq!(actual, expected, "{key:?} ascending={ascending}");
            }
        }
    }

    #[test]
    fn sort_entries_if_needed_is_idempotent() {
        let mut entries = vec![
            entry("zeta.txt", EntryKind::File, 1),
            entry("Alpha.txt", EntryKind::File, 1),
        ];
        assert!(sort_entries_if_needed(&mut entries, SortSpec::default()));
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha.txt", "zeta.txt"]
        );
        assert!(!sort_entries_if_needed(&mut entries, SortSpec::default()));
    }

    #[test]
    fn sorts_by_size_without_mixing_file_types() {
        let mut entries = vec![
            entry("small.txt", EntryKind::File, 1),
            entry("large.txt", EntryKind::File, 100),
            entry("folder", EntryKind::Directory, 0),
        ];
        sort_entries(
            &mut entries,
            SortSpec {
                key: SortKey::Size,
                ascending: false,
            },
        );
        assert_eq!(entries[0].name, "folder");
        assert_eq!(entries[1].name, "large.txt");
        assert_eq!(entries[2].name, "small.txt");
    }

    #[test]
    fn formats_sizes_with_binary_units() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    #[ignore = "run explicitly for the runtime performance matrix"]
    fn benchmark_load_directory_50000_name_sort() {
        use std::time::Instant;

        const ENTRY_COUNT: usize = 50_000;
        const SAMPLES: usize = 20;
        const WARMUPS: usize = 3;

        let root = std::env::temp_dir().join(format!(
            "kite-load-directory-50000-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create benchmark directory");
        for index in 0..ENTRY_COUNT {
            let name = if index % 101 == 0 {
                format!("needle-{index:06}.txt")
            } else {
                format!("file-{index:06}.txt")
            };
            fs::write(root.join(name), b"x").expect("write benchmark entry");
        }

        let mut samples = Vec::with_capacity(SAMPLES);
        for iteration in 0..(WARMUPS + SAMPLES) {
            let started = Instant::now();
            let snapshot =
                load_directory(&root, SortSpec::default()).expect("load benchmark directory");
            let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
            assert_eq!(snapshot.entries.len(), ENTRY_COUNT);
            if iteration >= WARMUPS {
                samples.push(elapsed_ms);
            }
        }
        samples.sort_by(f64::total_cmp);
        let percentile = |fraction: f64| {
            let index = ((samples.len() - 1) as f64 * fraction).round() as usize;
            samples[index]
        };
        eprintln!(
            "load_directory_50000_name_sort: p50={:.3} ms p95={:.3} ms min={:.3} ms max={:.3} ms n={}",
            percentile(0.50),
            percentile(0.95),
            samples[0],
            samples[samples.len() - 1],
            samples.len()
        );

        fs::remove_dir_all(root).expect("remove benchmark directory");
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "launches a visible batch process"]
    fn opens_batch_files_in_their_parent_directory() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("kite-batch-cwd-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).expect("create batch directory");
        let result_path = root.join("result.txt");
        let batch_path = root.join("capture-cwd.bat");
        let batch = format!("@echo off\r\ncd > \"{}\"\r\n", result_path.display());
        fs::write(&batch_path, batch).expect("write batch file");

        open_file(&batch_path).expect("launch batch file");
        let mut actual = String::new();
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            if let Ok(value) = fs::read_to_string(&result_path) {
                actual = value.trim().to_string();
                break;
            }
        }

        assert!(!actual.is_empty(), "batch file did not run");
        assert!(crate::platform::paths_equal(Path::new(&actual), &root));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn identifies_known_file_types() {
        assert_eq!(type_label(EntryKind::Directory, ""), "文件夹");
        assert_eq!(type_label(EntryKind::File, "rs"), "RS 源代码");
        assert_eq!(type_label(EntryKind::File, "xyz"), "文件");
    }

    #[test]
    fn rejects_unsafe_names() {
        assert!(validate_name("").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("bad/name").is_err());
        assert!(validate_name("valid-name.txt").is_ok());
        #[cfg(target_os = "windows")]
        {
            assert!(validate_name("bad:name").is_err());
            assert!(validate_name("bad.").is_err());
        }
    }

    #[test]
    fn creates_an_empty_file_and_rejects_duplicate_names() {
        let root = std::env::temp_dir().join(format!(
            "kite-create-file-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create test folder");

        let created = create_file(&root, "notes.txt").expect("create file");
        assert!(created.is_file());
        assert_eq!(fs::metadata(&created).expect("file metadata").len(), 0);
        assert_eq!(
            create_file(&root, "notes.txt").unwrap_err(),
            "同名项目已经存在"
        );

        fs::remove_dir_all(root).expect("clean test folder");
    }

    #[cfg(unix)]
    #[test]
    fn loads_symlink_target_metadata() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!(
            "kite-symlink-metadata-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(root.join("target-folder")).expect("create target folder");
        fs::write(root.join("target.txt"), b"target").expect("write target file");
        symlink("target.txt", root.join("linked.txt")).expect("create file symlink");
        symlink("target-folder", root.join("linked-folder")).expect("create folder symlink");

        let snapshot = load_directory(&root, SortSpec::default()).expect("load directory");
        let linked_file = snapshot
            .entries
            .iter()
            .find(|entry| entry.name == "linked.txt")
            .expect("linked file");
        assert_eq!(linked_file.kind, EntryKind::File);
        assert_eq!(linked_file.size, 6);
        let linked_folder = snapshot
            .entries
            .iter()
            .find(|entry| entry.name == "linked-folder")
            .expect("linked folder");
        assert_eq!(linked_folder.kind, EntryKind::Directory);

        fs::remove_dir_all(root).expect("clean test directory");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bulk_directory_listing_matches_portable_listing() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!(
            "kite-bulk-listing-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(root.join("directory")).expect("create directory");
        fs::create_dir_all(root.join(".hidden")).expect("create hidden directory");
        fs::write(root.join("alpha.txt"), b"alpha").expect("write alpha");
        fs::write(root.join("MixedCase.RS"), b"source").expect("write mixed case");
        fs::write(root.join("附件.txt"), b"unicode").expect("write unicode");
        fs::write(root.join(".hidden-file"), b"hidden").expect("write hidden file");
        symlink("alpha.txt", root.join("linked.txt")).expect("create symlink");

        let (mut bulk, bulk_skipped) = load_directory_bulk(&root)
            .expect("bulk list")
            .expect("bulk listing support");
        let (mut portable, portable_skipped) =
            load_directory_portable(&root).expect("portable list");
        sort_entries(&mut bulk, SortSpec::default());
        sort_entries(&mut portable, SortSpec::default());

        assert_eq!(bulk, portable);
        assert_eq!(bulk_skipped, portable_skipped);
        assert_eq!(bulk.len(), 5);

        fs::remove_dir_all(root).expect("clean test directory");
    }

    #[test]
    fn cached_directory_snapshot_reuses_arc_and_invalidates() {
        let _guard = DIRECTORY_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let root = std::env::temp_dir().join(format!(
            "kite-directory-cache-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create cache fixture");
        fs::write(root.join("alpha.txt"), b"alpha").expect("write alpha");
        clear_directory_cache();

        let first = load_directory_cached(&root, SortSpec::default()).expect("first cached load");
        let second = load_directory_cached(&root, SortSpec::default()).expect("second cached load");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.entries.len(), 1);

        fs::write(root.join("beta.txt"), b"beta").expect("write beta");
        invalidate_directory_cache_for_paths(&[root.join("beta.txt")]);
        let third = load_directory_cached(&root, SortSpec::default()).expect("reloaded listing");
        assert!(!Arc::ptr_eq(&first, &third));
        assert_eq!(third.entries.len(), 2);
        assert!(third.entries.iter().any(|entry| entry.name == "beta.txt"));
        assert!(third.revision > first.revision);

        clear_directory_cache();
        fs::remove_dir_all(&root).expect("remove cache fixture");
    }

    #[test]
    fn cache_watcher_invalidates_in_place_file_changes() {
        let _guard = DIRECTORY_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let root = std::env::temp_dir().join(format!(
            "kite-directory-watch-invalidate-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create watch-invalidated fixture");
        let file = root.join("payload.bin");
        fs::write(&file, b"a").expect("write initial payload");
        clear_directory_cache();
        let initial = load_directory_cached(&root, SortSpec::default()).expect("initial load");
        assert_eq!(initial.entries[0].size, 1);

        fs::write(&file, vec![b'x'; 128]).expect("resize payload");
        let mut updated = false;
        for _ in 0..150 {
            let snapshot =
                load_directory_cached(&root, SortSpec::default()).expect("reload watched dir");
            if snapshot.entries[0].size == 128 {
                updated = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        clear_directory_cache();
        fs::remove_dir_all(&root).expect("remove watch-invalidated fixture");
        assert!(
            updated,
            "directory watcher did not invalidate an in-place file change"
        );
    }

    #[test]
    fn concurrent_cached_loads_share_one_snapshot() {
        let _guard = DIRECTORY_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        use std::sync::Barrier;

        let root = std::env::temp_dir().join(format!(
            "kite-directory-coalesce-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create coalesce fixture");
        for index in 0..512 {
            fs::write(root.join(format!("item-{index:04}.txt")), b"x").expect("write item");
        }
        clear_directory_cache();
        let barrier = Arc::new(Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let root = root.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    load_directory_cached(&root, SortSpec::default()).expect("coalesced load")
                })
            })
            .collect::<Vec<_>>();
        let snapshots = handles
            .into_iter()
            .map(|handle| handle.join().expect("load thread"))
            .collect::<Vec<_>>();
        assert!(
            snapshots
                .iter()
                .all(|snapshot| Arc::ptr_eq(&snapshots[0], snapshot))
        );
        assert_eq!(snapshots[0].entries.len(), 512);

        clear_directory_cache();
        fs::remove_dir_all(&root).expect("remove coalesce fixture");
    }

    #[test]
    fn loads_and_searches_a_temporary_directory() {
        let root = std::env::temp_dir().join(format!(
            "kite-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(root.join("nested")).expect("create nested test folder");
        fs::create_dir_all(root.join(".hidden")).expect("create hidden test folder");
        fs::write(root.join("hello.txt"), b"hello").expect("write test file");
        fs::write(root.join("another-target.md"), b"markdown").expect("write matching file");
        fs::write(root.join("nested").join("target.log"), b"log").expect("write nested test file");
        fs::write(root.join(".hidden").join("target-secret.txt"), b"secret")
            .expect("write hidden matching file");

        let snapshot = load_directory(&root, SortSpec::default()).expect("load directory");
        assert!(snapshot.entries.iter().any(|item| item.name == "hello.txt"));
        assert!(snapshot.entries.iter().any(|item| item.name == "nested"));
        assert!(
            snapshot
                .entries
                .iter()
                .all(|item| !item.name.starts_with('.'))
        );
        let hello = snapshot
            .entries
            .iter()
            .find(|item| item.name == "hello.txt")
            .expect("hello entry");
        assert_eq!(hello.size, 5);
        assert!(hello.modified.is_some());

        let cancel = AtomicBool::new(false);
        let result = search_directory(&root, "target", SortSpec::default(), &cancel)
            .expect("search directory")
            .expect("non-empty search");
        assert_eq!(result.entries.len(), 2);
        assert_eq!(result.entries[0].name, "target.log");
        assert_eq!(result.entries[1].name, "another-target.md");

        let cancelled = AtomicBool::new(true);
        let cancelled_result = search_directory(&root, "target", SortSpec::default(), &cancelled)
            .expect("cancelled search should not fail");
        assert!(cancelled_result.is_none());

        fs::remove_dir_all(root).expect("clean test directory");
    }

    #[test]
    fn skips_generated_directories_when_searching() {
        let root = std::env::temp_dir().join(format!(
            "kite-test-generated-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(root.join("src")).expect("create source folder");
        fs::create_dir_all(root.join("node_modules").join("pkg")).expect("create generated folder");
        fs::create_dir_all(root.join("target").join("debug")).expect("create build folder");
        fs::write(root.join("src").join("needle.rs"), b"code").expect("write source file");
        fs::write(
            root.join("node_modules").join("pkg").join("needle.js"),
            b"dep",
        )
        .expect("write dependency file");
        fs::write(
            root.join("target").join("debug").join("needle.bin"),
            b"build",
        )
        .expect("write build file");
        fs::write(root.join("needle-root.txt"), b"root").expect("write root match");

        let cancel = AtomicBool::new(false);
        let result = search_directory(&root, "needle", SortSpec::default(), &cancel)
            .expect("search directory")
            .expect("non-empty search");
        let names = result
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["needle-root.txt", "needle.rs"]);

        fs::remove_dir_all(root).expect("clean test directory");
    }

    #[test]
    fn detects_generated_parents_below_search_root() {
        let root = Path::new("workspace");
        assert!(has_generated_parent(
            &root.join("node_modules").join("crate").join("index.js"),
            root
        ));
        assert!(!has_generated_parent(
            &root.join("node_modules").join("crate").join("index.js"),
            &root.join("node_modules")
        ));
        assert!(!has_generated_parent(&root.join("target.txt"), root));
    }

    #[test]
    fn global_name_search_prefers_development_trees_and_skips_generated_directories() {
        let root = std::env::temp_dir().join(format!(
            "kite-global-name-rank-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(root.join("publish_s2").join("PocoCheck")).expect("create publish tree");
        fs::create_dir_all(root.join("trunk").join("PocoCheck")).expect("create trunk tree");
        fs::create_dir_all(root.join("node_modules").join("PocoCheck"))
            .expect("create generated tree");

        let cancel = AtomicBool::new(false);
        let snapshot = search_global_names(std::slice::from_ref(&root), "PocoCheck", &cancel)
            .expect("global name search")
            .expect("non-empty search");

        assert_eq!(snapshot.entries.len(), 2);
        assert!(
            snapshot.entries[0]
                .path
                .ends_with(Path::new("trunk").join("PocoCheck"))
        );
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| !entry.path.to_string_lossy().contains("node_modules"))
        );

        fs::remove_dir_all(root).expect("clean test directory");
    }

    #[test]
    fn global_name_search_checks_every_root_before_marking_results_incomplete() {
        let base = std::env::temp_dir().join(format!(
            "kite-global-name-roots-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        let first = base.join("first");
        let second = base.join("second");
        fs::create_dir_all(&first).expect("create first root fixture");
        fs::create_dir_all(&second).expect("create second root fixture");
        for index in 0..6 {
            fs::write(first.join(format!("other-{index}.txt")), b"fixture")
                .expect("write first root fixture");
        }
        fs::write(second.join("needle.txt"), b"fixture").expect("write second root fixture");

        let cancel = AtomicBool::new(false);
        let snapshot = search_global_names(&[first, second], "needle", &cancel)
            .expect("global name search")
            .expect("non-empty search");

        assert!(
            snapshot
                .entries
                .iter()
                .any(|entry| entry.name == "needle.txt"),
            "the later root must be searched"
        );
        assert!(
            !snapshot.truncated,
            "a complete search must not be truncated"
        );

        fs::remove_dir_all(base).expect("clean test directory");
    }

    #[test]
    fn global_name_search_marks_truncation_only_after_the_limit_is_exceeded() {
        let root = std::env::temp_dir().join(format!(
            "kite-global-name-limit-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create limit fixture");
        for index in 0..SEARCH_RESULT_LIMIT {
            fs::write(root.join(format!("match-{index:04}.txt")), b"fixture")
                .expect("write limit fixture");
        }

        let cancel = AtomicBool::new(false);
        let exact = search_global_names(std::slice::from_ref(&root), "match", &cancel)
            .expect("global name search")
            .expect("non-empty search");
        assert_eq!(exact.entries.len(), SEARCH_RESULT_LIMIT);
        assert!(!exact.truncated);

        fs::write(root.join("match-over-limit.txt"), b"fixture").expect("write over-limit fixture");
        let over = search_global_names(std::slice::from_ref(&root), "match", &cancel)
            .expect("global name search")
            .expect("non-empty search");
        assert_eq!(over.entries.len(), SEARCH_RESULT_LIMIT);
        assert!(over.truncated);

        fs::remove_dir_all(root).expect("clean test directory");
    }

    #[test]
    fn global_name_root_normalization_preserves_distinct_nested_roots() {
        let root = PathBuf::from("fixture-root");
        let nested = root.join("nested");
        let roots = normalize_search_roots(&[root.clone(), nested.clone(), root.clone()]);

        assert_eq!(roots, vec![root, nested]);
    }
}
pub fn transfer_entry(
    source: &Path,
    destination_dir: &Path,
    move_source: bool,
) -> Result<PathBuf, String> {
    let sources = [source.to_path_buf()];
    let outcome = if move_source {
        crate::file_operation::move_entries_with_progress(
            &sources,
            destination_dir,
            crate::file_operation::FileOperationCancellation::default(),
            |_| {},
        )
    } else {
        crate::file_operation::copy_entries_with_progress(
            &sources,
            destination_dir,
            crate::file_operation::FileOperationCancellation::default(),
            |_| {},
        )
    };
    let Some(item) = outcome.items.into_iter().next() else {
        return Err("操作未产生结果".to_string());
    };
    match item.status {
        crate::file_operation::FileOperationItemStatus::Completed => item
            .destination
            .ok_or_else(|| "操作完成但缺少目标路径".to_string()),
        crate::file_operation::FileOperationItemStatus::Failed => {
            Err(item.error.unwrap_or_else(|| "文件操作失败".to_string()))
        }
        crate::file_operation::FileOperationItemStatus::Cancelled => Err("操作已取消".to_string()),
    }
}
pub fn unique_destination(directory: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let original = directory.join(name);
    if !original.exists() {
        return original;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "项目".to_string());
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().into_owned());
    for index in 1..10_000 {
        let suffix = if index == 1 {
            " - 副本".to_string()
        } else {
            format!(" - 副本 ({index})")
        };
        let filename = match &extension {
            Some(extension) => format!("{stem}{suffix}.{extension}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = directory.join(filename);
        if !candidate.exists() {
            return candidate;
        }
    }
    directory.join(format!("{stem} - 副本"))
}

#[cfg(test)]
mod transfer_tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "kite-transfer-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    #[test]
    fn copies_file_without_removing_source() {
        let root = test_root("copy");
        let destination = root.join("destination");
        fs::create_dir_all(&destination).expect("create destination");
        let source = root.join("note.txt");
        fs::write(&source, b"copy me").expect("write source");

        let copied = transfer_entry(&source, &destination, false).expect("copy file");
        assert_eq!(fs::read(&copied).expect("read copy"), b"copy me");
        assert!(source.exists());
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn moves_file_without_losing_contents() {
        let root = test_root("move");
        let destination = root.join("destination");
        fs::create_dir_all(&destination).expect("create destination");
        let source = root.join("note.txt");
        fs::write(&source, b"move me").expect("write source");

        let moved = transfer_entry(&source, &destination, true).expect("move file");

        assert!(!source.exists());
        assert_eq!(fs::read(&moved).expect("read moved file"), b"move me");
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn copies_directory_recursively() {
        let root = test_root("copy-directory");
        let source = root.join("source");
        let nested = source.join("nested");
        let destination = root.join("destination");
        fs::create_dir_all(&nested).expect("create source directory");
        fs::create_dir_all(&destination).expect("create destination");
        fs::write(nested.join("note.txt"), b"nested copy").expect("write source file");

        let copied = transfer_entry(&source, &destination, false).expect("copy directory");
        assert_eq!(
            fs::read(copied.join("nested").join("note.txt")).expect("read copied file"),
            b"nested copy"
        );
        assert!(source.exists());
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn renames_conflicting_copy_without_overwrite() {
        let root = test_root("conflict");
        let destination = root.join("destination");
        fs::create_dir_all(&destination).expect("create destination");
        let source = root.join("report.txt");
        fs::write(&source, b"source").expect("write source");
        fs::write(destination.join("report.txt"), b"existing").expect("write existing");

        let copied = transfer_entry(&source, &destination, false).expect("copy file");
        assert_eq!(copied.file_name().unwrap(), "report - 副本.txt");
        assert_eq!(
            fs::read(destination.join("report.txt")).expect("read existing"),
            b"existing"
        );
        assert_eq!(fs::read(copied).expect("read copy"), b"source");
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn rejects_copying_directory_into_itself() {
        let root = test_root("self");
        let source = root.join("folder");
        let destination = source.join("inside");
        fs::create_dir_all(&source).expect("create source");

        let result = transfer_entry(&source, &destination, false);
        assert!(result.is_err());
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn explains_permission_denied_without_raw_windows_error() {
        let error = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let message = super::folder_error("打开", &error);

        assert!(message.contains("拒绝访问"));
        assert!(message.contains("系统保护"));
        assert!(!message.contains("os error 5"));
    }
}
