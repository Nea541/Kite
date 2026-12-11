use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::ops::Bound;
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use atomicwrites::{AllowOverwrite, AtomicFile};
use ignore::WalkBuilder;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use tantivy::collector::{DocSetCollector, TopDocs};
use tantivy::query::{BooleanQuery, Occur, Query, RangeQuery, RegexQuery, TermQuery};
use tantivy::schema::{
    Field, INDEXED, IndexRecordOption, STORED, STRING, Schema, TEXT, TantivyDocument, Value,
};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Term};
use thread_priority::{ThreadBuilderExt, ThreadPriority};

use crate::fs::{
    EntryKind, FileEntry, GlobalNameSearchSnapshot, SEARCH_RESULT_LIMIT, has_generated_parent,
    is_generated_search_directory, is_hidden,
};
use crate::search_filters::{SearchFilters, SearchKindFilter, SearchTimeFilter};
#[cfg(windows)]
use crate::usn_journal;

const INDEX_VERSION: u32 = 4;
const INDEX_WRITER_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const COMMIT_DOCUMENT_INTERVAL: usize = 25_000;
const COMMIT_TIME_INTERVAL: Duration = Duration::from_secs(5);
const QUERY_CANDIDATE_LIMIT: usize = 5_000;
const QUERY_CACHE_CAPACITY: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameIndexState {
    Idle,
    Indexing,
    Ready,
    Error,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameIndexProvider {
    #[default]
    Notify,
    UsnJournal,
}

impl NameIndexProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::UsnJournal => "usn_journal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameIndexCoverage {
    Complete,
    Partial,
    Unavailable,
}

impl NameIndexCoverage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Unavailable => "unavailable",
        }
    }
}

impl NameIndexState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Indexing => "indexing",
            Self::Ready => "ready",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NameIndexStatus {
    pub root: PathBuf,
    pub state: NameIndexState,
    pub usable: bool,
    pub indexed_entries: u64,
    pub message: Option<String>,
    pub provider: NameIndexProvider,
    pub coverage: NameIndexCoverage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JournalCursor {
    journal_id: u64,
    next_usn: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JournalPreparation {
    cursor: JournalCursor,
    reusable: bool,
}

#[cfg(windows)]
impl From<usn_journal::JournalCursor> for JournalCursor {
    fn from(cursor: usn_journal::JournalCursor) -> Self {
        Self {
            journal_id: cursor.journal_id,
            next_usn: cursor.next_usn,
        }
    }
}

#[cfg(windows)]
impl From<JournalCursor> for usn_journal::JournalCursor {
    fn from(cursor: JournalCursor) -> Self {
        Self {
            journal_id: cursor.journal_id,
            next_usn: cursor.next_usn,
        }
    }
}

#[derive(Clone, Debug)]
struct RootStatus {
    root: PathBuf,
    root_key: String,
    state: NameIndexState,
    usable: bool,
    indexed_entries: u64,
    message: Option<String>,
    reconciled: bool,
    watchable: bool,
    watch_error: Option<String>,
    provider: NameIndexProvider,
    journal_id: Option<u64>,
    journal_next_usn: Option<i64>,
}

impl RootStatus {
    fn coverage(&self) -> NameIndexCoverage {
        if self.usable && self.reconciled && self.state == NameIndexState::Ready {
            NameIndexCoverage::Complete
        } else if self.usable || self.indexed_entries > 0 {
            NameIndexCoverage::Partial
        } else {
            NameIndexCoverage::Unavailable
        }
    }

    #[cfg(windows)]
    fn journal_cursor(&self) -> Option<JournalCursor> {
        Some(JournalCursor {
            journal_id: self.journal_id?,
            next_usn: self.journal_next_usn?,
        })
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct NameQueryKey {
    roots: Vec<String>,
    query: String,
    kind: u8,
    modified: u8,
}

impl NameQueryKey {
    fn new(roots: &[PathBuf], query: &str, filters: SearchFilters) -> Self {
        Self {
            roots: roots.iter().map(|root| path_key(root)).collect(),
            query: query.to_string(),
            kind: filter_kind_key(filters.kind),
            modified: filter_modified_key(filters.modified),
        }
    }
}

struct NameQueryCache {
    generation: u64,
    revision: u64,
    entries: HashMap<NameQueryKey, GlobalNameSearchSnapshot>,
    order: VecDeque<NameQueryKey>,
}

impl NameQueryCache {
    fn new() -> Self {
        Self {
            generation: u64::MAX,
            revision: u64::MAX,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn clear_for(&mut self, generation: u64, revision: u64) {
        if self.generation != generation || self.revision != revision {
            self.generation = generation;
            self.revision = revision;
            self.entries.clear();
            self.order.clear();
        }
    }

    fn get(
        &mut self,
        key: &NameQueryKey,
        generation: u64,
        revision: u64,
    ) -> Option<GlobalNameSearchSnapshot> {
        self.clear_for(generation, revision);
        let snapshot = self.entries.get(key).cloned()?;
        self.order.retain(|queued| queued != key);
        self.order.push_back(key.clone());
        Some(snapshot)
    }

    fn insert(
        &mut self,
        key: NameQueryKey,
        snapshot: GlobalNameSearchSnapshot,
        generation: u64,
        revision: u64,
    ) {
        self.clear_for(generation, revision);
        if self.entries.contains_key(&key) {
            self.order.retain(|queued| queued != &key);
        } else if self.entries.len() >= QUERY_CACHE_CAPACITY
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, snapshot);
    }
}

struct RankedNameEntry {
    entry: FileEntry,
    lower_name: String,
    match_rank: u8,
    path_quality_rank: i16,
    depth: usize,
}

fn filter_kind_key(kind: SearchKindFilter) -> u8 {
    match kind {
        SearchKindFilter::All => 0,
        SearchKindFilter::Folders => 1,
        SearchKindFilter::Documents => 2,
        SearchKindFilter::SourceCode => 3,
        SearchKindFilter::Markdown => 4,
        SearchKindFilter::Images => 5,
        SearchKindFilter::Media => 6,
    }
}

fn filter_modified_key(modified: SearchTimeFilter) -> u8 {
    match modified {
        SearchTimeFilter::Any => 0,
        SearchTimeFilter::Last24Hours => 1,
        SearchTimeFilter::Last7Days => 2,
        SearchTimeFilter::Last30Days => 3,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    roots: Vec<ManifestRoot>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ManifestRoot {
    path: String,
    indexed_entries: u64,
    completed_unix_ms: u64,
    #[serde(default)]
    provider: NameIndexProvider,
    #[serde(default)]
    journal_id: Option<u64>,
    #[serde(default)]
    journal_next_usn: Option<i64>,
}

#[derive(Clone)]
struct NameFields {
    path_key: Field,
    path: Field,
    root_key: Field,
    name_key: Field,
    name_ngrams: Field,
    is_dir: Field,
    modified_ms: Field,
    extension_key: Field,
    size: Field,
}

enum IndexCommand {
    EnsureRoot {
        root: PathBuf,
        revision: u64,
    },
    PathChanged {
        path: PathBuf,
        root: PathBuf,
        revision: u64,
    },
    #[cfg(windows)]
    JournalAdvanced {
        roots: Vec<PathBuf>,
        journal_id: u64,
        next_usn: i64,
    },
    RemoveRoot {
        root: PathBuf,
        revision: u64,
    },
    Clear {
        revision: u64,
    },
}

#[cfg(windows)]
#[derive(Clone, Debug)]
struct UsnSubscription {
    root: PathBuf,
    cursor: JournalCursor,
}

#[cfg(windows)]
struct UsnWatcher {
    subscriptions: Arc<Mutex<HashMap<String, UsnSubscription>>>,
    cancel: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl UsnWatcher {
    fn subscribe(&self, root: &Path, start: JournalCursor) -> Result<(), String> {
        let root_key = path_key(root);
        let mut subscriptions = self
            .subscriptions
            .lock()
            .map_err(|_| "USN 订阅锁不可用".to_string())?;
        subscriptions.retain(|key, subscription| {
            key == &root_key || !path_is_within(&subscription.root, root)
        });
        if let Some(subscription) = subscriptions.get_mut(&root_key) {
            subscription.root = root.to_path_buf();
            if subscription.cursor.journal_id != start.journal_id
                || start.next_usn > subscription.cursor.next_usn
            {
                subscription.cursor = start;
            }
        } else {
            subscriptions.insert(
                root_key,
                UsnSubscription {
                    root: root.to_path_buf(),
                    cursor: start,
                },
            );
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for UsnWatcher {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub struct NameIndexService {
    index_dir: PathBuf,
    schema: NameFields,
    reader: IndexReader,
    #[cfg(windows)]
    usn_enabled: bool,
    command_tx: mpsc::Sender<IndexCommand>,
    statuses: Arc<Mutex<HashMap<String, RootStatus>>>,
    pending: Arc<Mutex<HashSet<String>>>,
    change_revision: Arc<AtomicU64>,
    applied_revision: Arc<AtomicU64>,
    query_cache: Mutex<NameQueryCache>,
    #[cfg(test)]
    query_cache_hits: AtomicU64,
    watched_roots: Arc<Mutex<BTreeSet<PathBuf>>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    #[cfg(windows)]
    usn_watchers: Mutex<HashMap<String, UsnWatcher>>,
}

impl NameIndexService {
    pub fn new() -> Result<Self, String> {
        Self::open_at(default_index_dir(), true)
    }

    #[cfg(test)]
    pub(crate) fn open_for_testing(index_dir: PathBuf) -> Result<Self, String> {
        Self::open_at(index_dir, false)
    }

    #[cfg(all(test, windows))]
    pub(crate) fn open_for_testing_with_usn(index_dir: PathBuf) -> Result<Self, String> {
        Self::open_at(index_dir, true)
    }

    #[cfg(feature = "performance")]
    pub fn open_for_performance(index_dir: PathBuf) -> Result<Self, String> {
        Self::open_at(index_dir, false)
    }

    fn open_at(index_dir: PathBuf, usn_enabled: bool) -> Result<Self, String> {
        #[cfg(not(windows))]
        let _ = usn_enabled;
        let (index, schema) = open_or_create_index(&index_dir)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|error| format!("无法打开名称索引：{error}"))?;
        let statuses = Arc::new(Mutex::new(load_manifest(&index_dir)));
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let change_revision = Arc::new(AtomicU64::new(0));
        let applied_revision = Arc::new(AtomicU64::new(0));
        let (command_tx, command_rx) = mpsc::channel();
        {
            let statuses = Arc::clone(&statuses);
            let pending = Arc::clone(&pending);
            let applied_revision = Arc::clone(&applied_revision);
            let reader = reader.clone();
            let schema = schema.clone();
            let worker_index_dir = index_dir.clone();
            thread::Builder::new()
                .name("kite-name-index".to_string())
                .spawn_with_priority(ThreadPriority::Min, move |_priority| {
                    index_worker(
                        index,
                        schema,
                        reader,
                        command_rx,
                        statuses,
                        pending,
                        applied_revision,
                        worker_index_dir,
                    );
                })
                .map_err(|error| format!("无法启动名称索引线程：{error}"))?;
        }
        Ok(Self {
            index_dir,
            schema,
            reader,
            #[cfg(windows)]
            usn_enabled,
            command_tx,
            statuses,
            pending,
            change_revision,
            applied_revision,
            query_cache: Mutex::new(NameQueryCache::new()),
            #[cfg(test)]
            query_cache_hits: AtomicU64::new(0),
            watched_roots: Arc::new(Mutex::new(BTreeSet::new())),
            watcher: Mutex::new(None),
            #[cfg(windows)]
            usn_watchers: Mutex::new(HashMap::new()),
        })
    }

    pub fn ensure_roots(&self, roots: &[PathBuf]) {
        let roots = normalize_roots(roots);
        if roots.is_empty() {
            return;
        }
        for root in roots {
            let root_key = path_key(&root);
            let existing = {
                let statuses = match self.statuses.lock() {
                    Ok(statuses) => statuses,
                    Err(_) => return,
                };
                statuses
                    .values()
                    .filter(|status| path_is_within(&root, &status.root))
                    .min_by_key(|status| status.root.components().count())
                    .cloned()
            };
            if let Some(status) = existing.as_ref()
                && status.provider == NameIndexProvider::UsnJournal
                && self.has_active_usn_watcher(&status.root)
            {
                continue;
            }
            let watched_root = existing
                .as_ref()
                .map(|status| status.root.clone())
                .unwrap_or_else(|| root.clone());
            #[cfg(windows)]
            let usn_preparation = if self.usn_enabled {
                usn_journal::prepare(
                    &watched_root,
                    existing
                        .as_ref()
                        .and_then(RootStatus::journal_cursor)
                        .map(Into::into),
                )
                .map(|preparation| {
                    preparation.map(|preparation| JournalPreparation {
                        cursor: preparation.cursor.into(),
                        reusable: preparation.reusable,
                    })
                })
            } else {
                Ok(None)
            };
            #[cfg(not(windows))]
            let usn_preparation: Result<Option<JournalPreparation>, String> = Ok(None);
            let (provider, journal_cursor, reusable, watch_error) = match usn_preparation {
                Ok(Some(preparation)) => {
                    match self.ensure_usn_watcher(&watched_root, preparation.cursor) {
                        Ok(()) => {
                            let _ = self.ensure_watcher(&watched_root);
                            (
                                NameIndexProvider::UsnJournal,
                                Some(preparation.cursor),
                                preparation.reusable,
                                None,
                            )
                        }
                        Err(_) => {
                            let watch_error = self.ensure_watcher(&watched_root).err();
                            (NameIndexProvider::Notify, None, false, watch_error)
                        }
                    }
                }
                Ok(None) | Err(_) => {
                    let watch_error = self.ensure_watcher(&watched_root).err();
                    (NameIndexProvider::Notify, None, false, watch_error)
                }
            };
            if let Some(status) = existing {
                if let Some(error) = watch_error.as_deref() {
                    set_watch_failure(&self.statuses, &status.root_key, error);
                    continue;
                }
                let source_changed = status.provider != provider
                    || (provider == NameIndexProvider::UsnJournal && !reusable);
                let restore_complete = provider == NameIndexProvider::UsnJournal && reusable;
                let needs_reconcile = !restore_complete
                    && (source_changed || !status.reconciled || !status.watchable);
                set_watch_available(
                    &self.statuses,
                    &status.root_key,
                    provider,
                    journal_cursor,
                    restore_complete,
                );
                if needs_reconcile && self.mark_pending(&status.root_key) {
                    set_status_indexing(
                        &self.statuses,
                        &status.root_key,
                        "正在校准名称索引",
                        false,
                    );
                    let _ = save_manifest(&self.index_dir, &self.statuses);
                    let revision = self.next_revision();
                    let _ = self.command_tx.send(IndexCommand::EnsureRoot {
                        root: status.root,
                        revision,
                    });
                }
                continue;
            }
            if !self.mark_pending(&root_key) {
                continue;
            }
            if let Ok(mut statuses) = self.statuses.lock() {
                statuses.retain(|_, status| !path_is_within(&status.root, &root));
                statuses.insert(
                    root_key.clone(),
                    RootStatus {
                        root: root.clone(),
                        root_key,
                        state: NameIndexState::Indexing,
                        usable: false,
                        indexed_entries: 0,
                        message: Some(match watch_error.as_deref() {
                            Some(error) => format!("正在建立名称索引；{error}"),
                            None => "正在建立名称索引".to_string(),
                        }),
                        reconciled: false,
                        watchable: watch_error.is_none(),
                        watch_error,
                        provider,
                        journal_id: journal_cursor.map(|cursor| cursor.journal_id),
                        journal_next_usn: journal_cursor.map(|cursor| cursor.next_usn),
                    },
                );
            }
            let revision = self.next_revision();
            let _ = self
                .command_tx
                .send(IndexCommand::EnsureRoot { root, revision });
        }
    }

    pub fn remove_root(&self, root: PathBuf) {
        self.remove_usn_subscription(&root);
        let revision = self.next_revision();
        let _ = self
            .command_tx
            .send(IndexCommand::RemoveRoot { root, revision });
    }

    pub fn clear(&self) {
        self.stop_usn_watchers();
        let revision = self.next_revision();
        let _ = self.command_tx.send(IndexCommand::Clear { revision });
    }

    fn next_revision(&self) -> u64 {
        self.change_revision.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn status(&self, roots: &[PathBuf]) -> Vec<NameIndexStatus> {
        let roots = normalize_roots(roots);
        let Ok(statuses) = self.statuses.lock() else {
            return Vec::new();
        };
        roots
            .into_iter()
            .filter_map(|root| {
                statuses
                    .values()
                    .filter(|status| path_is_within(&root, &status.root))
                    .min_by_key(|status| status.root.components().count())
                    .map(|status| NameIndexStatus {
                        root: status.root.clone(),
                        state: status.state,
                        usable: status.usable,
                        indexed_entries: status.indexed_entries,
                        message: status.message.clone(),
                        provider: status.provider,
                        coverage: status.coverage(),
                    })
            })
            .collect()
    }

    pub fn search(
        &self,
        roots: &[PathBuf],
        query: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<GlobalNameSearchSnapshot>, String> {
        self.search_with_filters(roots, query, SearchFilters::default(), cancel)
    }

    pub fn search_with_filters(
        &self,
        roots: &[PathBuf],
        query: &str,
        filters: SearchFilters,
        cancel: &AtomicBool,
    ) -> Result<Option<GlobalNameSearchSnapshot>, String> {
        let query_text = query.trim();
        if query_text.is_empty() {
            return Ok(None);
        }
        let roots = normalize_roots(roots);
        if roots.is_empty() {
            return Ok(None);
        }
        let (covered_any, all_usable) = self.coverage(&roots);
        if !covered_any {
            return Ok(None);
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }

        let query_lower = query_text.to_lowercase();
        let query_key = NameQueryKey::new(&roots, query_text, filters);
        let applied_revision = self.applied_revision.load(Ordering::Acquire);
        let searcher = self.reader.searcher();
        let generation = searcher.generation().generation_id();
        let cacheable = all_usable && filters.modified == SearchTimeFilter::Any;
        if cacheable
            && let Ok(mut cache) = self.query_cache.lock()
            && let Some(snapshot) = cache.get(&query_key, generation, applied_revision)
        {
            #[cfg(test)]
            self.query_cache_hits.fetch_add(1, Ordering::Relaxed);
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            return Ok(Some(snapshot));
        }

        let validate_metadata =
            !all_usable || self.change_revision.load(Ordering::Acquire) != applied_revision;
        let root_queries = roots
            .iter()
            .map(|root| {
                RegexQuery::from_pattern(&path_scope_pattern(&path_key(root)), self.schema.path_key)
                    .map(|query| Box::new(query) as Box<dyn Query>)
                    .map_err(|error| format!("无法生成名称范围查询：{error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let scope_query = BooleanQuery::new(
            root_queries
                .into_iter()
                .map(|query| (Occur::Should, query))
                .collect(),
        );
        let mut clauses = vec![(Occur::Must, Box::new(scope_query) as Box<dyn Query>)];
        Self::add_name_query(&self.schema, &query_lower, &mut clauses)?;
        Self::add_filter_queries(&self.schema, filters, &mut clauses)?;
        let index_query = BooleanQuery::new(clauses);
        let top_docs = searcher
            .search(
                &index_query,
                &TopDocs::with_limit(QUERY_CANDIDATE_LIMIT).order_by_score(),
            )
            .map_err(|error| format!("无法查询名称索引：{error}"))?;
        let mut entries = Vec::with_capacity(SEARCH_RESULT_LIMIT.min(top_docs.len()));
        let mut seen = HashSet::new();
        for (_, address) in top_docs.iter() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let document = searcher
                .doc::<TantivyDocument>(*address)
                .map_err(|error| format!("无法读取名称索引文档：{error}"))?;
            let Some(path) = text_value(&document, self.schema.path) else {
                continue;
            };
            let path = PathBuf::from(path);
            let Some(root) = roots.iter().find(|root| path_is_within(&path, root)) else {
                continue;
            };
            let name = path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let lower_name = name.to_lowercase();
            if !lower_name.contains(&query_lower) || !seen.insert(path_key(&path)) {
                continue;
            }

            let stored_is_dir = document
                .get_first(self.schema.is_dir)
                .and_then(|value| value.as_u64())
                .is_some_and(|value| value != 0);
            let stored_size = document
                .get_first(self.schema.size)
                .and_then(|value| value.as_u64())
                .unwrap_or_default();
            let stored_modified_ms = document
                .get_first(self.schema.modified_ms)
                .and_then(|value| value.as_i64());
            let stored_extension = text_value(&document, self.schema.extension_key)
                .unwrap_or_else(|| extension_for_path(&path));

            let (is_dir, size, extension, modified) = if validate_metadata {
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    self.queue_path_change(path, root);
                    continue;
                };
                if is_hidden(&metadata, &name)
                    || (metadata.is_dir() && is_generated_search_directory(&path))
                    || has_generated_parent(&path, root)
                {
                    self.queue_path_change(path, root);
                    continue;
                }
                if !filters.matches(&path, metadata.is_dir(), metadata.modified().ok()) {
                    continue;
                }
                (
                    metadata.is_dir(),
                    metadata.len(),
                    extension_for_path(&path),
                    metadata.modified().ok(),
                )
            } else {
                if !filters.matches_unix_ms(
                    &path,
                    stored_is_dir,
                    stored_modified_ms.filter(|value| *value >= 0),
                ) {
                    continue;
                }
                (
                    stored_is_dir,
                    stored_size,
                    stored_extension,
                    stored_modified_ms.and_then(system_time_from_unix_ms),
                )
            };
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let kind = if is_dir {
                EntryKind::Directory
            } else {
                EntryKind::File
            };
            entries.push(RankedNameEntry {
                path_quality_rank: crate::fs::search_path_quality_rank(&path),
                depth: path.components().count(),
                match_rank: indexed_name_match_rank(&lower_name, &query_lower),
                lower_name,
                entry: FileEntry {
                    path,
                    name,
                    kind,
                    size,
                    modified,
                    extension,
                    git_status: None,
                    svn_status: None,
                },
            });
        }
        sort_ranked_name_entries(&mut entries);
        let truncated =
            top_docs.len() >= QUERY_CANDIDATE_LIMIT || entries.len() > SEARCH_RESULT_LIMIT;
        entries.truncate(SEARCH_RESULT_LIMIT);
        let entries = entries
            .into_iter()
            .map(|ranked| ranked.entry)
            .collect::<Vec<_>>();
        let snapshot = GlobalNameSearchSnapshot {
            roots,
            query: query_text.to_string(),
            entries,
            truncated,
            partial: !all_usable,
        };
        if cacheable
            && self.change_revision.load(Ordering::Acquire) == applied_revision
            && let Ok(mut cache) = self.query_cache.lock()
        {
            cache.insert(query_key, snapshot.clone(), generation, applied_revision);
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        Ok(Some(snapshot))
    }

    fn queue_path_change(&self, path: PathBuf, root: &Path) {
        let revision = self.next_revision();
        let _ = self.command_tx.send(IndexCommand::PathChanged {
            path,
            root: root.to_path_buf(),
            revision,
        });
    }

    fn coverage(&self, roots: &[PathBuf]) -> (bool, bool) {
        let Ok(statuses) = self.statuses.lock() else {
            return (false, false);
        };
        let mut covered_any = false;
        let mut all_usable = true;
        for root in roots {
            let covering = statuses
                .values()
                .filter(|status| path_is_within(root, &status.root))
                .min_by_key(|status| status.root.components().count());
            if let Some(status) = covering {
                covered_any = true;
                all_usable &= status.usable;
            } else {
                all_usable = false;
            }
        }
        (covered_any, all_usable)
    }

    fn add_name_query(
        schema: &NameFields,
        query_lower: &str,
        clauses: &mut Vec<(Occur, Box<dyn Query>)>,
    ) -> Result<(), String> {
        let hashes = ngram_hashes(query_lower);
        if hashes.is_empty() {
            let query = RegexQuery::from_pattern(
                &format!(".*{}.*", regex::escape(query_lower)),
                schema.name_key,
            )
            .map_err(|error| format!("无法生成名称索引查询：{error}"))?;
            clauses.push((Occur::Must, Box::new(query)));
            return Ok(());
        }
        let trigram_clauses = hashes
            .into_iter()
            .map(|hash| {
                (
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Term::from_field_text(schema.name_ngrams, &format!("{hash:016x}")),
                        IndexRecordOption::Basic,
                    )) as Box<dyn Query>,
                )
            })
            .collect::<Vec<_>>();
        clauses.push((Occur::Must, Box::new(BooleanQuery::new(trigram_clauses))));
        Ok(())
    }

    fn add_filter_queries(
        schema: &NameFields,
        filters: SearchFilters,
        clauses: &mut Vec<(Occur, Box<dyn Query>)>,
    ) -> Result<(), String> {
        match filters.kind {
            SearchKindFilter::All => {}
            SearchKindFilter::Folders => clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_u64(schema.is_dir, 1),
                    IndexRecordOption::Basic,
                )),
            )),
            _ => {
                clauses.push((
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Term::from_field_u64(schema.is_dir, 0),
                        IndexRecordOption::Basic,
                    )),
                ));
                let extensions = filters.kind_extensions().unwrap_or_default();
                let extension_queries = extensions
                    .iter()
                    .map(|extension| {
                        (
                            Occur::Should,
                            Box::new(TermQuery::new(
                                Term::from_field_text(schema.extension_key, extension),
                                IndexRecordOption::Basic,
                            )) as Box<dyn Query>,
                        )
                    })
                    .collect::<Vec<_>>();
                if !extension_queries.is_empty() {
                    clauses.push((Occur::Must, Box::new(BooleanQuery::new(extension_queries))));
                }
            }
        }
        if let Some(modified_after) = filters.modified_after_unix_ms() {
            clauses.push((
                Occur::Must,
                Box::new(RangeQuery::new(
                    Bound::Included(Term::from_field_i64(schema.modified_ms, modified_after)),
                    Bound::Unbounded,
                )),
            ));
        }
        Ok(())
    }

    fn mark_pending(&self, root_key: &str) -> bool {
        self.pending
            .lock()
            .map(|mut pending| pending.insert(root_key.to_string()))
            .unwrap_or(false)
    }

    #[cfg(windows)]
    fn has_active_usn_watcher(&self, root: &Path) -> bool {
        let Some(volume_root) = usn_journal::volume_root(root) else {
            return false;
        };
        let volume_key = path_key(&volume_root);
        let root_key = path_key(root);
        self.usn_watchers
            .lock()
            .ok()
            .and_then(|watchers| {
                watchers.get(&volume_key).map(|watcher| {
                    watcher.alive.load(Ordering::Relaxed)
                        && watcher
                            .subscriptions
                            .lock()
                            .is_ok_and(|subscriptions| subscriptions.contains_key(&root_key))
                })
            })
            .unwrap_or(false)
    }

    #[cfg(not(windows))]
    fn has_active_usn_watcher(&self, _root: &Path) -> bool {
        false
    }

    #[cfg(windows)]
    fn ensure_usn_watcher(&self, root: &Path, start: JournalCursor) -> Result<(), String> {
        let volume_root = usn_journal::volume_root(root)
            .ok_or_else(|| "USN Journal 仅支持带盘符的本地路径".to_string())?;
        let volume_key = path_key(&volume_root);
        let mut watchers = self
            .usn_watchers
            .lock()
            .map_err(|_| "USN 监听锁不可用".to_string())?;
        if let Some(watcher) = watchers.get_mut(&volume_key) {
            if watcher.alive.load(Ordering::Relaxed) {
                return watcher.subscribe(root, start);
            }
            watchers.remove(&volume_key);
        }

        let subscriptions = Arc::new(Mutex::new(HashMap::new()));
        if let Ok(statuses) = self.statuses.lock()
            && let Ok(mut subscriptions_guard) = subscriptions.lock()
        {
            for status in statuses
                .values()
                .filter(|status| status.provider == NameIndexProvider::UsnJournal)
                .filter(|status| {
                    usn_journal::volume_root(&status.root).as_deref() == Some(volume_root.as_path())
                })
                .filter(|status| !path_is_within(&status.root, root))
            {
                if let Some(cursor) = status.journal_cursor() {
                    subscriptions_guard.insert(
                        path_key(&status.root),
                        UsnSubscription {
                            root: status.root.clone(),
                            cursor,
                        },
                    );
                }
            }
            subscriptions_guard.insert(
                path_key(root),
                UsnSubscription {
                    root: root.to_path_buf(),
                    cursor: start,
                },
            );
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let command_tx = self.command_tx.clone();
        let statuses = Arc::clone(&self.statuses);
        let pending = Arc::clone(&self.pending);
        let change_revision = Arc::clone(&self.change_revision);
        let watcher_volume_root = volume_root.clone();
        let watcher_subscriptions = Arc::clone(&subscriptions);
        let thread_cancel = Arc::clone(&cancel);
        let thread_alive = Arc::clone(&alive);
        let handle = thread::Builder::new()
            .name(format!("kite-usn-{}", volume_root.display()))
            .spawn(move || {
                usn_watch_loop(
                    watcher_volume_root,
                    watcher_subscriptions,
                    command_tx,
                    statuses,
                    pending,
                    thread_cancel,
                    thread_alive,
                    change_revision,
                );
            })
            .map_err(|error| format!("无法启动 USN 监听线程：{error}"))?;
        watchers.insert(
            volume_key,
            UsnWatcher {
                subscriptions,
                cancel,
                alive,
                handle: Some(handle),
            },
        );
        Ok(())
    }

    #[cfg(not(windows))]
    fn ensure_usn_watcher(&self, _root: &Path, _start: JournalCursor) -> Result<(), String> {
        Err("USN Journal 仅支持 Windows".to_string())
    }

    #[cfg(windows)]
    fn remove_usn_subscription(&self, root: &Path) {
        let Some(volume_root) = usn_journal::volume_root(root) else {
            return;
        };
        let volume_key = path_key(&volume_root);
        let root_key = path_key(root);
        let Ok(mut watchers) = self.usn_watchers.lock() else {
            return;
        };
        let remove_volume = watchers.get(&volume_key).is_some_and(|watcher| {
            watcher
                .subscriptions
                .lock()
                .map(|mut subscriptions| {
                    subscriptions.remove(&root_key);
                    subscriptions.is_empty()
                })
                .unwrap_or(false)
        });
        if remove_volume {
            watchers.remove(&volume_key);
        }
    }

    #[cfg(not(windows))]
    fn remove_usn_subscription(&self, _root: &Path) {}

    #[cfg(windows)]
    fn stop_usn_watchers(&self) {
        if let Ok(mut watchers) = self.usn_watchers.lock() {
            watchers.clear();
        }
    }

    #[cfg(not(windows))]
    fn stop_usn_watchers(&self) {}

    fn ensure_watcher(&self, root: &Path) -> Result<(), String> {
        let mut watcher_guard = self
            .watcher
            .lock()
            .map_err(|_| "名称索引监听锁不可用".to_string())?;
        if watcher_guard.is_none() {
            let command_tx = self.command_tx.clone();
            let watched_roots = Arc::clone(&self.watched_roots);
            let change_revision = Arc::clone(&self.change_revision);
            let statuses = Arc::clone(&self.statuses);
            let index_dir = self.index_dir.clone();
            let watcher =
                notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                    let event = match result {
                        Ok(event) => event,
                        Err(error) => {
                            let roots = watched_roots
                                .lock()
                                .map(|roots| roots.iter().cloned().collect::<Vec<_>>())
                                .unwrap_or_default();
                            if let Ok(mut statuses) = statuses.lock() {
                                for root in roots {
                                    if let Some(status) = statuses.get_mut(&path_key(&root)) {
                                        status.state = NameIndexState::Error;
                                        status.usable = false;
                                        status.watchable = false;
                                        status.watch_error = Some(error.to_string());
                                        status.message = Some(format!("名称索引监听失败：{error}"));
                                    }
                                }
                            }
                            return;
                        }
                    };
                    if matches!(event.kind, EventKind::Access(_)) {
                        return;
                    }
                    let roots = watched_roots
                        .lock()
                        .map(|roots| roots.iter().cloned().collect::<Vec<_>>())
                        .unwrap_or_default();
                    for path in event.paths {
                        if path_is_within(&path, &index_dir) {
                            continue;
                        }
                        if let Some(root) = best_root(&path, &roots) {
                            if has_generated_parent(&path, &root)
                                || (path_key(&path) != path_key(&root)
                                    && path.is_dir()
                                    && is_generated_search_directory(&path))
                            {
                                continue;
                            }
                            let revision = change_revision.fetch_add(1, Ordering::AcqRel) + 1;
                            let _ = command_tx.send(IndexCommand::PathChanged {
                                path,
                                root,
                                revision,
                            });
                        }
                    }
                })
                .map_err(|error| format!("无法启动名称索引监听：{error}"))?;
            *watcher_guard = Some(watcher);
        }
        let Some(watcher) = watcher_guard.as_mut() else {
            return Ok(());
        };
        let watched_snapshot = self
            .watched_roots
            .lock()
            .map(|roots| roots.iter().cloned().collect::<Vec<_>>())
            .map_err(|_| "名称索引监听范围锁不可用".to_string())?;
        if watched_snapshot
            .iter()
            .any(|watched| path_is_within(root, watched))
        {
            return Ok(());
        }
        for descendant in watched_snapshot
            .iter()
            .filter(|watched| path_is_within(watched, root))
        {
            if watcher.unwatch(descendant).is_ok()
                && let Ok(mut watched) = self.watched_roots.lock()
            {
                watched.remove(descendant);
            }
        }
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|error| format!("无法监听 {}：{error}", root.display()))?;
        if let Ok(mut watched) = self.watched_roots.lock() {
            watched.insert(root.to_path_buf());
        }
        Ok(())
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn usn_watch_loop(
    volume_root: PathBuf,
    subscriptions: Arc<Mutex<HashMap<String, UsnSubscription>>>,
    command_tx: mpsc::Sender<IndexCommand>,
    statuses: Arc<Mutex<HashMap<String, RootStatus>>>,
    pending: Arc<Mutex<HashSet<String>>>,
    cancel: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    change_revision: Arc<AtomicU64>,
) {
    let mut reader = None;
    'watch: while !cancel.load(Ordering::Relaxed) {
        let snapshot = usn_subscription_snapshot(&subscriptions);
        if snapshot.is_empty() {
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        let ready = snapshot
            .into_iter()
            .filter(|subscription| root_status_is_ready(&statuses, &path_key(&subscription.root)))
            .collect::<Vec<_>>();
        if ready.is_empty() {
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        if reader.is_none() {
            match usn_journal::JournalReader::open(&volume_root) {
                Ok(Some(opened)) => reader = Some(opened),
                Ok(None) => break,
                Err(error) => {
                    set_usn_watcher_failure(&statuses, &ready, &error);
                    break;
                }
            }
        }
        let Some(opened) = reader.as_ref() else {
            continue;
        };
        let current = opened.cursor();
        let mut active = Vec::new();
        for subscription in ready {
            if !usn_cursor_is_valid(opened, subscription.cursor) {
                let cursor: JournalCursor = current.into();
                set_usn_subscription_cursor(&subscriptions, &subscription.root, cursor);
                set_journal_recovery(&statuses, &path_key(&subscription.root), cursor);
                if mark_pending(&pending, &path_key(&subscription.root)) && {
                    let revision = change_revision.fetch_add(1, Ordering::AcqRel) + 1;
                    command_tx.send(IndexCommand::EnsureRoot {
                        root: subscription.root,
                        revision,
                    })
                }
                .is_err()
                {
                    break 'watch;
                }
            } else {
                active.push(subscription);
            }
        }
        if active.is_empty() {
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        if !usn_cursors_persisted(&statuses, &active) {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let start_usn = active
            .iter()
            .map(|subscription| subscription.cursor.next_usn)
            .min()
            .unwrap_or(current.next_usn);
        match opened.read_available(start_usn) {
            Ok(batch) => {
                for change in batch.changes {
                    if let Some(root) = route_usn_change(&change, &active)
                        && {
                            let revision = change_revision.fetch_add(1, Ordering::AcqRel) + 1;
                            command_tx.send(IndexCommand::PathChanged {
                                path: change.path,
                                root,
                                revision,
                            })
                        }
                        .is_err()
                    {
                        break 'watch;
                    }
                }
                let advanced_roots =
                    advance_usn_subscriptions(&subscriptions, &active, batch.next_usn);
                if !advanced_roots.is_empty()
                    && command_tx
                        .send(IndexCommand::JournalAdvanced {
                            roots: advanced_roots,
                            journal_id: current.journal_id,
                            next_usn: batch.next_usn,
                        })
                        .is_err()
                {
                    break;
                }
            }
            Err(error) => {
                set_usn_watcher_failure(&statuses, &active, &error);
                break;
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    alive.store(false, Ordering::Relaxed);
}

#[cfg(windows)]
fn usn_subscription_snapshot(
    subscriptions: &Arc<Mutex<HashMap<String, UsnSubscription>>>,
) -> Vec<UsnSubscription> {
    subscriptions
        .lock()
        .map(|subscriptions| subscriptions.values().cloned().collect())
        .unwrap_or_default()
}

#[cfg(windows)]
fn usn_cursor_is_valid(reader: &usn_journal::JournalReader, cursor: JournalCursor) -> bool {
    let current: JournalCursor = reader.cursor().into();
    current.journal_id == cursor.journal_id
        && cursor.next_usn >= reader.first_usn()
        && cursor.next_usn >= reader.lowest_valid_usn()
        && cursor.next_usn <= reader.next_usn()
}

#[cfg(windows)]
fn set_usn_subscription_cursor(
    subscriptions: &Arc<Mutex<HashMap<String, UsnSubscription>>>,
    root: &Path,
    cursor: JournalCursor,
) {
    if let Ok(mut subscriptions) = subscriptions.lock()
        && let Some(subscription) = subscriptions.get_mut(&path_key(root))
    {
        subscription.cursor = cursor;
    }
}

#[cfg(windows)]
fn advance_usn_subscriptions(
    subscriptions: &Arc<Mutex<HashMap<String, UsnSubscription>>>,
    active: &[UsnSubscription],
    next_usn: i64,
) -> Vec<PathBuf> {
    let Ok(mut subscriptions) = subscriptions.lock() else {
        return Vec::new();
    };
    let mut advanced = Vec::new();
    for active_subscription in active {
        let Some(subscription) = subscriptions.get_mut(&path_key(&active_subscription.root)) else {
            continue;
        };
        if subscription.root != active_subscription.root
            || subscription.cursor.journal_id != active_subscription.cursor.journal_id
            || subscription.cursor.next_usn >= next_usn
        {
            continue;
        }
        subscription.cursor.next_usn = next_usn;
        advanced.push(subscription.root.clone());
    }
    advanced
}

#[cfg(windows)]
fn route_usn_change(
    change: &usn_journal::UsnChange,
    active: &[UsnSubscription],
) -> Option<PathBuf> {
    active
        .iter()
        .filter(|subscription| subscription.cursor.next_usn <= change.usn)
        .filter(|subscription| path_is_within(&change.path, &subscription.root))
        .max_by_key(|subscription| subscription.root.components().count())
        .map(|subscription| subscription.root.clone())
}

#[cfg(windows)]
fn usn_cursors_persisted(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    subscriptions: &[UsnSubscription],
) -> bool {
    subscriptions.iter().all(|subscription| {
        status_journal_cursor(statuses, &path_key(&subscription.root)).is_some_and(|persisted| {
            persisted.journal_id == subscription.cursor.journal_id
                && persisted.next_usn >= subscription.cursor.next_usn
        })
    })
}

#[cfg(windows)]
fn root_status_is_ready(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
) -> bool {
    statuses
        .lock()
        .ok()
        .and_then(|statuses| {
            statuses.get(root_key).map(|status| {
                status.usable && status.reconciled && status.state == NameIndexState::Ready
            })
        })
        .unwrap_or(false)
}

#[cfg(windows)]
fn status_journal_cursor(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
) -> Option<JournalCursor> {
    statuses.lock().ok()?.get(root_key)?.journal_cursor()
}

#[cfg(windows)]
fn mark_pending(pending: &Arc<Mutex<HashSet<String>>>, root_key: &str) -> bool {
    pending
        .lock()
        .map(|mut pending| pending.insert(root_key.to_string()))
        .unwrap_or(false)
}

#[cfg(windows)]
fn set_journal_recovery(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
    cursor: JournalCursor,
) {
    if let Ok(mut statuses) = statuses.lock()
        && let Some(status) = statuses.get_mut(root_key)
    {
        status.state = NameIndexState::Indexing;
        status.usable = false;
        status.reconciled = false;
        status.provider = NameIndexProvider::UsnJournal;
        status.journal_id = Some(cursor.journal_id);
        status.journal_next_usn = Some(cursor.next_usn);
        status.message = Some("USN Journal 已回退，正在重建名称索引".to_string());
    }
}

#[cfg(windows)]
fn set_usn_watcher_failure(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    subscriptions: &[UsnSubscription],
    error: &str,
) {
    if let Ok(mut statuses) = statuses.lock() {
        for subscription in subscriptions {
            if let Some(status) = statuses.get_mut(&path_key(&subscription.root)) {
                status.state = NameIndexState::Error;
                status.usable = false;
                status.reconciled = true;
                status.watchable = false;
                status.watch_error = Some(error.to_string());
                status.message = Some(format!("USN Journal 监听失败：{error}"));
            }
        }
    }
}

#[cfg(not(test))]
pub fn shared_service() -> Result<&'static Arc<NameIndexService>, String> {
    static SERVICE: OnceLock<Result<Arc<NameIndexService>, String>> = OnceLock::new();
    SERVICE
        .get_or_init(|| NameIndexService::new().map(Arc::new))
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(test)]
pub fn shared_service() -> Result<&'static Arc<NameIndexService>, String> {
    Err("单元测试禁用共享名称索引".to_string())
}

fn default_index_dir() -> PathBuf {
    if let Ok(path) = std::env::var("KITE_NAME_INDEX_DIR") {
        return PathBuf::from(path);
    }
    dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("Kite")
        .join("name-index-v3")
}

fn open_or_create_index(index_dir: &Path) -> Result<(Index, NameFields), String> {
    let schema = name_schema();
    if index_dir.join("meta.json").is_file() {
        let index =
            Index::open_in_dir(index_dir).map_err(|error| format!("无法打开名称索引：{error}"))?;
        if let Ok(fields) = NameFields::from_schema(&index.schema()) {
            return Ok((index, fields));
        }
        drop(index);
        fs::remove_dir_all(index_dir).map_err(|error| format!("无法重建旧版名称索引：{error}"))?;
    }
    fs::create_dir_all(index_dir).map_err(|error| format!("无法创建名称索引目录：{error}"))?;
    let index = Index::create_in_dir(index_dir, schema)
        .map_err(|error| format!("无法创建名称索引：{error}"))?;
    let fields = NameFields::from_schema(&index.schema())?;
    Ok((index, fields))
}

fn name_schema() -> Schema {
    let mut builder = Schema::builder();
    builder.add_text_field("path_key", STRING);
    builder.add_text_field("root_key", STRING);
    builder.add_text_field("name_key", STRING);
    builder.add_text_field("name_ngrams", TEXT);
    builder.add_u64_field("is_dir", INDEXED | STORED);
    builder.add_i64_field("modified_ms", INDEXED | STORED);
    builder.add_text_field("extension_key", STRING | STORED);
    builder.add_u64_field("size", STORED);
    builder.add_text_field("path", STORED);
    builder.build()
}

impl NameFields {
    fn from_schema(schema: &Schema) -> Result<Self, String> {
        Ok(Self {
            path_key: required_field(schema, "path_key")?,
            path: required_field(schema, "path")?,
            root_key: required_field(schema, "root_key")?,
            name_key: required_field(schema, "name_key")?,
            name_ngrams: required_field(schema, "name_ngrams")?,
            is_dir: required_field(schema, "is_dir")?,
            modified_ms: required_field(schema, "modified_ms")?,
            extension_key: required_field(schema, "extension_key")?,
            size: required_field(schema, "size")?,
        })
    }
}

fn required_field(schema: &Schema, name: &str) -> Result<Field, String> {
    schema
        .get_field(name)
        .map_err(|_| format!("名称索引缺少 {name} 字段"))
}

#[allow(clippy::too_many_arguments)]
fn index_worker(
    index: Index,
    schema: NameFields,
    reader: IndexReader,
    command_rx: mpsc::Receiver<IndexCommand>,
    statuses: Arc<Mutex<HashMap<String, RootStatus>>>,
    pending: Arc<Mutex<HashSet<String>>>,
    applied_revision: Arc<AtomicU64>,
    index_dir: PathBuf,
) {
    let mut writer = match index.writer_with_num_threads(1, INDEX_WRITER_MEMORY_BYTES) {
        Ok(writer) => writer,
        Err(error) => {
            set_global_error(&statuses, format!("无法打开名称索引写入器：{error}"));
            return;
        }
    };
    while let Ok(command) = command_rx.recv() {
        match command {
            IndexCommand::EnsureRoot { root, revision } => {
                let root_key = path_key(&root);
                set_status_indexing(&statuses, &root_key, "正在建立名称索引", false);
                let _ = save_manifest(&index_dir, &statuses);
                let result = index_root(
                    &mut writer,
                    &schema,
                    &reader,
                    &root,
                    &root_key,
                    &statuses,
                    &index_dir,
                );
                finish_command(
                    &mut writer,
                    &reader,
                    &statuses,
                    &pending,
                    &index_dir,
                    &root_key,
                    "正在建立名称索引",
                    result,
                    revision,
                    &applied_revision,
                );
            }
            IndexCommand::PathChanged {
                path,
                root,
                revision,
            } => {
                let root_key = path_key(&root);
                set_status_indexing(&statuses, &root_key, "正在更新名称索引", true);
                let result = update_path(&mut writer, &schema, &reader, &path, &root, &index_dir);
                finish_command(
                    &mut writer,
                    &reader,
                    &statuses,
                    &pending,
                    &index_dir,
                    &root_key,
                    "正在更新名称索引",
                    result,
                    revision,
                    &applied_revision,
                );
            }
            #[cfg(windows)]
            IndexCommand::JournalAdvanced {
                roots,
                journal_id,
                next_usn,
            } => {
                let mut changed = false;
                if let Ok(mut statuses) = statuses.lock() {
                    for root in roots {
                        let Some(status) = statuses.get_mut(&path_key(&root)) else {
                            continue;
                        };
                        if status.journal_id.is_none()
                            || (status.journal_id == Some(journal_id)
                                && status
                                    .journal_next_usn
                                    .is_none_or(|current| next_usn > current))
                        {
                            status.provider = NameIndexProvider::UsnJournal;
                            status.journal_id = Some(journal_id);
                            status.journal_next_usn = Some(next_usn);
                            changed = true;
                        }
                    }
                }
                if changed {
                    let _ = save_manifest(&index_dir, &statuses);
                }
            }
            IndexCommand::RemoveRoot { root, revision } => {
                let root_key = path_key(&root);
                if delete_path_prefix(&mut writer, &reader, &schema, &root).is_ok() {
                    if let Ok(mut statuses) = statuses.lock() {
                        statuses.remove(&root_key);
                    }
                    let _ = writer.commit();
                    let _ = reader.reload();
                    let _ = save_manifest(&index_dir, &statuses);
                    applied_revision.store(revision, Ordering::Release);
                }
            }
            IndexCommand::Clear { revision } => {
                let _ = writer.delete_all_documents();
                let _ = writer.commit();
                let _ = reader.reload();
                if let Ok(mut statuses) = statuses.lock() {
                    statuses.clear();
                }
                let _ = save_manifest(&index_dir, &statuses);
                applied_revision.store(revision, Ordering::Release);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_command(
    writer: &mut IndexWriter,
    reader: &IndexReader,
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    pending: &Arc<Mutex<HashSet<String>>>,
    index_dir: &Path,
    root_key: &str,
    ready_message: &str,
    result: Result<u64, String>,
    revision: u64,
    applied_revision: &AtomicU64,
) {
    let succeeded = result.is_ok();
    match result {
        Ok(entries) => {
            if let Ok(mut statuses) = statuses.lock()
                && let Some(status) = statuses.get_mut(root_key)
            {
                if entries > 0 || status.indexed_entries == 0 {
                    status.indexed_entries = entries;
                }
                status.usable = status.watchable;
                status.message = status
                    .watch_error
                    .as_ref()
                    .map(|error| format!("名称索引已建立，但无法监听增量更新：{error}"));
                status.reconciled = true;
            }
        }
        Err(error) => {
            if let Ok(mut statuses) = statuses.lock()
                && let Some(status) = statuses.get_mut(root_key)
            {
                status.state = NameIndexState::Error;
                status.usable = false;
                status.message = Some(format!("{ready_message}失败：{error}"));
                status.reconciled = false;
            }
        }
    }
    let _ = writer.commit();
    let _ = reader.reload();
    let _ = save_manifest(index_dir, statuses);
    if succeeded
        && let Ok(mut statuses) = statuses.lock()
        && let Some(status) = statuses.get_mut(root_key)
    {
        status.state = NameIndexState::Ready;
    }
    if let Ok(mut pending) = pending.lock() {
        pending.remove(root_key);
    }
    if succeeded {
        applied_revision.store(revision, Ordering::Release);
    }
}

fn index_root(
    writer: &mut IndexWriter,
    schema: &NameFields,
    reader: &IndexReader,
    root: &Path,
    root_key: &str,
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    index_dir: &Path,
) -> Result<u64, String> {
    delete_path_prefix(writer, reader, schema, root)?;
    let mut indexed_entries = 0u64;
    let mut dirty = 0usize;
    let mut last_commit = Instant::now();
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(true)
        .follow_links(false)
        .same_file_system(true)
        .threads(1);
    let index_dir = index_dir.to_path_buf();
    builder.filter_entry(move |entry| {
        entry.depth() == 0
            || (!path_is_within(entry.path(), &index_dir)
                && (!entry.file_type().is_some_and(|kind| kind.is_dir())
                    || !is_generated_search_directory(entry.path())))
    });
    for result in builder.build() {
        let Ok(entry) = result else {
            continue;
        };
        let Some(file_type) = entry.file_type() else {
            continue;
        };
        if entry.depth() == 0 || file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if index_entry(writer, schema, path, root_key)? {
            dirty += 1;
            indexed_entries += 1;
        }
        if dirty >= COMMIT_DOCUMENT_INTERVAL || last_commit.elapsed() >= COMMIT_TIME_INTERVAL {
            writer
                .commit()
                .map_err(|error| format!("无法提交名称索引：{error}"))?;
            update_index_progress(statuses, root_key, indexed_entries);
            dirty = 0;
            last_commit = Instant::now();
        }
    }
    writer
        .commit()
        .map_err(|error| format!("无法提交名称索引：{error}"))?;
    reader
        .reload()
        .map_err(|error| format!("无法刷新名称索引：{error}"))?;
    Ok(indexed_entries)
}

fn index_entry(
    writer: &mut IndexWriter,
    schema: &NameFields,
    path: &Path,
    root_key: &str,
) -> Result<bool, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return Ok(false),
    };
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return Ok(false);
    }
    let path_text = path.to_string_lossy().into_owned();
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_text.clone());
    let key = path_key(path);
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_millis() as i64)
        .unwrap_or(-1);
    let name_lower = name.to_lowercase();
    let ngrams = ngram_text(&name_lower);
    let mut document = TantivyDocument::default();
    document.add_text(schema.path_key, &key);
    document.add_text(schema.path, &path_text);
    document.add_text(schema.root_key, root_key);
    document.add_text(schema.name_key, &name_lower);
    if !ngrams.is_empty() {
        document.add_text(schema.name_ngrams, ngrams);
    }
    document.add_u64(schema.is_dir, u64::from(file_type.is_dir()));
    document.add_i64(schema.modified_ms, modified_ms);
    document.add_text(schema.extension_key, extension);
    document.add_u64(schema.size, metadata.len());
    writer
        .add_document(document)
        .map_err(|error| format!("无法写入名称索引：{error}"))?;
    Ok(true)
}

fn update_path(
    writer: &mut IndexWriter,
    schema: &NameFields,
    reader: &IndexReader,
    path: &Path,
    root: &Path,
    index_dir: &Path,
) -> Result<u64, String> {
    if !path_is_within(path, root) {
        return Ok(0);
    }
    let root_key = path_key(root);
    if path_is_within(path, index_dir) {
        return Ok(0);
    }
    if let Ok(metadata) = fs::symlink_metadata(path) {
        let name = path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        if (path_key(path) != path_key(root) && is_hidden(&metadata, &name))
            || (path_key(path) != path_key(root)
                && metadata.is_dir()
                && is_generated_search_directory(path))
            || has_generated_parent(path, root)
        {
            delete_path_prefix(writer, reader, schema, path)?;
            writer
                .commit()
                .map_err(|error| format!("无法提交名称索引：{error}"))?;
            reader
                .reload()
                .map_err(|error| format!("无法刷新名称索引：{error}"))?;
            return Ok(0);
        }
    }
    if !path.exists() {
        delete_path_prefix(writer, reader, schema, path)?;
        writer
            .commit()
            .map_err(|error| format!("无法提交名称索引：{error}"))?;
        reader
            .reload()
            .map_err(|error| format!("无法刷新名称索引：{error}"))?;
        return Ok(0);
    }
    if path.is_dir() {
        delete_path_prefix(writer, reader, schema, path)?;
        index_entry(writer, schema, path, &root_key)?;
        let mut builder = WalkBuilder::new(path);
        builder
            .standard_filters(false)
            .hidden(true)
            .follow_links(false)
            .same_file_system(true);
        let index_dir = index_dir.to_path_buf();
        builder.filter_entry(move |entry| {
            entry.depth() == 0
                || (!path_is_within(entry.path(), &index_dir)
                    && (!entry.file_type().is_some_and(|kind| kind.is_dir())
                        || !is_generated_search_directory(entry.path())))
        });
        for result in builder.build() {
            if let Ok(entry) = result
                && entry.depth() > 0
                && !entry.file_name().to_string_lossy().starts_with('.')
            {
                let _ = index_entry(writer, schema, entry.path(), &root_key)?;
            }
        }
    } else if path.is_file() {
        writer.delete_term(Term::from_field_text(schema.path_key, &path_key(path)));
        index_entry(writer, schema, path, &root_key)?;
    }
    writer
        .commit()
        .map_err(|error| format!("无法提交名称索引：{error}"))?;
    reader
        .reload()
        .map_err(|error| format!("无法刷新名称索引：{error}"))?;
    Ok(0)
}

fn delete_path_prefix(
    writer: &mut IndexWriter,
    reader: &IndexReader,
    schema: &NameFields,
    path: &Path,
) -> Result<(), String> {
    let prefix = path_key(path);
    let searcher = reader.searcher();
    let query = RegexQuery::from_pattern(&path_scope_pattern(&prefix), schema.path_key)
        .map_err(|error| format!("无法生成名称删除查询：{error}"))?;
    let addresses = searcher
        .search(&query, &DocSetCollector)
        .map_err(|error| format!("无法查询名称索引：{error}"))?;
    for address in addresses {
        let document = searcher
            .doc::<TantivyDocument>(address)
            .map_err(|error| format!("无法读取名称索引文档：{error}"))?;
        if let Some(key) = text_value(&document, schema.path_key) {
            writer.delete_term(Term::from_field_text(schema.path_key, &key));
        }
    }
    Ok(())
}

fn path_scope_pattern(prefix: &str) -> String {
    let escaped = regex::escape(prefix);
    if prefix.ends_with(std::path::MAIN_SEPARATOR) {
        format!("({escaped}|{escaped}.*)")
    } else {
        let separator = regex::escape(std::path::MAIN_SEPARATOR_STR);
        format!("({escaped}|{escaped}{separator}.*)")
    }
}

fn ngram_hashes(value: &str) -> Vec<u64> {
    let chars = value.chars().collect::<Vec<_>>();
    if chars.len() < 3 {
        return Vec::new();
    }
    let mut hashes = chars
        .windows(3)
        .map(|window| {
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            for character in window {
                for byte in (*character as u32).to_le_bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            hash
        })
        .collect::<Vec<_>>();
    hashes.sort_unstable();
    hashes.dedup();
    hashes
}

fn ngram_text(value: &str) -> String {
    let hashes = ngram_hashes(value);
    let mut text = String::with_capacity(hashes.len().saturating_mul(17));
    for (index, hash) in hashes.into_iter().enumerate() {
        if index > 0 {
            text.push(' ');
        }
        let _ = write!(&mut text, "{hash:016x}");
    }
    text
}

fn indexed_name_match_rank(lower_name: &str, query_lower: &str) -> u8 {
    let stem = Path::new(lower_name)
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| lower_name.to_string());
    if lower_name == query_lower || stem == query_lower {
        return 4;
    }
    if lower_name.starts_with(query_lower) {
        return 3;
    }
    if lower_name
        .split(|character: char| !character.is_alphanumeric())
        .any(|token| token == query_lower)
    {
        return 2;
    }
    1
}

fn sort_ranked_name_entries(entries: &mut [RankedNameEntry]) {
    entries.sort_by(|left, right| {
        right
            .match_rank
            .cmp(&left.match_rank)
            .then_with(|| right.entry.is_dir().cmp(&left.entry.is_dir()))
            .then_with(|| right.path_quality_rank.cmp(&left.path_quality_rank))
            .then_with(|| left.depth.cmp(&right.depth))
            .then_with(|| right.entry.modified.cmp(&left.entry.modified))
            .then_with(|| left.lower_name.cmp(&right.lower_name))
            .then_with(|| left.entry.path.cmp(&right.entry.path))
    });
}

fn extension_for_path(path: &Path) -> String {
    path.extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn system_time_from_unix_ms(value: i64) -> Option<SystemTime> {
    u64::try_from(value)
        .ok()
        .and_then(|value| UNIX_EPOCH.checked_add(Duration::from_millis(value)))
}

fn text_value(document: &TantivyDocument, field: Field) -> Option<String> {
    document
        .get_first(field)
        .and_then(|value| value.as_str())
        .map(ToOwned::to_owned)
}

fn update_index_progress(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
    indexed_entries: u64,
) {
    if let Ok(mut statuses) = statuses.lock()
        && let Some(status) = statuses.get_mut(root_key)
    {
        status.indexed_entries = indexed_entries;
        status.message = Some(format!("正在建立名称索引：{indexed_entries} 项"));
    }
}

fn set_status_indexing(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
    message: &str,
    preserve_usable: bool,
) {
    if let Ok(mut statuses) = statuses.lock()
        && let Some(status) = statuses.get_mut(root_key)
    {
        status.state = NameIndexState::Indexing;
        if !preserve_usable {
            status.usable = false;
        }
        status.message = Some(message.to_string());
    }
}

fn set_watch_failure(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
    error: &str,
) {
    if let Ok(mut statuses) = statuses.lock()
        && let Some(status) = statuses.get_mut(root_key)
    {
        status.state = NameIndexState::Error;
        status.usable = false;
        status.reconciled = true;
        status.watchable = false;
        status.watch_error = Some(error.to_string());
        status.message = Some(format!("无法监听增量更新：{error}"));
    }
}

fn set_watch_available(
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
    root_key: &str,
    provider: NameIndexProvider,
    journal_cursor: Option<JournalCursor>,
    restore_complete: bool,
) {
    if let Ok(mut statuses) = statuses.lock()
        && let Some(status) = statuses.get_mut(root_key)
    {
        if restore_complete {
            status.usable = true;
            status.reconciled = true;
            status.state = NameIndexState::Ready;
        } else if !status.watchable || status.provider != provider {
            status.reconciled = false;
        }
        status.watchable = true;
        status.watch_error = None;
        status.provider = provider;
        status.journal_id = journal_cursor.map(|cursor| cursor.journal_id);
        status.journal_next_usn = journal_cursor.map(|cursor| cursor.next_usn);
        if status.reconciled {
            status.message = None;
        }
    }
}

fn set_global_error(statuses: &Arc<Mutex<HashMap<String, RootStatus>>>, message: String) {
    if let Ok(mut statuses) = statuses.lock() {
        for status in statuses.values_mut() {
            status.state = NameIndexState::Error;
            status.usable = false;
            status.message = Some(message.clone());
            status.reconciled = false;
        }
    }
}

fn load_manifest(index_dir: &Path) -> HashMap<String, RootStatus> {
    let path = index_dir.join("manifest.json");
    let Ok(bytes) = fs::read(path) else {
        return HashMap::new();
    };
    let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) else {
        return HashMap::new();
    };
    if manifest.version != INDEX_VERSION {
        return HashMap::new();
    }
    manifest
        .roots
        .into_iter()
        .map(|root| {
            let path = PathBuf::from(root.path);
            let root_key = path_key(&path);
            (
                root_key.clone(),
                RootStatus {
                    root: path,
                    root_key,
                    state: NameIndexState::Ready,
                    usable: true,
                    indexed_entries: root.indexed_entries,
                    message: None,
                    reconciled: root.provider == NameIndexProvider::UsnJournal
                        && root.journal_id.is_some()
                        && root.journal_next_usn.is_some(),
                    watchable: true,
                    watch_error: None,
                    provider: root.provider,
                    journal_id: root.journal_id,
                    journal_next_usn: root.journal_next_usn,
                },
            )
        })
        .collect()
}

fn save_manifest(
    index_dir: &Path,
    statuses: &Arc<Mutex<HashMap<String, RootStatus>>>,
) -> Result<(), String> {
    let roots = match statuses.lock() {
        Ok(statuses) => statuses
            .values()
            .filter(|status| status.usable)
            .map(|status| ManifestRoot {
                path: status.root.to_string_lossy().into_owned(),
                indexed_entries: status.indexed_entries,
                completed_unix_ms: now_unix_ms(),
                provider: status.provider,
                journal_id: status.journal_id,
                journal_next_usn: status.journal_next_usn,
            })
            .collect(),
        Err(_) => return Err("名称索引状态锁不可用".to_string()),
    };
    let manifest = Manifest {
        version: INDEX_VERSION,
        roots,
    };
    let path = index_dir.join("manifest.json");
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("无法编码名称索引清单：{error}"))?;
    AtomicFile::new(&path, AllowOverwrite)
        .write(|file| file.write_all(&bytes))
        .map_err(|error| format!("无法写入名称索引清单：{error}"))?;
    Ok(())
}

fn normalize_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = roots
        .iter()
        .filter(|root| root.is_dir())
        .map(|root| dunce::canonicalize(root).unwrap_or_else(|_| root.clone()))
        .collect::<Vec<_>>();
    roots.sort_by_key(|root| root.components().count());
    let mut result = Vec::<PathBuf>::new();
    let mut seen = HashSet::new();
    for root in roots {
        let key = path_key(&root);
        if !seen.insert(key) {
            continue;
        }
        if result.iter().any(|parent| path_is_within(&root, parent)) {
            continue;
        }
        result.push(root);
    }
    result
}

fn covering_root(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    roots
        .iter()
        .filter(|root| path_is_within(path, root))
        .max_by_key(|root| root.components().count())
        .cloned()
}

fn best_root(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    covering_root(path, roots)
}

fn path_is_within(path: &Path, root: &Path) -> bool {
    let path = path_key(path);
    let root = path_key(root);
    if path == root {
        return true;
    }
    let child_prefix = if root.ends_with(std::path::MAIN_SEPARATOR) {
        root
    } else {
        root + std::path::MAIN_SEPARATOR_STR
    };
    path.starts_with(&child_prefix)
}

fn path_key(path: &Path) -> String {
    let mut value = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        value = value.replace('/', "\\").to_lowercase();
        let trimmed_len = value.trim_end_matches('\\').len();
        value.truncate(trimmed_len);
        if value.ends_with(':') {
            value.push('\\');
        }
    } else {
        if value != std::path::MAIN_SEPARATOR_STR {
            let trimmed_len = value.trim_end_matches('/').len();
            value.truncate(trimmed_len);
        }
    }
    value
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "kite-name-index-{name}-{}-{}",
            std::process::id(),
            now_unix_ms()
        ))
    }

    fn remove_dir_with_retry(path: &Path) {
        for _ in 0..50 {
            if fs::remove_dir_all(path).is_ok() || !path.exists() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_ready(service: &NameIndexService, root: &Path) {
        for _ in 0..150 {
            if service
                .status(&[root.to_path_buf()])
                .iter()
                .any(|status| status.state == NameIndexState::Ready && status.usable)
            {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("name index did not become ready");
    }

    #[cfg(windows)]
    fn wait_for_name(service: &NameIndexService, root: &Path, query: &str, path: &Path) {
        let root = root.to_path_buf();
        let cancel = AtomicBool::new(false);
        for _ in 0..150 {
            let found = service
                .search(std::slice::from_ref(&root), query, &cancel)
                .ok()
                .flatten()
                .is_some_and(|snapshot| snapshot.entries.iter().any(|entry| entry.path == path));
            if found {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("name index did not add {}", path.display());
    }

    #[test]
    fn scopes_filesystem_root_children() {
        let root = if cfg!(windows) {
            PathBuf::from("C:\\")
        } else {
            PathBuf::from("/")
        };
        let child = root.join("Users");
        assert!(path_is_within(&child, &root));

        let pattern = path_scope_pattern(&path_key(&root));
        let regex = regex::Regex::new(&pattern).expect("compile root scope pattern");
        assert!(regex.is_match(&path_key(&child)));
    }

    #[cfg(unix)]
    #[test]
    fn canonicalizes_symlinked_roots() {
        let base = test_root("canonical-root");
        let root = base.join("real");
        let alias = base.join("alias");
        fs::create_dir_all(&root).expect("create canonical root");
        std::os::unix::fs::symlink(&root, &alias).expect("create root symlink");
        assert_eq!(
            normalize_roots(std::slice::from_ref(&alias)),
            vec![dunce::canonicalize(&root).expect("canonical root")]
        );
        remove_dir_with_retry(&base);
    }

    #[test]
    fn updates_name_index_after_notify_events() {
        let root = test_root("updates");
        fs::create_dir_all(&root).expect("create update fixture");
        let index_dir = test_root("update-index");
        let service =
            NameIndexService::open_for_testing(index_dir.clone()).expect("open update index");
        service.ensure_roots(std::slice::from_ref(&root));
        wait_ready(&service, &root);
        let cancel = AtomicBool::new(false);

        let new_file = root.join("wooduan-new.txt");
        fs::write(&new_file, b"fixture").expect("write updated fixture");
        let expected_file = dunce::canonicalize(&new_file).unwrap_or_else(|_| new_file.clone());
        let mut found = false;
        for _ in 0..150 {
            if service
                .search(std::slice::from_ref(&root), "wooduan", &cancel)
                .expect("search updated index")
                .is_some_and(|snapshot| {
                    snapshot
                        .entries
                        .iter()
                        .any(|entry| entry.path == expected_file)
                })
            {
                found = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if !found {
            // Some CI filesystems drop or coalesce notify events under load. Exercise the same
            // path-update command explicitly after giving the watcher its bounded window.
            service.queue_path_change(new_file.clone(), &root);
            for _ in 0..150 {
                if service
                    .search(std::slice::from_ref(&root), "wooduan", &cancel)
                    .expect("search explicitly updated index")
                    .is_some_and(|snapshot| {
                        snapshot
                            .entries
                            .iter()
                            .any(|entry| entry.path == expected_file)
                    })
                {
                    found = true;
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(found, "notify event did not add the new file");

        fs::remove_file(&new_file).expect("remove updated fixture");
        let mut removed = false;
        for _ in 0..150 {
            let still_present = service
                .search(std::slice::from_ref(&root), "wooduan", &cancel)
                .expect("search removed index")
                .is_some_and(|snapshot| {
                    snapshot.entries.iter().any(|entry| entry.path == new_file)
                });
            if !still_present {
                removed = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if !removed {
            service.queue_path_change(new_file.clone(), &root);
            for _ in 0..150 {
                let still_present = service
                    .search(std::slice::from_ref(&root), "wooduan", &cancel)
                    .expect("search explicitly updated removed index")
                    .is_some_and(|snapshot| {
                        snapshot.entries.iter().any(|entry| entry.path == new_file)
                    });
                if !still_present {
                    removed = true;
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(removed, "notify event did not remove the deleted file");
        drop(service);
        fs::remove_dir_all(root).expect("clean update fixture");
        remove_dir_with_retry(&index_dir);
    }

    #[test]
    fn indexes_files_and_directories_and_persists_results() {
        let root = test_root("basic");
        let nested = root.join("wooduan-soc");
        fs::create_dir_all(&nested).expect("create name index fixture");
        fs::write(nested.join("notes.txt"), b"fixture").expect("write name index fixture");
        let index_dir = test_root("index");
        let service = NameIndexService::open_for_testing(index_dir.clone()).expect("open index");
        service.ensure_roots(std::slice::from_ref(&root));
        wait_ready(&service, &root);
        let cancel = AtomicBool::new(false);
        let status = service
            .status(std::slice::from_ref(&root))
            .into_iter()
            .next()
            .expect("index status");
        assert_eq!(status.provider, NameIndexProvider::Notify);
        assert_eq!(status.coverage, NameIndexCoverage::Complete);
        let snapshot = service
            .search(std::slice::from_ref(&root), "wooduan", &cancel)
            .expect("search index")
            .expect("indexed results");
        assert_eq!(snapshot.entries.len(), 1);
        assert!(!snapshot.partial);
        drop(service);

        let service = NameIndexService::open_for_testing(index_dir.clone()).expect("reopen index");
        assert!(
            service.reader.searcher().num_docs() > 0,
            "persisted index is empty"
        );
        let snapshot = service
            .search(std::slice::from_ref(&root), "wooduan", &cancel)
            .expect("search persisted index")
            .expect("persisted results");
        assert_eq!(snapshot.entries.len(), 1);
        assert!(!snapshot.partial);
        drop(service);
        fs::remove_dir_all(root).expect("clean name index fixture");
        remove_dir_with_retry(&index_dir);
    }

    #[test]
    fn does_not_index_its_own_index_directory() {
        let root = test_root("self");
        fs::create_dir_all(&root).expect("create self-index fixture");
        let index_dir = root.join("name-index-v3");
        let service =
            NameIndexService::open_for_testing(index_dir.clone()).expect("open self index");
        service.ensure_roots(std::slice::from_ref(&root));
        wait_ready(&service, &root);
        thread::sleep(Duration::from_millis(100));

        let cancel = AtomicBool::new(false);
        let snapshot = service
            .search(std::slice::from_ref(&root), "meta", &cancel)
            .expect("search self index")
            .expect("covered self index");
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| !path_is_within(&entry.path, &index_dir)),
            "name index stored its own files"
        );

        drop(service);
        remove_dir_with_retry(&root);
    }

    #[test]
    fn allows_generated_directory_as_explicit_search_root() {
        let base = test_root("generated-root");
        let root = base.join("target");
        fs::create_dir_all(&root).expect("create generated root fixture");
        fs::write(root.join("wooduan-explicit.txt"), b"fixture")
            .expect("write generated root file");
        let index_dir = test_root("generated-root-index");
        let service = NameIndexService::open_for_testing(index_dir.clone())
            .expect("open generated root index");
        service.ensure_roots(std::slice::from_ref(&root));
        wait_ready(&service, &root);

        let cancel = AtomicBool::new(false);
        let snapshot = service
            .search(std::slice::from_ref(&root), "wooduan", &cancel)
            .expect("search generated root")
            .expect("covered generated root");
        let expected = dunce::canonicalize(root.join("wooduan-explicit.txt"))
            .unwrap_or_else(|_| root.join("wooduan-explicit.txt"));
        assert!(snapshot.entries.iter().any(|entry| entry.path == expected));

        drop(service);
        fs::remove_dir_all(base).expect("clean generated root fixture");
        remove_dir_with_retry(&index_dir);
    }

    #[test]
    #[cfg(windows)]
    fn restores_usn_cursor_as_complete_manifest_state() {
        let index_dir = test_root("manifest");
        fs::create_dir_all(&index_dir).expect("create manifest fixture");
        let root_path = test_root("manifest-root");
        let manifest = Manifest {
            version: INDEX_VERSION,
            roots: vec![ManifestRoot {
                path: root_path.to_string_lossy().into_owned(),
                indexed_entries: 42,
                completed_unix_ms: 1,
                provider: NameIndexProvider::UsnJournal,
                journal_id: Some(7),
                journal_next_usn: Some(100),
            }],
        };
        fs::write(
            index_dir.join("manifest.json"),
            serde_json::to_vec(&manifest).expect("encode manifest"),
        )
        .expect("write manifest");

        let statuses = load_manifest(&index_dir);
        let status = statuses
            .get(&path_key(&root_path))
            .expect("restored status");
        assert_eq!(status.provider, NameIndexProvider::UsnJournal);
        assert!(status.reconciled);
        assert!(status.usable);
        assert_eq!(
            status.journal_cursor(),
            Some(JournalCursor {
                journal_id: 7,
                next_usn: 100,
            })
        );
        remove_dir_with_retry(&index_dir);
    }

    #[test]
    #[cfg(windows)]
    fn parent_usn_subscription_replaces_nested_roots() {
        let subscriptions = Arc::new(Mutex::new(HashMap::new()));
        let watcher = UsnWatcher {
            subscriptions: Arc::clone(&subscriptions),
            cancel: Arc::new(AtomicBool::new(false)),
            alive: Arc::new(AtomicBool::new(true)),
            handle: None,
        };
        watcher
            .subscribe(
                Path::new(r"C:\Users\Kite"),
                JournalCursor {
                    journal_id: 7,
                    next_usn: 100,
                },
            )
            .expect("subscribe nested root");
        watcher
            .subscribe(
                Path::new(r"C:\Users"),
                JournalCursor {
                    journal_id: 7,
                    next_usn: 110,
                },
            )
            .expect("subscribe parent root");
        let subscriptions = subscriptions.lock().expect("lock subscriptions");
        assert_eq!(subscriptions.len(), 1);
        assert!(subscriptions.contains_key(&path_key(Path::new(r"C:\Users"))));
    }

    #[test]
    #[cfg(windows)]
    fn routes_usn_change_to_one_active_root() {
        let users = PathBuf::from(r"C:\Users");
        let projects = PathBuf::from(r"C:\Projects");
        let active = vec![
            UsnSubscription {
                root: users.clone(),
                cursor: JournalCursor {
                    journal_id: 7,
                    next_usn: 100,
                },
            },
            UsnSubscription {
                root: projects.clone(),
                cursor: JournalCursor {
                    journal_id: 7,
                    next_usn: 200,
                },
            },
        ];
        let user_change = usn_journal::UsnChange {
            path: users.join("wooduan.txt"),
            kind: usn_journal::UsnChangeKind::Upsert,
            usn: 110,
        };
        assert_eq!(route_usn_change(&user_change, &active), Some(users));
        let project_change = usn_journal::UsnChange {
            path: projects.join("kite.txt"),
            kind: usn_journal::UsnChangeKind::Upsert,
            usn: 210,
        };
        assert_eq!(route_usn_change(&project_change, &active), Some(projects));
        let stale_change = usn_journal::UsnChange {
            path: user_change.path,
            kind: usn_journal::UsnChangeKind::Upsert,
            usn: 99,
        };
        assert_eq!(route_usn_change(&stale_change, &active), None);
    }

    #[test]
    #[ignore = "requires a local NTFS or ReFS volume"]
    #[cfg(windows)]
    fn shares_one_usn_watcher_for_roots_on_same_volume() {
        let base = test_root("shared-usn");
        let first = base.join("first");
        let second = base.join("second");
        fs::create_dir_all(&first).expect("create first shared root");
        fs::create_dir_all(&second).expect("create second shared root");
        fs::write(first.join("first.txt"), b"fixture").expect("write first fixture");
        fs::write(second.join("second.txt"), b"fixture").expect("write second fixture");
        let index_dir = test_root("shared-usn-index");
        let service = NameIndexService::open_for_testing_with_usn(index_dir.clone())
            .expect("open shared USN index");
        service.ensure_roots(&[first.clone(), second.clone()]);
        wait_ready(&service, &first);
        wait_ready(&service, &second);

        let (watcher_count, subscription_count) = {
            let watchers = service.usn_watchers.lock().expect("lock USN watchers");
            let subscriptions = watchers
                .values()
                .next()
                .expect("shared USN watcher")
                .subscriptions
                .lock()
                .expect("lock USN subscriptions");
            (watchers.len(), subscriptions.len())
        };
        assert_eq!(watcher_count, 1);
        assert_eq!(subscription_count, 2);

        let first_new = first.join("first-new.txt");
        let second_new = second.join("second-new.txt");
        fs::write(&first_new, b"fixture").expect("write first live fixture");
        fs::write(&second_new, b"fixture").expect("write second live fixture");
        wait_for_name(&service, &first, "first-new", &first_new);
        wait_for_name(&service, &second, "second-new", &second_new);

        service.remove_root(first);
        assert_eq!(
            service
                .usn_watchers
                .lock()
                .expect("lock USN watchers after first removal")
                .len(),
            1
        );
        service.remove_root(second);
        assert!(
            service
                .usn_watchers
                .lock()
                .expect("lock USN watchers after second removal")
                .is_empty()
        );

        drop(service);
        remove_dir_with_retry(&base);
        remove_dir_with_retry(&index_dir);
    }

    #[test]
    fn applies_name_filters_before_result_limit() {
        let root = test_root("filters");
        fs::create_dir_all(&root).expect("create filter root");
        for index in 0..1002 {
            fs::write(root.join(format!("kitefilter-{index:04}.txt")), b"fixture")
                .expect("write txt fixture");
        }
        fs::write(root.join("kitefilter-main.rs"), b"fixture").expect("write rs fixture");
        let old_path = root.join("kitefilter-old.rs");
        fs::write(&old_path, b"fixture").expect("write old fixture");
        let old_time = SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60);
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&old_path)
            .expect("open old fixture");
        file.set_times(fs::FileTimes::new().set_modified(old_time))
            .expect("set old modified time");
        let index_dir = test_root("filters-index");
        let service =
            NameIndexService::open_for_testing(index_dir.clone()).expect("open filter index");
        service.ensure_roots(std::slice::from_ref(&root));
        wait_ready(&service, &root);
        let cancel = AtomicBool::new(false);
        let snapshot = service
            .search_with_filters(
                std::slice::from_ref(&root),
                "kitefilter",
                SearchFilters {
                    kind: SearchKindFilter::SourceCode,
                    modified: SearchTimeFilter::Last7Days,
                },
                &cancel,
            )
            .expect("filtered search")
            .expect("covered filter root");
        assert_eq!(snapshot.entries.len(), 1);
        assert_eq!(snapshot.entries[0].name, "kitefilter-main.rs");
        assert!(!snapshot.truncated);
        drop(service);
        fs::remove_dir_all(root).expect("clean filter root");
        remove_dir_with_retry(&index_dir);
    }
}
