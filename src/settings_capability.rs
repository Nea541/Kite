//! UI-independent settings, session, navigation, and window-state capabilities.
//!
//! The module owns the storage envelope, schema migration, revisions, atomic
//! writes, sensitive-value filtering, path repair, and deterministic error
//! semantics. CLI, MCP, and native shells are adapters over the same capability.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::core_api::{CoreError, CoreErrorKind};
use crate::session::{self, GitClientWindowSessionDto, SessionStateDto, SessionTabDto};
use crate::tool_registry::ToolPolicy;
use crate::ui_preferences::{AppearancePreference, ColumnViewRule, PaletteHistory, UiPreferences};
use crate::workbench::{WORKBENCH_TAB_FILES, WorkbenchTab, WorkbenchTabKind};

const SETTINGS_SCHEMA_VERSION: u32 = 1;
const SESSION_SCHEMA_VERSION: u32 = 2;
const WINDOW_STATE_SCHEMA_VERSION: u32 = 1;
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
const MAX_SESSION_BYTES: u64 = 2 * 1024 * 1024;
const MAX_WINDOW_STATE_BYTES: u64 = 64 * 1024;
const MAX_COLUMN_RULES: usize = 512;
const MAX_REPOSITORY_RULES: usize = 128;
const MAX_WORKSPACES: usize = 64;
const MAX_TABS_PER_WORKSPACE: usize = 64;
const MAX_WINDOWS: usize = 64;
const MIN_VISIBLE_WINDOW_PIXELS: i64 = 80;
const MAX_CACHED_SESSIONS: usize = 8;

static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

#[derive(Clone, Debug)]
pub struct CapabilityPaths {
    pub settings: PathBuf,
    pub session: PathBuf,
    pub window_state: PathBuf,
    pub home: PathBuf,
    pub default_directory: PathBuf,
}

impl CapabilityPaths {
    pub fn discover() -> Self {
        let home = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
        let settings = std::env::var_os("KITE_UI_PREFERENCES_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                dirs::config_dir()
                    .or_else(dirs::data_local_dir)
                    .map(|path| path.join("Kite").join("ui.json"))
            })
            .unwrap_or_else(|| home.join("Kite").join("ui.json"));
        let session = std::env::var_os("KITE_SESSION_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                dirs::data_local_dir()
                    .or_else(dirs::data_dir)
                    .map(|path| path.join("Kite").join("session.json"))
            })
            .unwrap_or_else(|| home.join("Kite").join("session.json"));
        let window_state = std::env::var_os("KITE_WINDOW_STATE_PATH")
            .map(PathBuf::from)
            .or_else(|| {
                dirs::data_local_dir()
                    .or_else(dirs::data_dir)
                    .map(|path| path.join("Kite").join("window-state.json"))
            })
            .unwrap_or_else(|| home.join("Kite").join("window-state.json"));
        Self {
            settings,
            session,
            window_state,
            default_directory: home.clone(),
            home,
        }
    }

    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            settings: root.join("ui.json"),
            session: root.join("session.json"),
            window_state: root.join("window-state.json"),
            home: root.join("home"),
            default_directory: root.join("home"),
        }
    }
}

#[derive(Clone)]
pub struct SettingsCapability {
    paths: CapabilityPaths,
    clock: Clock,
}

impl SettingsCapability {
    pub fn new() -> Self {
        Self::with_paths(CapabilityPaths::discover())
    }

    pub fn with_paths(paths: CapabilityPaths) -> Self {
        Self {
            paths,
            clock: Arc::new(unix_ms),
        }
    }

    pub fn with_clock(
        paths: CapabilityPaths,
        clock: impl Fn() -> u64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            paths,
            clock: Arc::new(clock),
        }
    }

    pub fn paths(&self) -> &CapabilityPaths {
        &self.paths
    }

    pub fn invoke(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
    ) -> Result<(Value, bool), CoreError> {
        match tool {
            "settings_get" => self.settings_get(arguments).map(|data| (data, false)),
            "settings_update" => self.settings_update(arguments),
            "settings_reset" => self.settings_reset(arguments),
            "session_get" => self.session_get(arguments).map(|data| (data, false)),
            "session_save" => self.session_save(arguments),
            "session_restore" => self.session_restore(arguments).map(|data| (data, false)),
            "navigation_resolve" => self.navigation_resolve(arguments).map(|data| (data, false)),
            "window_state_get" => self.window_state_get(arguments).map(|data| (data, false)),
            "window_state_update" => self.window_state_update(arguments),
            _ => Err(CoreError::not_found(
                "unknown_tool",
                format!("unknown settings capability: {tool}"),
            )),
        }
    }

    fn settings_get(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let _include_defaults = optional_bool(arguments, "include_defaults")?.unwrap_or(true);
        let loaded = self.load_settings()?;
        Ok(settings_success_data(&loaded, Vec::new(), None))
    }

    fn settings_update(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        let expected_revision = optional_nonempty_string(arguments, "expected_revision")?;
        let mode = optional_string(arguments, "mode")?.unwrap_or_else(|| "merge".to_string());
        if !matches!(mode.as_str(), "merge" | "replace") {
            return Err(settings_invalid("mode", "mode must be merge or replace"));
        }
        let patch = arguments
            .get("settings")
            .ok_or_else(|| settings_invalid("settings", "settings is required"))?;
        reject_sensitive_fields(patch, "settings")?;
        let mut loaded = self.load_settings()?;
        if let Some(expected) = expected_revision.as_deref()
            && expected != loaded.document.revision
        {
            return Err(revision_conflict(
                "settings_revision_conflict",
                "settings revision changed",
                expected,
                &loaded.document.revision,
            ));
        }
        let before = loaded.document.clone();
        let current_value = serde_json::to_value(&before)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        let candidate = if mode == "merge" {
            merge_settings_value(current_value, patch.clone())?
        } else {
            build_replace_settings_value(patch.clone())?
        };
        let mut document: SettingsDocument = serde_json::from_value(candidate)
            .map_err(|error| settings_invalid("settings", error.to_string()))?;
        document.schema_version = SETTINGS_SCHEMA_VERSION;
        document.revision = before.revision.clone();
        document.updated_at_unix_ms = before.updated_at_unix_ms;
        normalize_settings(&mut document)?;
        let changed_fields = changed_settings_fields(&before, &document);
        if changed_fields.is_empty() {
            loaded.document = document;
            return Ok((
                settings_success_data(&loaded, Vec::new(), Some(Vec::new())),
                false,
            ));
        }
        document.revision = self.next_revision("settings");
        document.updated_at_unix_ms = (self.clock)();
        self.write_settings(&document, loaded.rotate_backup)?;
        loaded.document = document;
        loaded.found = true;
        loaded.source = "primary";
        loaded.migrated = false;
        Ok((
            settings_success_data(&loaded, Vec::new(), Some(changed_fields)),
            true,
        ))
    }

    fn settings_reset(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        let expected_revision = optional_nonempty_string(arguments, "expected_revision")?;
        let groups = string_array(arguments, "groups")?;
        if groups.is_empty() {
            return Err(settings_invalid("groups", "groups must not be empty"));
        }
        if groups.iter().any(|group| group == "all") && groups.len() != 1 {
            return Err(settings_invalid(
                "groups",
                "all cannot be combined with another group",
            ));
        }
        let valid = [
            "startup",
            "appearance",
            "layout",
            "columns",
            "git",
            "tools",
            "updates",
            "all",
        ];
        for group in &groups {
            if !valid.contains(&group.as_str()) {
                return Err(settings_invalid("groups", "unknown settings group"));
            }
        }
        let mut loaded = self.load_settings()?;
        if let Some(expected) = expected_revision.as_deref()
            && expected != loaded.document.revision
        {
            return Err(revision_conflict(
                "settings_revision_conflict",
                "settings revision changed",
                expected,
                &loaded.document.revision,
            ));
        }
        let before = loaded.document.clone();
        let defaults = SettingsDocument::default();
        if groups.iter().any(|group| group == "all") {
            loaded.document.startup = defaults.startup;
            loaded.document.appearance = defaults.appearance;
            loaded.document.layout = defaults.layout;
            loaded.document.columns = defaults.columns;
            loaded.document.git = defaults.git;
            loaded.document.tools = defaults.tools;
            loaded.document.updates = defaults.updates;
        } else {
            for group in &groups {
                match group.as_str() {
                    "startup" => loaded.document.startup = defaults.startup.clone(),
                    "appearance" => loaded.document.appearance = defaults.appearance,
                    "layout" => loaded.document.layout = defaults.layout.clone(),
                    "columns" => loaded.document.columns = defaults.columns.clone(),
                    "git" => loaded.document.git = defaults.git.clone(),
                    "tools" => loaded.document.tools = defaults.tools.clone(),
                    "updates" => loaded.document.updates = defaults.updates.clone(),
                    _ => {}
                }
            }
        }
        normalize_settings(&mut loaded.document)?;
        let changed_fields = changed_settings_fields(&before, &loaded.document);
        if changed_fields.is_empty() {
            return Ok((
                settings_success_data(&loaded, Vec::new(), Some(Vec::new())),
                false,
            ));
        }
        loaded.document.revision = self.next_revision("settings");
        loaded.document.updated_at_unix_ms = (self.clock)();
        self.write_settings(&loaded.document, loaded.rotate_backup)?;
        loaded.found = true;
        loaded.source = "primary";
        loaded.migrated = false;
        let mut data = settings_success_data(&loaded, Vec::new(), Some(changed_fields));
        if let Some(object) = data.as_object_mut() {
            object.insert("reset_groups".to_string(), json!(groups));
        }
        Ok((data, true))
    }

    fn load_settings(&self) -> Result<LoadedSettings, CoreError> {
        let path = &self.paths.settings;
        let backup = backup_path(path);
        if !path.exists() {
            return Ok(LoadedSettings::default_document());
        }
        let primary = read_bounded(path, MAX_SETTINGS_BYTES, "settings_too_large");
        match primary.and_then(|bytes| parse_settings_bytes(&bytes)) {
            Ok((document, migrated, warnings)) => Ok(LoadedSettings {
                document,
                found: true,
                source: "primary",
                migrated,
                warnings,
                rotate_backup: true,
            }),
            Err(primary_error)
                if !matches!(
                    primary_error.code.as_str(),
                    "settings_schema_unsupported" | "settings_too_large"
                ) =>
            {
                if backup.exists() {
                    let recovered = read_bounded(&backup, MAX_SETTINGS_BYTES, "settings_too_large")
                        .and_then(|bytes| parse_settings_bytes(&bytes));
                    if let Ok((document, migrated, mut warnings)) = recovered {
                        warnings.push("settings_backup_recovered".to_string());
                        return Ok(LoadedSettings {
                            document,
                            found: true,
                            source: "backup",
                            migrated,
                            warnings,
                            rotate_backup: false,
                        });
                    }
                }
                Err(primary_error)
            }
            Err(error) => Err(error),
        }
    }

    fn write_settings(
        &self,
        document: &SettingsDocument,
        rotate_backup: bool,
    ) -> Result<(), CoreError> {
        let value = settings_storage_value(document)?;
        let bytes = serde_json::to_vec_pretty(&value)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if bytes.len() as u64 > MAX_SETTINGS_BYTES {
            return Err(settings_too_large());
        }
        atomic_write(
            &self.paths.settings,
            &bytes,
            rotate_backup,
            "settings_write_failed",
        )
    }

    fn next_revision(&self, domain: &str) -> String {
        let sequence = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
        format!("rev_{:x}_{domain}_{sequence:x}", (self.clock)())
    }
}

impl Default for SettingsCapability {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsDocument {
    pub schema_version: u32,
    pub revision: String,
    pub updated_at_unix_ms: u64,
    pub startup: SettingsStartup,
    pub appearance: AppearancePreference,
    pub layout: SettingsLayout,
    pub columns: SettingsColumns,
    pub git: SettingsGit,
    pub tools: SettingsTools,
    pub updates: SettingsUpdates,
    pub palette: PaletteHistory,
}

impl Default for SettingsDocument {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            revision: "rev_default".to_string(),
            updated_at_unix_ms: 0,
            startup: SettingsStartup::default(),
            appearance: AppearancePreference::default(),
            layout: SettingsLayout::default(),
            columns: SettingsColumns::default(),
            git: SettingsGit::default(),
            tools: SettingsTools::default(),
            updates: SettingsUpdates::default(),
            palette: PaletteHistory::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsStartup {
    pub restore_session: bool,
}

impl Default for SettingsStartup {
    fn default() -> Self {
        Self {
            restore_session: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsLayout {
    pub sidebar_visible: bool,
    pub preview_visible: bool,
    pub column_details_visible: bool,
    pub date_column_visible: bool,
    pub kind_column_visible: bool,
    pub size_column_visible: bool,
    pub column_width: u16,
}

impl Default for SettingsLayout {
    fn default() -> Self {
        Self {
            sidebar_visible: true,
            preview_visible: true,
            column_details_visible: false,
            date_column_visible: true,
            kind_column_visible: true,
            size_column_visible: true,
            column_width: 320,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsColumns {
    pub default_rule: ColumnViewRule,
    pub rules: BTreeMap<String, ColumnViewRule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsGit {
    pub auto_fetch: bool,
    pub auto_fetch_minutes: u32,
    pub branch_favorites: BTreeMap<String, BTreeSet<String>>,
    pub protected_patterns: BTreeMap<String, BTreeSet<String>>,
}

impl Default for SettingsGit {
    fn default() -> Self {
        Self {
            auto_fetch: false,
            auto_fetch_minutes: 15,
            branch_favorites: BTreeMap::new(),
            protected_patterns: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsTools {
    pub pinned: Vec<String>,
    pub hidden: Vec<String>,
    pub order: Vec<String>,
    pub recent: Vec<String>,
    #[serde(default)]
    pub recent_applications: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsUpdates {
    pub auto_update: bool,
    pub channel: String,
    pub download_route: String,
    pub last_checked_at_unix_ms: u64,
}

impl Default for SettingsUpdates {
    fn default() -> Self {
        Self {
            auto_update: true,
            channel: "auto".to_string(),
            download_route: String::new(),
            last_checked_at_unix_ms: 0,
        }
    }
}

struct LoadedSettings {
    document: SettingsDocument,
    found: bool,
    source: &'static str,
    migrated: bool,
    warnings: Vec<String>,
    rotate_backup: bool,
}

impl LoadedSettings {
    fn default_document() -> Self {
        Self {
            document: SettingsDocument::default(),
            found: false,
            source: "default",
            migrated: false,
            warnings: Vec::new(),
            rotate_backup: false,
        }
    }
}

fn settings_success_data(
    loaded: &LoadedSettings,
    mut warnings: Vec<String>,
    changed_fields: Option<Vec<String>>,
) -> Value {
    warnings.extend(loaded.warnings.iter().cloned());
    warnings.sort();
    warnings.dedup();
    let mut value = json!({
        "found": loaded.found,
        "source": loaded.source,
        "settings": loaded.document,
        "migrated": loaded.migrated,
        "warnings": warnings,
    });
    if let Some(changed_fields) = changed_fields {
        value
            .as_object_mut()
            .expect("settings result object")
            .insert("changed_fields".to_string(), json!(changed_fields));
    }
    value
}

fn parse_settings_bytes(bytes: &[u8]) -> Result<(SettingsDocument, bool, Vec<String>), CoreError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| settings_corrupt("invalid JSON"))?;
    let object = value
        .as_object()
        .ok_or_else(|| settings_corrupt("settings document must be an object"))?;
    let version = object
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| settings_corrupt("schema_version is missing"))? as u32;
    if version > SETTINGS_SCHEMA_VERSION {
        return Err(CoreError::conflict(
            "settings_schema_unsupported",
            "settings schema version is newer than this Kite build",
        )
        .with_details(json!({ "schema_version": version }))
        .with_recovery("Upgrade Kite; do not overwrite the newer settings file."));
    }
    if version != SETTINGS_SCHEMA_VERSION {
        return Err(settings_corrupt("unsupported settings schema version"));
    }

    let mut warnings = Vec::new();
    let mut object = object.clone();
    let sanitized = sanitize_sensitive_map(&mut object, &mut warnings);
    let grouped = [
        "startup",
        "layout",
        "columns",
        "git",
        "tools",
        "updates",
        "palette",
        "revision",
        "updated_at_unix_ms",
    ]
    .iter()
    .any(|key| sanitized.contains_key(*key));

    if grouped {
        let allowed = [
            "schema_version",
            "revision",
            "updated_at_unix_ms",
            "startup",
            "appearance",
            "layout",
            "columns",
            "git",
            "tools",
            "updates",
            "palette",
            "restore_session",
            "sidebar_visible",
            "preview_visible",
            "column_details_visible",
            "date_column_visible",
            "kind_column_visible",
            "size_column_visible",
            "column_width",
            "git_auto_fetch",
            "git_auto_fetch_minutes",
            "default_column_rule",
            "column_rules",
            "git_branch_favorites",
            "git_protected_patterns",
            "tool_policy",
        ];
        for key in sanitized.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(settings_invalid(
                    key,
                    "unknown settings field in current schema",
                ));
            }
        }
        let mut filtered = Map::new();
        for key in [
            "schema_version",
            "revision",
            "updated_at_unix_ms",
            "startup",
            "appearance",
            "layout",
            "columns",
            "git",
            "tools",
            "updates",
            "palette",
        ] {
            if let Some(value) = sanitized.get(key) {
                filtered.insert(key.to_string(), value.clone());
            }
        }
        let mut document: SettingsDocument = serde_json::from_value(Value::Object(filtered))
            .map_err(|error| settings_invalid("settings", error.to_string()))?;
        normalize_settings(&mut document)?;
        return Ok((document, false, warnings));
    }

    let legacy: LegacyUiPreferencesFile = serde_json::from_value(Value::Object(sanitized.clone()))
        .map_err(|error| settings_invalid("settings", error.to_string()))?;
    let mut document = settings_from_legacy(legacy);
    normalize_settings(&mut document)?;
    warnings.push("settings_legacy_migrated".to_string());
    Ok((document, true, warnings))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
struct LegacyUiPreferencesFile {
    schema_version: u32,
    restore_session: bool,
    appearance: AppearancePreference,
    sidebar_visible: bool,
    preview_visible: bool,
    column_details_visible: bool,
    date_column_visible: bool,
    kind_column_visible: bool,
    size_column_visible: bool,
    column_width: u16,
    git_auto_fetch: bool,
    git_auto_fetch_minutes: u32,
    default_column_rule: ColumnViewRule,
    column_rules: BTreeMap<String, ColumnViewRule>,
    git_branch_favorites: BTreeMap<String, BTreeSet<String>>,
    git_protected_patterns: BTreeMap<String, BTreeSet<String>>,
    tool_policy: ToolPolicy,
    palette_history: PaletteHistory,
}

impl Default for LegacyUiPreferencesFile {
    fn default() -> Self {
        let defaults = UiPreferences::default();
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            restore_session: defaults.restore_session,
            appearance: defaults.appearance,
            sidebar_visible: defaults.sidebar_visible,
            preview_visible: defaults.preview_visible,
            column_details_visible: defaults.column_details_visible,
            date_column_visible: defaults.date_column_visible,
            kind_column_visible: defaults.kind_column_visible,
            size_column_visible: defaults.size_column_visible,
            column_width: defaults.column_width,
            git_auto_fetch: defaults.git_auto_fetch,
            git_auto_fetch_minutes: defaults.git_auto_fetch_minutes,
            default_column_rule: defaults.default_column_rule,
            column_rules: defaults.column_rules,
            git_branch_favorites: defaults.git_branch_favorites,
            git_protected_patterns: defaults.git_protected_patterns,
            tool_policy: defaults.tool_policy,
            palette_history: defaults.palette_history,
        }
    }
}

fn settings_from_legacy(legacy: LegacyUiPreferencesFile) -> SettingsDocument {
    SettingsDocument {
        startup: SettingsStartup {
            restore_session: legacy.restore_session,
        },
        appearance: legacy.appearance,
        layout: SettingsLayout {
            sidebar_visible: legacy.sidebar_visible,
            preview_visible: legacy.preview_visible,
            column_details_visible: legacy.column_details_visible,
            date_column_visible: legacy.date_column_visible,
            kind_column_visible: legacy.kind_column_visible,
            size_column_visible: legacy.size_column_visible,
            column_width: legacy.column_width,
        },
        columns: SettingsColumns {
            default_rule: legacy.default_column_rule,
            rules: legacy.column_rules,
        },
        git: SettingsGit {
            auto_fetch: legacy.git_auto_fetch,
            auto_fetch_minutes: legacy.git_auto_fetch_minutes,
            branch_favorites: legacy.git_branch_favorites,
            protected_patterns: legacy.git_protected_patterns,
        },
        tools: SettingsTools {
            pinned: legacy.tool_policy.pinned_tool_ids,
            hidden: legacy.tool_policy.hidden_tool_ids,
            order: legacy.tool_policy.user_order,
            recent: legacy.tool_policy.recent_tool_ids,
            recent_applications: Vec::new(),
        },
        palette: legacy.palette_history,
        ..SettingsDocument::default()
    }
}

fn settings_storage_value(document: &SettingsDocument) -> Result<Value, CoreError> {
    let mut value = serde_json::to_value(document)
        .map_err(|error| CoreError::new("serialization", error.to_string()))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| CoreError::new("serialization", "settings document is not an object"))?;
    object.insert(
        "restore_session".to_string(),
        json!(document.startup.restore_session),
    );
    object.insert("appearance".to_string(), json!(document.appearance));
    object.insert(
        "sidebar_visible".to_string(),
        json!(document.layout.sidebar_visible),
    );
    object.insert(
        "preview_visible".to_string(),
        json!(document.layout.preview_visible),
    );
    object.insert(
        "column_details_visible".to_string(),
        json!(document.layout.column_details_visible),
    );
    object.insert(
        "date_column_visible".to_string(),
        json!(document.layout.date_column_visible),
    );
    object.insert(
        "kind_column_visible".to_string(),
        json!(document.layout.kind_column_visible),
    );
    object.insert(
        "size_column_visible".to_string(),
        json!(document.layout.size_column_visible),
    );
    object.insert(
        "column_width".to_string(),
        json!(document.layout.column_width),
    );
    object.insert("git_auto_fetch".to_string(), json!(document.git.auto_fetch));
    object.insert(
        "git_auto_fetch_minutes".to_string(),
        json!(document.git.auto_fetch_minutes),
    );
    object.insert(
        "default_column_rule".to_string(),
        serde_json::to_value(&document.columns.default_rule)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    object.insert(
        "column_rules".to_string(),
        serde_json::to_value(&document.columns.rules)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    object.insert(
        "git_branch_favorites".to_string(),
        serde_json::to_value(&document.git.branch_favorites)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    object.insert(
        "git_protected_patterns".to_string(),
        serde_json::to_value(&document.git.protected_patterns)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    object.insert(
        "tool_policy".to_string(),
        serde_json::to_value(ToolPolicy {
            pinned_tool_ids: document.tools.pinned.clone(),
            hidden_tool_ids: document.tools.hidden.clone(),
            user_order: document.tools.order.clone(),
            recent_tool_ids: document.tools.recent.clone(),
        })
        .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    Ok(value)
}

fn merge_settings_value(mut current: Value, patch: Value) -> Result<Value, CoreError> {
    let patch_object = patch
        .as_object()
        .ok_or_else(|| settings_invalid("settings", "settings must be an object"))?;
    for forbidden in ["schema_version", "revision", "updated_at_unix_ms"] {
        if patch_object.contains_key(forbidden) {
            return Err(settings_invalid(forbidden, "Core manages schema metadata"));
        }
    }
    deep_merge(&mut current, &patch)?;
    Ok(current)
}

fn build_replace_settings_value(patch: Value) -> Result<Value, CoreError> {
    let object = patch
        .as_object()
        .ok_or_else(|| settings_invalid("settings", "settings must be an object"))?;
    for required in [
        "startup",
        "appearance",
        "layout",
        "columns",
        "git",
        "tools",
        "updates",
    ] {
        if !object.contains_key(required) {
            return Err(settings_invalid(
                required,
                "replace mode requires a complete settings document",
            ));
        }
    }
    let mut value = patch;
    let object = value
        .as_object_mut()
        .expect("replace settings object checked above");
    object.insert("schema_version".to_string(), json!(SETTINGS_SCHEMA_VERSION));
    object.insert("revision".to_string(), json!("rev_replace"));
    object.insert("updated_at_unix_ms".to_string(), json!(0));
    Ok(value)
}

fn deep_merge(target: &mut Value, patch: &Value) -> Result<(), CoreError> {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (key, value) in patch {
                if value.is_null() {
                    return Err(settings_invalid(
                        key,
                        "null is not a deletion instruction in settings merge",
                    ));
                }
                match target.get_mut(key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        deep_merge(existing, value)?;
                    }
                    _ => {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
            Ok(())
        }
        (target, patch) => {
            *target = patch.clone();
            Ok(())
        }
    }
}

fn normalize_settings(document: &mut SettingsDocument) -> Result<(), CoreError> {
    document.schema_version = SETTINGS_SCHEMA_VERSION;
    if document.revision.trim().is_empty() {
        document.revision = "rev_default".to_string();
    }
    document.layout.column_width = document.layout.column_width.clamp(240, 480);
    document.git.auto_fetch_minutes = document.git.auto_fetch_minutes.clamp(5, 240);
    document.updates.channel = document.updates.channel.trim().to_ascii_lowercase();
    if document.updates.channel.is_empty() {
        document.updates.channel = "auto".to_string();
    }
    if !matches!(
        document.updates.channel.as_str(),
        "auto" | "stable" | "preview"
    ) {
        return Err(settings_invalid(
            "updates.channel",
            "updates.channel must be auto, stable, or preview",
        ));
    }
    document.updates.download_route = document.updates.download_route.trim().to_string();
    if document.updates.download_route.chars().count() > 2048 {
        return Err(settings_invalid(
            "updates.download_route",
            "updates.download_route must not exceed 2048 characters",
        ));
    }
    if document.columns.rules.len() > MAX_COLUMN_RULES {
        return Err(settings_too_large());
    }
    if document.git.branch_favorites.len() > MAX_REPOSITORY_RULES
        || document.git.protected_patterns.len() > MAX_REPOSITORY_RULES
    {
        return Err(settings_too_large());
    }
    document.columns.rules = document
        .columns
        .rules
        .iter()
        .map(|(path, rule)| {
            let mut rule = rule.clone();
            rule.collapsed_groups = rule.collapsed_groups.into_iter().collect();
            (normalize_path_rule_key(path), rule)
        })
        .collect();
    normalize_string_set_map(&mut document.git.branch_favorites);
    normalize_string_set_map(&mut document.git.protected_patterns);
    for values in [
        &mut document.tools.pinned,
        &mut document.tools.hidden,
        &mut document.tools.order,
        &mut document.tools.recent,
        &mut document.tools.recent_applications,
    ] {
        dedupe_stable(values);
    }
    document.tools.recent.truncate(5);
    document.tools.recent_applications.truncate(5);
    document.palette.normalize();
    Ok(())
}

fn normalize_string_set_map(map: &mut BTreeMap<String, BTreeSet<String>>) {
    *map = map
        .iter()
        .filter_map(|(key, values)| {
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            let values = values
                .iter()
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
                .collect::<BTreeSet<_>>();
            (!values.is_empty()).then(|| (normalize_path_rule_key(key), values))
        })
        .collect();
}

fn changed_settings_fields(before: &SettingsDocument, after: &SettingsDocument) -> Vec<String> {
    let mut fields = Vec::new();
    if before.startup.restore_session != after.startup.restore_session {
        fields.push("startup.restore_session".to_string());
    }
    if before.appearance != after.appearance {
        fields.push("appearance".to_string());
    }
    if before.layout.sidebar_visible != after.layout.sidebar_visible {
        fields.push("layout.sidebar_visible".to_string());
    }
    if before.layout.preview_visible != after.layout.preview_visible {
        fields.push("layout.preview_visible".to_string());
    }
    if before.layout.column_details_visible != after.layout.column_details_visible {
        fields.push("layout.column_details_visible".to_string());
    }
    if before.layout.date_column_visible != after.layout.date_column_visible {
        fields.push("layout.date_column_visible".to_string());
    }
    if before.layout.kind_column_visible != after.layout.kind_column_visible {
        fields.push("layout.kind_column_visible".to_string());
    }
    if before.layout.size_column_visible != after.layout.size_column_visible {
        fields.push("layout.size_column_visible".to_string());
    }
    if before.layout.column_width != after.layout.column_width {
        fields.push("layout.column_width".to_string());
    }
    if before.columns.default_rule != after.columns.default_rule {
        fields.push("columns.default_rule".to_string());
    }
    if before.columns.rules != after.columns.rules {
        fields.push("columns.rules".to_string());
    }
    if before.git.auto_fetch != after.git.auto_fetch {
        fields.push("git.auto_fetch".to_string());
    }
    if before.git.auto_fetch_minutes != after.git.auto_fetch_minutes {
        fields.push("git.auto_fetch_minutes".to_string());
    }
    if before.git.branch_favorites != after.git.branch_favorites {
        fields.push("git.branch_favorites".to_string());
    }
    if before.git.protected_patterns != after.git.protected_patterns {
        fields.push("git.protected_patterns".to_string());
    }
    if before.tools.pinned != after.tools.pinned {
        fields.push("tools.pinned".to_string());
    }
    if before.tools.hidden != after.tools.hidden {
        fields.push("tools.hidden".to_string());
    }
    if before.tools.order != after.tools.order {
        fields.push("tools.order".to_string());
    }
    if before.tools.recent != after.tools.recent {
        fields.push("tools.recent".to_string());
    }
    if before.tools.recent_applications != after.tools.recent_applications {
        fields.push("tools.recent_applications".to_string());
    }
    if before.palette != after.palette {
        fields.push("palette".to_string());
    }
    if before.updates.auto_update != after.updates.auto_update {
        fields.push("updates.auto_update".to_string());
    }
    if before.updates.channel != after.updates.channel {
        fields.push("updates.channel".to_string());
    }
    if before.updates.download_route != after.updates.download_route {
        fields.push("updates.download_route".to_string());
    }
    if before.updates.last_checked_at_unix_ms != after.updates.last_checked_at_unix_ms {
        fields.push("updates.last_checked_at_unix_ms".to_string());
    }
    fields
}

fn reject_sensitive_fields(value: &Value, root: &str) -> Result<(), CoreError> {
    let mut paths = Vec::new();
    collect_sensitive_paths(value, root, &mut paths);
    if paths.is_empty() {
        Ok(())
    } else {
        paths.sort();
        paths.dedup();
        Err(CoreError::new(
            "settings_sensitive_value_rejected",
            "settings contains sensitive values",
        )
        .with_kind(CoreErrorKind::InvalidInput)
        .with_details(json!({ "fields": paths }))
        .with_recovery("Use Agent profiles or the platform credential store for sensitive values."))
    }
}

fn collect_sensitive_paths(value: &Value, path: &str, paths: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                let child = format!("{path}.{key}");
                if is_sensitive_key(key) || contains_sensitive_url(value) {
                    paths.push(child);
                } else {
                    collect_sensitive_paths(value, &child, paths);
                }
            }
        }
        Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                collect_sensitive_paths(value, &format!("{path}[{index}]"), paths);
            }
        }
        _ => {}
    }
}

fn sanitize_sensitive_map(
    object: &mut Map<String, Value>,
    warnings: &mut Vec<String>,
) -> Map<String, Value> {
    let mut redacted = Vec::new();
    let Value::Object(cleaned) = sanitize_sensitive_object(object, "", &mut redacted) else {
        unreachable!()
    };
    for path in redacted {
        warnings.push(format!("settings_sensitive_value_redacted:{path}"));
    }
    cleaned
}

fn sanitize_sensitive_object(
    object: &mut Map<String, Value>,
    path: &str,
    redacted: &mut Vec<String>,
) -> Value {
    let keys = object.keys().cloned().collect::<Vec<_>>();
    for key in keys {
        let child = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        let Some(mut value) = object.remove(&key) else {
            continue;
        };
        if is_sensitive_key(&key) || contains_sensitive_url(&value) {
            redacted.push(child);
            continue;
        }
        value = sanitize_sensitive_value(&mut value, &child, redacted);
        object.insert(key, value);
    }
    Value::Object(object.clone())
}

fn sanitize_sensitive_value(value: &mut Value, path: &str, redacted: &mut Vec<String>) -> Value {
    match value {
        Value::Object(object) => sanitize_sensitive_object(object, path, redacted),
        Value::Array(values) => {
            for (index, value) in values.iter_mut().enumerate() {
                *value = sanitize_sensitive_value(value, &format!("{path}[{index}]"), redacted);
            }
            Value::Array(values.clone())
        }
        _ => value.clone(),
    }
}

fn contains_sensitive_url(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let Ok(url) = url::Url::parse(text) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https" | "ssh" | "git") {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return true;
    }
    url.query_pairs()
        .any(|(key, value)| is_sensitive_key(&key) && !value.trim().is_empty())
}

fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "token",
        "password",
        "passwd",
        "secret",
        "private_key",
        "private-key",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "credential",
        "passphrase",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

fn normalize_path_rule_key(path: &str) -> String {
    let trimmed = path.trim();
    #[cfg(windows)]
    {
        trimmed.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_string()
    }
}

fn dedupe_stable(values: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    values.retain_mut(|value| {
        *value = value.trim().to_string();
        !value.is_empty() && seen.insert(value.to_ascii_lowercase())
    });
}

fn settings_invalid(path: &str, message: impl Into<String>) -> CoreError {
    CoreError::new("settings_invalid_value", message)
        .with_kind(CoreErrorKind::InvalidInput)
        .with_details(json!({ "field": path }))
        .with_recovery("Use a field and value allowed by the settings capability contract.")
}

fn settings_corrupt(reason: &str) -> CoreError {
    CoreError::new(
        "settings_corrupt",
        format!("settings document is corrupt: {reason}"),
    )
    .with_kind(CoreErrorKind::External)
    .with_recovery("Inspect the settings backup or explicitly reset settings.")
}

fn settings_too_large() -> CoreError {
    CoreError::new(
        "settings_too_large",
        "settings document exceeds supported limits",
    )
    .with_kind(CoreErrorKind::InvalidInput)
    .with_recovery("Reduce column or repository rules and retry.")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDocument {
    pub schema_version: u32,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub saved_at_unix_ms: u64,
    #[serde(default)]
    pub active_workspace_id: String,
    #[serde(default)]
    pub workspaces: Vec<SessionWorkspace>,
    #[serde(default)]
    pub git_client_windows: Vec<GitClientWindowSessionDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionWorkspace {
    pub workspace_id: String,
    pub kind: WorkbenchTabKind,
    #[serde(default)]
    pub project_root: Option<String>,
    #[serde(default)]
    pub active_tab_id: Option<String>,
    #[serde(default)]
    pub tabs: Vec<SessionTabDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionTabDescriptor {
    pub tab_id: String,
    pub kind: WorkbenchTabKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub context: Map<String, Value>,
    #[serde(default)]
    pub state: Map<String, Value>,
}

#[derive(Clone)]
struct LoadedSession {
    document: Option<SessionDocument>,
    found: bool,
    source: &'static str,
    source_schema_version: u32,
    migrated: bool,
    warnings: Vec<String>,
    rotate_backup: bool,
}

impl LoadedSession {
    fn none() -> Self {
        Self {
            document: None,
            found: false,
            source: "none",
            source_schema_version: SESSION_SCHEMA_VERSION,
            migrated: false,
            warnings: Vec::new(),
            rotate_backup: false,
        }
    }
}

#[derive(Clone)]
struct CachedSettingsSession {
    path: PathBuf,
    identity: session::FileIdentity,
    loaded: LoadedSession,
}

static SETTINGS_SESSION_CACHE: OnceLock<Mutex<Vec<CachedSettingsSession>>> = OnceLock::new();

fn settings_session_cache() -> &'static Mutex<Vec<CachedSettingsSession>> {
    SETTINGS_SESSION_CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

fn cache_loaded_session(path: &Path, identity: session::FileIdentity, loaded: &LoadedSession) {
    let mut cache = settings_session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.retain(|entry| entry.path != path);
    cache.push(CachedSettingsSession {
        path: path.to_path_buf(),
        identity,
        loaded: loaded.clone(),
    });
    if cache.len() > MAX_CACHED_SESSIONS {
        let excess = cache.len() - MAX_CACHED_SESSIONS;
        cache.drain(..excess);
    }
}

fn cached_loaded_session(path: &Path, identity: &session::FileIdentity) -> Option<LoadedSession> {
    let cache = settings_session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .iter()
        .find(|entry| entry.path == path && &entry.identity == identity)
        .map(|entry| entry.loaded.clone())
}

fn cache_written_session(path: &Path, document: &SessionDocument) {
    let Some(identity) = session::file_identity(path) else {
        return;
    };
    cache_loaded_session(
        path,
        identity,
        &LoadedSession {
            document: Some(document.clone()),
            found: true,
            source: "primary",
            source_schema_version: SESSION_SCHEMA_VERSION,
            migrated: false,
            warnings: Vec::new(),
            rotate_backup: true,
        },
    );
}

impl SettingsCapability {
    fn session_get(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let include_git = optional_bool(arguments, "include_git_client_windows")?.unwrap_or(true);
        let loaded = self.load_session()?;
        Ok(session_success_data(&loaded, include_git))
    }

    fn session_save(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        let expected_revision = optional_nonempty_string(arguments, "expected_revision")?;
        let session_value = arguments
            .get("session")
            .ok_or_else(|| session_invalid("session", "session is required"))?
            .clone();
        let mut loaded = self.load_session()?;
        let current_revision = loaded
            .document
            .as_ref()
            .map(|document| document.revision.as_str())
            .unwrap_or("rev_none");
        if let Some(expected) = expected_revision.as_deref()
            && expected != current_revision
        {
            return Err(revision_conflict(
                "session_revision_conflict",
                "session revision changed",
                expected,
                current_revision,
            ));
        }
        let parsed = parse_session_value(session_value, true)?;
        let mut document = parsed.document;
        validate_session_schemas(&document)?;
        document.schema_version = SESSION_SCHEMA_VERSION;
        document.active_workspace_id = canonical_active_workspace_id(&document)?;
        normalize_session_active_tabs(&mut document)?;
        let content_changed = loaded
            .document
            .as_ref()
            .is_none_or(|before| !session_content_equal(before, &document));
        if !content_changed {
            // Preserve the canonical on-disk document and its revision. The
            // incoming legacy payload does not carry a revision, so replacing
            // the loaded document here would downgrade it to `rev_legacy` and
            // make every following autosave fail with a false conflict.
            return Ok((session_success_data(&loaded, true), false));
        }
        document.revision = self.next_revision("session");
        document.saved_at_unix_ms = (self.clock)();
        self.write_session(&document, loaded.rotate_backup)?;
        loaded.document = Some(document);
        loaded.found = true;
        loaded.source = "primary";
        loaded.migrated = parsed.migrated;
        loaded.warnings = parsed.warnings;
        Ok((session_success_data(&loaded, true), true))
    }

    fn load_session(&self) -> Result<LoadedSession, CoreError> {
        let path = &self.paths.session;
        let identity = session::file_identity(path);
        if let Some(identity) = identity.as_ref()
            && let Some(loaded) = cached_loaded_session(path, identity)
        {
            return Ok(loaded);
        }
        let backup = backup_path(path);
        if !path.exists() {
            return Ok(LoadedSession::none());
        }
        let primary = read_bounded(path, MAX_SESSION_BYTES, "session_too_large");
        match primary.and_then(|bytes| parse_session_bytes(&bytes, true)) {
            Ok(parsed) => {
                let loaded = LoadedSession {
                    document: Some(parsed.document),
                    found: true,
                    source: "primary",
                    source_schema_version: parsed.source_schema_version,
                    migrated: parsed.migrated,
                    warnings: parsed.warnings,
                    rotate_backup: true,
                };
                if let Some(identity) = identity {
                    cache_loaded_session(path, identity, &loaded);
                }
                Ok(loaded)
            }
            Err(primary_error)
                if !matches!(
                    primary_error.code.as_str(),
                    "session_schema_unsupported" | "session_too_large"
                ) =>
            {
                if backup.exists() {
                    let recovered = read_bounded(&backup, MAX_SESSION_BYTES, "session_too_large")
                        .and_then(|bytes| parse_session_bytes(&bytes, true));
                    if let Ok(parsed) = recovered {
                        let mut warnings = parsed.warnings;
                        warnings.push("session_backup_recovered".to_string());
                        return Ok(LoadedSession {
                            document: Some(parsed.document),
                            found: true,
                            source: "backup",
                            source_schema_version: parsed.source_schema_version,
                            migrated: parsed.migrated,
                            warnings,
                            rotate_backup: false,
                        });
                    }
                }
                Err(primary_error)
            }
            Err(error) => Err(error),
        }
    }

    fn write_session(
        &self,
        document: &SessionDocument,
        rotate_backup: bool,
    ) -> Result<(), CoreError> {
        let value = session_storage_value(document)?;
        let bytes = serde_json::to_vec(&value)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if bytes.len() as u64 > MAX_SESSION_BYTES {
            return Err(session_too_large());
        }
        atomic_write(
            &self.paths.session,
            &bytes,
            rotate_backup,
            "session_write_failed",
        )?;
        cache_written_session(&self.paths.session, document);
        Ok(())
    }
}

struct ParsedSession {
    document: SessionDocument,
    migrated: bool,
    warnings: Vec<String>,
    source_schema_version: u32,
}

fn parse_session_bytes(bytes: &[u8], normalize: bool) -> Result<ParsedSession, CoreError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| session_corrupt("invalid JSON"))?;
    parse_session_value(value, normalize)
}

fn parse_session_value(value: Value, normalize: bool) -> Result<ParsedSession, CoreError> {
    let object = value
        .as_object()
        .ok_or_else(|| session_corrupt("session document must be an object"))?;
    let source_schema_version = object
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| session_corrupt("schema_version is missing"))?
        as u32;
    if source_schema_version > SESSION_SCHEMA_VERSION {
        return Err(CoreError::conflict(
            "session_schema_unsupported",
            "session schema version is newer than this Kite build",
        )
        .with_details(json!({ "schema_version": source_schema_version }))
        .with_recovery("Upgrade Kite; do not overwrite the newer session file."));
    }
    if !(1..=SESSION_SCHEMA_VERSION).contains(&source_schema_version) {
        return Err(session_corrupt("unsupported session schema version"));
    }

    let envelope = object.contains_key("workspaces")
        || object.contains_key("active_workspace_id")
        || object.contains_key("revision");
    if envelope {
        let allowed = [
            "schema_version",
            "revision",
            "saved_at_unix_ms",
            "active_workspace_id",
            "workspaces",
            "git_client_windows",
            "active_tab",
            "tabs",
            "workbench_tabs",
            "active_workbench_tab",
        ];
        for key in object.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(session_invalid(key, "unknown session field"));
            }
        }
        let mut filtered = Map::new();
        for key in [
            "schema_version",
            "revision",
            "saved_at_unix_ms",
            "active_workspace_id",
            "workspaces",
            "git_client_windows",
        ] {
            if let Some(value) = object.get(key) {
                filtered.insert(key.to_string(), value.clone());
            }
        }
        let mut document: SessionDocument = serde_json::from_value(Value::Object(filtered))
            .map_err(|error| session_invalid("session", error.to_string()))?;
        document.schema_version = SESSION_SCHEMA_VERSION;
        if normalize {
            normalize_loaded_session(&mut document)?;
        }
        return Ok(ParsedSession {
            document,
            migrated: false,
            warnings: Vec::new(),
            source_schema_version,
        });
    }

    let legacy: SessionStateDto = serde_json::from_value(Value::Object(object.clone()))
        .map_err(|error| session_invalid("session", error.to_string()))?;
    let (document, warnings) = session_from_legacy(legacy)?;
    Ok(ParsedSession {
        document,
        migrated: true,
        warnings,
        source_schema_version,
    })
}

fn session_from_legacy(
    mut legacy: SessionStateDto,
) -> Result<(SessionDocument, Vec<String>), CoreError> {
    if legacy.tabs.len() > MAX_TABS_PER_WORKSPACE {
        return Err(session_too_large());
    }
    let active_index = usize::try_from(legacy.active_tab).unwrap_or(usize::MAX);
    let mut legacy_tabs = Vec::new();
    for (index, tab) in legacy.tabs.drain(..).enumerate() {
        let directory = tab.current_directory.trim();
        if directory.is_empty() {
            continue;
        }
        legacy_tabs.push(SessionTabDescriptor {
            tab_id: format!("tab-files-{}", index + 1),
            kind: WorkbenchTabKind::Files,
            title: Path::new(directory)
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("Files")
                .to_string(),
            context: Map::from_iter([(
                "project_root".to_string(),
                Value::String(directory.to_string()),
            )]),
            state: Map::from_iter([
                (
                    "schema".to_string(),
                    Value::String("kite.files.tab".to_string()),
                ),
                ("schema_version".to_string(), json!(1)),
                (
                    "current_directory".to_string(),
                    Value::String(directory.to_string()),
                ),
                (
                    "view_mode".to_string(),
                    Value::String(if tab.view_mode == "list" {
                        "list".to_string()
                    } else {
                        "columns".to_string()
                    }),
                ),
                ("show_path_bar".to_string(), json!(tab.show_path_bar)),
            ]),
        });
    }
    let active_tab_id = legacy_tabs
        .get(active_index)
        .or_else(|| legacy_tabs.first())
        .map(|tab| tab.tab_id.clone());
    let files_workspace_id = if legacy.schema_version == 1 {
        "legacy-files".to_string()
    } else {
        "workspace-files".to_string()
    };
    let files_project_root = legacy_tabs
        .first()
        .and_then(|tab| tab.state.get("current_directory"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let mut workspaces = vec![SessionWorkspace {
        workspace_id: files_workspace_id.clone(),
        kind: WorkbenchTabKind::Files,
        project_root: files_project_root,
        active_tab_id,
        tabs: legacy_tabs,
    }];

    for workbench_tab in legacy.workbench_tabs.drain(..) {
        if workbench_tab.kind == WorkbenchTabKind::Files {
            continue;
        }
        let workspace_id = format!("legacy-{}", workbench_tab.kind.stable_id());
        let active_document_id = workbench_tab.active_document_tab;
        let mut active_tab_id = None;
        let tabs = workbench_tab
            .documents
            .into_iter()
            .enumerate()
            .map(|(index, document)| {
                let tab_id = format!("{workspace_id}-tab-{}", index + 1);
                if active_tab_id.is_none()
                    && active_document_id.as_deref() == Some(document.document_id.as_str())
                {
                    active_tab_id = Some(tab_id.clone());
                }
                SessionTabDescriptor {
                    tab_id,
                    kind: WorkbenchTabKind::Documents,
                    title: Path::new(&document.path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(&document.path)
                        .to_string(),
                    context: Map::from_iter([(
                        "project_root".to_string(),
                        Value::String(document.path.clone()),
                    )]),
                    state: Map::from_iter([
                        (
                            "schema".to_string(),
                            Value::String("kite.document.tab".to_string()),
                        ),
                        ("schema_version".to_string(), json!(1)),
                        ("path".to_string(), Value::String(document.path)),
                        (
                            "provider_id".to_string(),
                            Value::String(document.provider_id),
                        ),
                        ("view_state".to_string(), json!(document.view_state)),
                    ]),
                }
            })
            .collect();
        workspaces.push(SessionWorkspace {
            workspace_id,
            kind: workbench_tab.kind,
            project_root: None,
            active_tab_id,
            tabs,
        });
    }

    let mut document = SessionDocument {
        schema_version: SESSION_SCHEMA_VERSION,
        revision: "rev_legacy".to_string(),
        saved_at_unix_ms: 0,
        active_workspace_id: files_workspace_id,
        workspaces,
        git_client_windows: legacy.git_client_windows,
    };
    normalize_session_active_tabs(&mut document)?;
    let mut warnings = vec!["session_legacy_migrated".to_string()];
    if legacy.schema_version == 1 {
        warnings.push("session_v1_migrated_to_legacy_files".to_string());
    }
    Ok((document, warnings))
}

fn normalize_loaded_session(document: &mut SessionDocument) -> Result<(), CoreError> {
    if document.workspaces.len() > MAX_WORKSPACES {
        return Err(session_too_large());
    }
    let mut workspace_ids = BTreeSet::new();
    for workspace in &mut document.workspaces {
        if workspace.workspace_id.trim().is_empty() {
            return Err(session_invalid(
                "workspace_id",
                "workspace_id must not be empty",
            ));
        }
        if !workspace_ids.insert(workspace.workspace_id.clone()) {
            return Err(session_invalid(
                "workspace_id",
                "workspace ids must be unique",
            ));
        }
        if workspace.tabs.len() > MAX_TABS_PER_WORKSPACE {
            return Err(session_too_large());
        }
        let mut tab_ids = BTreeSet::new();
        for tab in &mut workspace.tabs {
            if tab.tab_id.trim().is_empty() {
                return Err(session_invalid("tab_id", "tab_id must not be empty"));
            }
            if !tab_ids.insert(tab.tab_id.clone()) {
                return Err(session_invalid("tab_id", "tab ids must be unique"));
            }
            if tab.title.trim().is_empty() {
                tab.title = tab.kind.default_title().to_string();
            }
        }
    }
    normalize_session_active_tabs(document)
}

fn normalize_session_active_tabs(document: &mut SessionDocument) -> Result<(), CoreError> {
    for workspace in &mut document.workspaces {
        if let Some(active) = workspace.active_tab_id.as_deref()
            && !workspace.tabs.iter().any(|tab| tab.tab_id == active)
        {
            workspace.active_tab_id = workspace.tabs.first().map(|tab| tab.tab_id.clone());
        }
        if workspace.active_tab_id.is_none() {
            workspace.active_tab_id = workspace.tabs.first().map(|tab| tab.tab_id.clone());
        }
    }
    document.active_workspace_id = canonical_active_workspace_id(document)?;
    Ok(())
}

fn canonical_active_workspace_id(document: &SessionDocument) -> Result<String, CoreError> {
    if document.workspaces.is_empty() {
        return Err(session_invalid(
            "workspaces",
            "at least one workspace is required",
        ));
    }
    if document
        .workspaces
        .iter()
        .any(|workspace| workspace.workspace_id == document.active_workspace_id)
    {
        return Ok(document.active_workspace_id.clone());
    }
    if !document.active_workspace_id.trim().is_empty() {
        return Err(session_invalid(
            "active_workspace_id",
            "active_workspace_id does not reference a workspace",
        ));
    }
    Ok(document.workspaces[0].workspace_id.clone())
}

fn validate_session_schemas(document: &SessionDocument) -> Result<(), CoreError> {
    for workspace in &document.workspaces {
        for tab in &workspace.tabs {
            let schema = tab
                .state
                .get("schema")
                .and_then(Value::as_str)
                .ok_or_else(|| session_invalid("state.schema", "state.schema is required"))?;
            let version = tab
                .state
                .get("schema_version")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    session_invalid("state.schema_version", "state.schema_version is required")
                })?;
            if !registered_session_state_schema(schema, version) {
                return Err(CoreError::conflict(
                    "session_state_schema_unsupported",
                    format!("unsupported session state schema {schema}@{version}"),
                )
                .with_details(json!({ "schema": schema, "schema_version": version }))
                .with_recovery("Upgrade Kite or remove the unsupported tab."));
            }
        }
    }
    Ok(())
}

fn registered_session_state_schema(schema: &str, version: u64) -> bool {
    version == 1
        && matches!(
            schema,
            "kite.files.tab"
                | "kite.git.workspace"
                | "kite.documents.workspace"
                | "kite.document.tab"
                | "kite.workbench.tab"
        )
}

fn session_content_equal(left: &SessionDocument, right: &SessionDocument) -> bool {
    left.schema_version == right.schema_version
        && left.active_workspace_id == right.active_workspace_id
        && left.workspaces == right.workspaces
        && left.git_client_windows == right.git_client_windows
}

fn session_success_data(loaded: &LoadedSession, include_git: bool) -> Value {
    let mut warnings = loaded.warnings.clone();
    warnings.sort();
    warnings.dedup();
    let mut session = loaded.document.clone();
    if let Some(session) = session.as_mut()
        && !include_git
    {
        session.git_client_windows.clear();
    }
    json!({
        "found": loaded.found,
        "source": loaded.source,
        "source_schema_version": loaded.source_schema_version,
        "migrated": loaded.migrated,
        "session": session,
        "warnings": warnings,
    })
}

fn session_storage_value(document: &SessionDocument) -> Result<Value, CoreError> {
    validate_session_schemas(document)?;
    let mut value = serde_json::to_value(document)
        .map_err(|error| CoreError::new("serialization", error.to_string()))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| CoreError::new("serialization", "session document is not an object"))?;
    let files = document
        .workspaces
        .iter()
        .find(|workspace| workspace.kind == WorkbenchTabKind::Files);
    let tabs = files
        .map(|workspace| {
            workspace
                .tabs
                .iter()
                .filter_map(|tab| {
                    let current_directory =
                        tab.state.get("current_directory")?.as_str()?.to_string();
                    let view_mode = tab
                        .state
                        .get("view_mode")
                        .and_then(Value::as_str)
                        .unwrap_or("columns")
                        .to_string();
                    let show_path_bar = tab
                        .state
                        .get("show_path_bar")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    Some(SessionTabDto {
                        current_directory,
                        view_mode,
                        show_path_bar,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let active_tab = files
        .and_then(|workspace| {
            let active = workspace.active_tab_id.as_deref()?;
            workspace.tabs.iter().position(|tab| tab.tab_id == active)
        })
        .unwrap_or(0) as u32;
    let mut workbench_tabs = vec![WorkbenchTab::new(WorkbenchTabKind::Files)];
    if let Some(git) = document
        .workspaces
        .iter()
        .find(|workspace| workspace.kind == WorkbenchTabKind::Git)
    {
        workbench_tabs.push(WorkbenchTab::new(git.kind));
    } else {
        workbench_tabs.push(WorkbenchTab::new(WorkbenchTabKind::Git));
    }
    let mut documents = WorkbenchTab::new(WorkbenchTabKind::Documents);
    if let Some(workspace) = document
        .workspaces
        .iter()
        .find(|workspace| workspace.kind == WorkbenchTabKind::Documents)
    {
        documents.documents = workspace
            .tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.state.get("path").and_then(Value::as_str)?;
                let provider_id = tab
                    .state
                    .get("provider_id")
                    .and_then(Value::as_str)
                    .unwrap_or("external");
                Some(crate::workbench::DocumentTab {
                    document_id: tab.tab_id.clone(),
                    path: path.to_string(),
                    provider_id: provider_id.to_string(),
                    view_state: tab
                        .state
                        .get("view_state")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                })
            })
            .collect();
        documents.active_document_tab = workspace.active_tab_id.clone();
    }
    workbench_tabs.push(documents);
    object.insert("active_tab".to_string(), json!(active_tab));
    object.insert(
        "tabs".to_string(),
        serde_json::to_value(tabs)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    object.insert(
        "workbench_tabs".to_string(),
        serde_json::to_value(workbench_tabs)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?,
    );
    object.insert(
        "active_workbench_tab".to_string(),
        json!(WORKBENCH_TAB_FILES),
    );
    Ok(value)
}

fn session_invalid(path: &str, message: impl Into<String>) -> CoreError {
    CoreError::new("session_invalid", message)
        .with_kind(CoreErrorKind::InvalidInput)
        .with_details(json!({ "field": path }))
        .with_recovery("Correct workspace/tab identities, references, or state schema.")
}

fn session_corrupt(reason: &str) -> CoreError {
    CoreError::new(
        "session_corrupt",
        format!("session document is corrupt: {reason}"),
    )
    .with_kind(CoreErrorKind::External)
    .with_recovery("Read the backup or start from a default workspace.")
}

fn session_too_large() -> CoreError {
    CoreError::new(
        "session_too_large",
        "session document exceeds supported limits",
    )
    .with_kind(CoreErrorKind::InvalidInput)
    .with_recovery("Reduce workspace, tab, or state content and retry.")
}

#[derive(Clone, Copy)]
enum RestorePathKind {
    Directory,
    File,
}

struct RestorePathResolution {
    path: Option<PathBuf>,
    repair: Option<Value>,
    fallback_used: bool,
}

impl SettingsCapability {
    fn session_restore(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let mode = optional_string(arguments, "mode")?.unwrap_or_else(|| "repair".to_string());
        if !matches!(mode.as_str(), "strict" | "repair") {
            return Err(navigation_invalid("mode must be strict or repair"));
        }
        let policy = optional_string(arguments, "missing_path_policy")?
            .unwrap_or_else(|| "parent".to_string());
        if !matches!(policy.as_str(), "skip" | "parent" | "fallback" | "fail") {
            return Err(navigation_invalid(
                "missing_path_policy must be skip, parent, fallback, or fail",
            ));
        }
        let strict = mode == "strict";
        let path_replacements = string_map(arguments, "path_replacements")?;
        let include_git = optional_bool(arguments, "include_git_client_windows")?.unwrap_or(true);
        let fallback = restore_fallback_directory(
            optional_nonempty_string(arguments, "fallback_directory")?.as_deref(),
            &self.paths,
        )?;
        let loaded = self.load_session()?;
        let mut warnings = loaded.warnings.clone();
        let mut repairs = Vec::new();
        let mut skipped = Vec::new();
        let source_schema_version = loaded.source_schema_version;
        let found = loaded.found;
        let source = loaded.source;
        let migrated = loaded.migrated;
        let mut fallback_used = false;
        let mut document = loaded.document.clone().unwrap_or_else(|| {
            fallback_used = true;
            default_restore_session(&fallback)
        });

        if !found {
            warnings.push("session_default_workspace".to_string());
        }

        let original_active_workspace = document.active_workspace_id.clone();
        let original_workspaces = std::mem::take(&mut document.workspaces);
        let mut restored_workspaces = Vec::new();
        let mut valid_workspace_indices = Vec::new();
        for (workspace_index, mut workspace) in original_workspaces.into_iter().enumerate() {
            let mut workspace_valid = true;
            if let Some(project_root) = workspace.project_root.clone() {
                let resolution = resolve_restore_path(
                    &project_root,
                    RestorePathKind::Directory,
                    strict,
                    &policy,
                    &path_replacements,
                    &fallback,
                )?;
                if let Some(repair) = resolution.repair.clone() {
                    repairs.push(repair);
                }
                fallback_used |= resolution.fallback_used;
                match resolution.path {
                    Some(path) => workspace.project_root = Some(path_to_string(&path)),
                    None => {
                        workspace_valid = false;
                        skipped.push(json!({
                            "kind": "workspace",
                            "id": workspace.workspace_id,
                            "reason": "project_root_unavailable",
                        }));
                    }
                }
            }

            let original_active_tab = workspace.active_tab_id.clone();
            let original_active_tab_index = original_active_tab
                .as_deref()
                .and_then(|id| workspace.tabs.iter().position(|tab| tab.tab_id == id));
            let original_tabs = std::mem::take(&mut workspace.tabs);
            let original_tab_count = original_tabs.len();
            let mut restored_tabs = Vec::new();
            let mut valid_tab_indices = Vec::new();
            for (tab_index, mut tab) in original_tabs.into_iter().enumerate() {
                let Some(schema) = tab.state.get("schema").and_then(Value::as_str) else {
                    if strict {
                        return Err(session_state_schema_unsupported("", 0));
                    }
                    skipped.push(json!({
                        "kind": "tab",
                        "id": tab.tab_id,
                        "reason": "state_schema_missing",
                    }));
                    warnings.push(format!("session_tab_schema_missing:{}", tab.tab_id));
                    continue;
                };
                let version = tab
                    .state
                    .get("schema_version")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if !registered_session_state_schema(schema, version) {
                    if strict {
                        return Err(session_state_schema_unsupported(schema, version));
                    }
                    skipped.push(json!({
                        "kind": "tab",
                        "id": tab.tab_id,
                        "reason": "state_schema_unsupported",
                    }));
                    warnings.push(format!(
                        "session_tab_state_schema_unsupported:{}:{schema}@{version}",
                        tab.tab_id
                    ));
                    continue;
                }

                let mut tab_valid = true;
                match schema {
                    "kite.files.tab" => {
                        let Some(current_directory) =
                            tab.state.get("current_directory").and_then(Value::as_str)
                        else {
                            skipped.push(json!({
                                "kind": "tab",
                                "id": tab.tab_id,
                                "reason": "current_directory_missing",
                            }));
                            continue;
                        };
                        let resolution = resolve_restore_path(
                            current_directory,
                            RestorePathKind::Directory,
                            strict,
                            &policy,
                            &path_replacements,
                            &fallback,
                        )?;
                        if let Some(repair) = resolution.repair.clone() {
                            repairs.push(repair);
                        }
                        fallback_used |= resolution.fallback_used;
                        match resolution.path {
                            Some(path) => {
                                tab.state.insert(
                                    "current_directory".to_string(),
                                    Value::String(path_to_string(&path)),
                                );
                            }
                            None => tab_valid = false,
                        }
                    }
                    "kite.document.tab" => {
                        let Some(document_path) = tab
                            .state
                            .get("path")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned)
                        else {
                            skipped.push(json!({
                                "kind": "tab",
                                "id": tab.tab_id,
                                "reason": "document_path_missing",
                            }));
                            continue;
                        };
                        let resolution = resolve_restore_path(
                            &document_path,
                            RestorePathKind::File,
                            strict,
                            &policy,
                            &path_replacements,
                            &fallback,
                        )?;
                        if let Some(repair) = resolution.repair.clone() {
                            repairs.push(repair);
                        }
                        fallback_used |= resolution.fallback_used;
                        match resolution.path {
                            Some(path) if path.is_file() => {
                                tab.state.insert(
                                    "path".to_string(),
                                    Value::String(path_to_string(&path)),
                                );
                                if let Some(parent) = path.parent() {
                                    tab.state.insert(
                                        "current_directory".to_string(),
                                        Value::String(path_to_string(parent)),
                                    );
                                }
                                tab.state.insert(
                                    "selected_file".to_string(),
                                    Value::String(path_to_string(&path)),
                                );
                            }
                            Some(path) => {
                                tab.state.insert(
                                    "path".to_string(),
                                    Value::String(document_path.clone()),
                                );
                                tab.state.insert(
                                    "current_directory".to_string(),
                                    Value::String(path_to_string(&path)),
                                );
                                tab.state.insert(
                                    "selected_file".to_string(),
                                    Value::String(document_path.clone()),
                                );
                            }
                            None => tab_valid = false,
                        }
                    }
                    _ => {}
                }

                if tab_valid {
                    valid_tab_indices.push(tab_index);
                    restored_tabs.push(tab);
                } else {
                    skipped.push(json!({
                        "kind": "tab",
                        "id": tab.tab_id,
                        "reason": "path_unavailable",
                    }));
                }
            }

            if restored_tabs.is_empty() && original_tab_count != 0 {
                workspace_valid = false;
            }
            workspace.tabs = restored_tabs;
            workspace.active_tab_id = choose_active_id(
                original_active_tab.as_deref(),
                &valid_tab_indices,
                original_active_tab_index,
                &workspace.tabs,
            );
            if workspace_valid {
                valid_workspace_indices.push(workspace_index);
                restored_workspaces.push(workspace);
            }
        }

        if restored_workspaces.is_empty() {
            fallback_used = true;
            restored_workspaces.push(default_restore_workspace(&fallback));
            warnings.push("session_fallback_workspace".to_string());
        }
        document.workspaces = restored_workspaces;
        document.active_workspace_id = choose_active_workspace_id(
            &original_active_workspace,
            &valid_workspace_indices,
            &document.workspaces,
        );
        document.schema_version = SESSION_SCHEMA_VERSION;
        document.revision = loaded
            .document
            .as_ref()
            .map(|document| document.revision.clone())
            .unwrap_or_else(|| "rev_default".to_string());
        document.saved_at_unix_ms = loaded
            .document
            .as_ref()
            .map(|document| document.saved_at_unix_ms)
            .unwrap_or(0);
        if !include_git {
            document.git_client_windows.clear();
        } else {
            let mut git_windows = Vec::new();
            for mut window in std::mem::take(&mut document.git_client_windows) {
                let resolution = resolve_restore_path(
                    &window.repository_root,
                    RestorePathKind::Directory,
                    strict,
                    &policy,
                    &path_replacements,
                    &fallback,
                )?;
                if let Some(repair) = resolution.repair.clone() {
                    repairs.push(repair);
                }
                fallback_used |= resolution.fallback_used;
                match resolution.path {
                    Some(path) => {
                        window.repository_root = path_to_string(&path);
                        git_windows.push(window);
                    }
                    None => skipped.push(json!({
                        "kind": "git_client_window",
                        "id": window.repository_root,
                        "reason": "repository_root_unavailable",
                    })),
                }
            }
            document.git_client_windows = git_windows;
        }

        warnings.sort();
        warnings.dedup();
        let restore_token = format!(
            "restore_{:x}_{:x}",
            (self.clock)(),
            NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
        );
        Ok(json!({
            "found": found,
            "source": source,
            "source_schema_version": source_schema_version,
            "migrated": migrated,
            "restore_token": restore_token,
            "session": document,
            "repairs": repairs,
            "skipped": skipped,
            "fallback_used": fallback_used,
            "warnings": warnings,
        }))
    }
}

fn restore_fallback_directory(
    requested: Option<&str>,
    paths: &CapabilityPaths,
) -> Result<PathBuf, CoreError> {
    if let Some(requested) = requested {
        let path = PathBuf::from(requested);
        if path.is_dir() {
            return Ok(canonical_path(&path));
        }
    }
    if paths.default_directory.is_dir() {
        return Ok(canonical_path(&paths.default_directory));
    }
    if paths.home.is_dir() {
        return Ok(canonical_path(&paths.home));
    }
    let temp = std::env::temp_dir();
    if temp.is_dir() {
        return Ok(temp);
    }
    Err(CoreError::new(
        "navigation_home_unavailable",
        "no fallback directory is available",
    )
    .with_kind(CoreErrorKind::External)
    .with_recovery("Provide an existing fallback_directory."))
}

fn resolve_restore_path(
    original: &str,
    kind: RestorePathKind,
    strict: bool,
    policy: &str,
    replacements: &BTreeMap<String, String>,
    fallback: &Path,
) -> Result<RestorePathResolution, CoreError> {
    let original = original.trim();
    if original.is_empty() || original.contains('\0') {
        return Err(navigation_invalid("session path is empty or contains NUL"));
    }
    let original_path = PathBuf::from(original);
    let replacement = replacement_candidate(&original_path, replacements);
    let candidate = replacement.as_ref().unwrap_or(&original_path);
    match fs::metadata(candidate) {
        Ok(metadata) => {
            let expected = match kind {
                RestorePathKind::Directory => metadata.is_dir(),
                RestorePathKind::File => metadata.is_file() || metadata.is_dir(),
            };
            if expected {
                return Ok(RestorePathResolution {
                    path: Some(canonical_path(candidate)),
                    repair: replacement.map(|path| {
                        path_repair("path_replacement", original, &path, "replacement_applied")
                    }),
                    fallback_used: false,
                });
            }
            repair_or_skip(
                original,
                original_path.parent(),
                kind,
                strict,
                policy,
                fallback,
                "not_directory",
            )
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(navigation_permission_denied(original))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => repair_or_skip(
            original,
            replacement
                .as_ref()
                .and_then(|path| existing_ancestor(path))
                .or_else(|| existing_ancestor(&original_path)),
            kind,
            strict,
            policy,
            fallback,
            "not_found",
        ),
        Err(error) => Err(CoreError::new(
            "navigation_invalid_path",
            format!("cannot inspect navigation path: {error}"),
        )
        .with_kind(CoreErrorKind::InvalidInput)
        .with_recovery("Check the path and device availability.")),
    }
}

fn repair_or_skip(
    original: &str,
    ancestor: Option<&Path>,
    kind: RestorePathKind,
    strict: bool,
    policy: &str,
    fallback: &Path,
    reason: &str,
) -> Result<RestorePathResolution, CoreError> {
    if strict {
        return Err(CoreError::not_found(
            "navigation_not_found",
            "session path does not exist in strict restore mode",
        )
        .with_details(json!({ "path": original }))
        .with_recovery("Switch to repair mode or restore the path."));
    }
    match policy {
        "skip" => Ok(RestorePathResolution {
            path: None,
            repair: None,
            fallback_used: false,
        }),
        "fail" => Err(
            CoreError::not_found("navigation_not_found", "session path does not exist")
                .with_details(json!({ "path": original }))
                .with_recovery("Provide an existing path or use repair mode."),
        ),
        "fallback" => Ok(RestorePathResolution {
            path: Some(fallback.to_path_buf()),
            repair: Some(path_repair("fallback_path", original, fallback, reason)),
            fallback_used: true,
        }),
        "parent" => {
            if let Some(ancestor) = ancestor.filter(|path| path.is_dir()) {
                let repair_kind = match kind {
                    RestorePathKind::File => "parent_directory",
                    RestorePathKind::Directory => "ancestor_directory",
                };
                Ok(RestorePathResolution {
                    path: Some(canonical_path(ancestor)),
                    repair: Some(path_repair(repair_kind, original, ancestor, reason)),
                    fallback_used: false,
                })
            } else {
                Ok(RestorePathResolution {
                    path: Some(fallback.to_path_buf()),
                    repair: Some(path_repair(
                        "fallback_path",
                        original,
                        fallback,
                        "ancestor_unavailable",
                    )),
                    fallback_used: true,
                })
            }
        }
        _ => unreachable!("missing path policy validated before restore"),
    }
}

fn replacement_candidate(path: &Path, replacements: &BTreeMap<String, String>) -> Option<PathBuf> {
    let mut entries = replacements.iter().collect::<Vec<_>>();
    entries.sort_by_key(|(old, _)| std::cmp::Reverse(Path::new(old).components().count()));
    for (old, new) in entries {
        let old = Path::new(old);
        if path.starts_with(old) {
            let Ok(suffix) = path.strip_prefix(old) else {
                continue;
            };
            let candidate = Path::new(new).join(suffix);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn existing_ancestor(path: &Path) -> Option<&Path> {
    path.parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .find(|candidate| candidate.is_dir())
}

fn path_repair(kind: &str, original: &str, resolved: &Path, reason: &str) -> Value {
    json!({
        "kind": kind,
        "original_path": original,
        "resolved_path": path_to_string(resolved),
        "reason": reason,
    })
}

fn choose_active_id(
    original: Option<&str>,
    valid_indices: &[usize],
    original_index: Option<usize>,
    restored_tabs: &[SessionTabDescriptor],
) -> Option<String> {
    if let Some(original) = original
        && restored_tabs.iter().any(|tab| tab.tab_id == original)
    {
        return Some(original.to_string());
    }
    if let Some(index) = original_index {
        if let Some(neighbor_position) = valid_indices
            .iter()
            .position(|candidate| *candidate >= index)
            && let Some(tab) = restored_tabs.get(neighbor_position)
        {
            return Some(tab.tab_id.clone());
        }
        if let Some(previous_position) = valid_indices
            .iter()
            .rposition(|candidate| *candidate < index)
            && let Some(tab) = restored_tabs.get(previous_position)
        {
            return Some(tab.tab_id.clone());
        }
    }
    restored_tabs.first().map(|tab| tab.tab_id.clone())
}

fn choose_active_workspace_id(
    original: &str,
    _valid_indices: &[usize],
    workspaces: &[SessionWorkspace],
) -> String {
    workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == original)
        .or_else(|| workspaces.first())
        .map(|workspace| workspace.workspace_id.clone())
        .unwrap_or_else(|| "legacy-files".to_string())
}

fn default_restore_session(directory: &Path) -> SessionDocument {
    SessionDocument {
        schema_version: SESSION_SCHEMA_VERSION,
        revision: "rev_default".to_string(),
        saved_at_unix_ms: 0,
        active_workspace_id: "legacy-files".to_string(),
        workspaces: vec![default_restore_workspace(directory)],
        git_client_windows: Vec::new(),
    }
}

fn default_restore_workspace(directory: &Path) -> SessionWorkspace {
    SessionWorkspace {
        workspace_id: "legacy-files".to_string(),
        kind: WorkbenchTabKind::Files,
        project_root: Some(path_to_string(directory)),
        active_tab_id: Some("tab-files-1".to_string()),
        tabs: vec![SessionTabDescriptor {
            tab_id: "tab-files-1".to_string(),
            kind: WorkbenchTabKind::Files,
            title: directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Files")
                .to_string(),
            context: Map::from_iter([(
                "project_root".to_string(),
                Value::String(path_to_string(directory)),
            )]),
            state: Map::from_iter([
                (
                    "schema".to_string(),
                    Value::String("kite.files.tab".to_string()),
                ),
                ("schema_version".to_string(), json!(1)),
                (
                    "current_directory".to_string(),
                    Value::String(path_to_string(directory)),
                ),
                (
                    "view_mode".to_string(),
                    Value::String("columns".to_string()),
                ),
                ("show_path_bar".to_string(), json!(true)),
            ]),
        }],
    }
}

fn session_state_schema_unsupported(schema: &str, version: u64) -> CoreError {
    CoreError::conflict(
        "session_state_schema_unsupported",
        "session state schema is unsupported",
    )
    .with_details(json!({ "schema": schema, "schema_version": version }))
    .with_recovery("Upgrade Kite or switch restore mode to repair.")
}

impl SettingsCapability {
    fn navigation_resolve(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let raw_input = required_string(arguments, "input")?;
        let input = raw_input.trim();
        if input.is_empty() {
            return Err(
                CoreError::new("navigation_empty_input", "navigation input is empty")
                    .with_kind(CoreErrorKind::InvalidInput)
                    .with_recovery("Enter a non-empty path."),
            );
        }
        if input.contains('\0') {
            return Err(navigation_invalid("path contains NUL"));
        }
        let intent =
            optional_string(arguments, "intent")?.unwrap_or_else(|| "path_input".to_string());
        if !matches!(
            intent.as_str(),
            "open" | "path_input" | "back" | "forward" | "up" | "refresh" | "fallback"
        ) {
            return Err(navigation_invalid("unknown navigation intent"));
        }
        let allow_file = optional_bool(arguments, "allow_file")?.unwrap_or(true);
        let must_exist = optional_bool(arguments, "must_exist")?.unwrap_or(true);
        let allow_shell_namespace =
            optional_bool(arguments, "allow_shell_namespace")?.unwrap_or(false);
        let fallback_paths = string_array(arguments, "fallback_paths")?;
        let working_directory = optional_nonempty_string(arguments, "working_directory")?;
        let (candidate, input_kind) =
            self.resolve_navigation_candidate(&raw_input, working_directory.as_deref())?;

        if is_shell_namespace(&candidate) {
            if !allow_shell_namespace {
                return Err(CoreError::new(
                    "navigation_shell_namespace_unsupported",
                    "Windows Shell namespaces require explicit opt-in",
                )
                .with_kind(CoreErrorKind::PreconditionFailed)
                .with_recovery("Use a normal directory or call from a supported platform entry."));
            }
            return Ok(json!({
                "schema_version": 1,
                "valid": true,
                "status": "resolved",
                "input_kind": input_kind,
                "requested": raw_input.trim(),
                "resolved_directory": path_to_string(&candidate),
                "selected_file": null,
                "target_kind": "shell_namespace",
                "shell_namespace": true,
                "history_effect": history_effect(&intent),
                "fallback_used": false,
                "repair": null,
                "recovery": null,
            }));
        }

        if !must_exist {
            return Ok(navigation_success(
                &input_kind,
                &raw_input,
                &candidate,
                NavigationOutcome {
                    selected_file: None,
                    target_kind: "directory",
                    fallback_used: false,
                    history_effect: history_effect(&intent),
                    repair: None,
                },
            ));
        }

        match fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_dir() => Ok(navigation_success(
                &input_kind,
                &raw_input,
                &candidate,
                NavigationOutcome {
                    selected_file: None,
                    target_kind: "directory",
                    fallback_used: false,
                    history_effect: history_effect(&intent),
                    repair: None,
                },
            )),
            Ok(metadata) if metadata.is_file() && allow_file => Ok(navigation_success(
                &input_kind,
                &raw_input,
                candidate.parent().unwrap_or(&candidate),
                NavigationOutcome {
                    selected_file: Some(candidate.as_path()),
                    target_kind: "file",
                    fallback_used: false,
                    history_effect: history_effect(&intent),
                    repair: Some(path_repair(
                        "parent_directory",
                        &raw_input,
                        candidate.parent().unwrap_or(&candidate),
                        "file_target",
                    )),
                },
            )),
            Ok(_) if !allow_file => Err(CoreError::new(
                "navigation_not_directory",
                "navigation target is not a directory",
            )
            .with_kind(CoreErrorKind::InvalidInput)
            .with_details(json!({ "requested": raw_input.trim() }))
            .with_recovery("Select a directory or allow a file target.")),
            Ok(_) => Err(navigation_not_found(&raw_input)),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(navigation_permission_denied(&raw_input))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                for fallback in fallback_paths {
                    let (fallback_path, _) =
                        self.resolve_navigation_candidate(&fallback, working_directory.as_deref())?;
                    if fallback_path.is_dir() {
                        return Ok(navigation_success(
                            &input_kind,
                            &raw_input,
                            &canonical_path(&fallback_path),
                            NavigationOutcome {
                                selected_file: None,
                                target_kind: "directory",
                                fallback_used: true,
                                history_effect: history_effect(&intent),
                                repair: Some(path_repair(
                                    "fallback_path",
                                    &raw_input,
                                    &fallback_path,
                                    "requested_path_not_found",
                                )),
                            },
                        ));
                    }
                }
                Err(navigation_not_found(&raw_input))
            }
            Err(error) => Err(CoreError::new(
                "navigation_invalid_path",
                format!("cannot inspect navigation path: {error}"),
            )
            .with_kind(CoreErrorKind::InvalidInput)
            .with_recovery("Check the path and device availability.")),
        }
    }

    fn resolve_navigation_candidate(
        &self,
        input: &str,
        working_directory: Option<&str>,
    ) -> Result<(PathBuf, String), CoreError> {
        let raw = input.trim();
        let raw = if raw.len() >= 2 {
            let first = raw.as_bytes()[0];
            let last = raw.as_bytes()[raw.len() - 1];
            if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
                &raw[1..raw.len() - 1]
            } else {
                raw
            }
        } else {
            raw
        };
        if raw.is_empty() {
            return Err(
                CoreError::new("navigation_empty_input", "navigation input is empty")
                    .with_kind(CoreErrorKind::InvalidInput)
                    .with_recovery("Enter a non-empty path."),
            );
        }

        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            return Ok((
                lexical_normalize(&self.paths.home.join(rest)),
                "home".to_string(),
            ));
        }
        if raw == "~" {
            if self.paths.home.is_dir() {
                return Ok((canonical_path(&self.paths.home), "home".to_string()));
            }
            return Err(navigation_home_unavailable());
        }

        #[cfg(windows)]
        if raw.starts_with("::") || raw.to_ascii_lowercase().starts_with("shell:") {
            if working_directory.is_none() {
                return Ok((PathBuf::from(raw), "shell_namespace".to_string()));
            }
            return Ok((PathBuf::from(raw), "shell_namespace".to_string()));
        }

        #[cfg(windows)]
        if raw == "/" || (raw.starts_with('/') && !raw.starts_with("//")) {
            let base = working_directory
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .ok_or_else(navigation_working_directory_required)?;
            if !base.is_absolute() {
                return Err(navigation_working_directory_required());
            }
            let root = windows_drive_root(&base)
                .ok_or_else(|| navigation_invalid("missing drive root"))?;
            return Ok((
                lexical_normalize(&root.join(raw.trim_start_matches('/'))),
                "absolute".to_string(),
            ));
        }

        let path = PathBuf::from(raw);
        if path.is_absolute() {
            return Ok((lexical_normalize(&path), "absolute".to_string()));
        }
        let working_directory = working_directory
            .map(PathBuf::from)
            .ok_or_else(navigation_working_directory_required)?;
        if !working_directory.is_absolute() {
            return Err(navigation_working_directory_required());
        }
        Ok((
            lexical_normalize(&working_directory.join(path)),
            "relative".to_string(),
        ))
    }
}

struct NavigationOutcome<'a> {
    selected_file: Option<&'a Path>,
    target_kind: &'a str,
    fallback_used: bool,
    history_effect: &'a str,
    repair: Option<Value>,
}

fn navigation_success(
    input_kind: &str,
    requested: &str,
    directory: &Path,
    outcome: NavigationOutcome<'_>,
) -> Value {
    json!({
        "schema_version": 1,
        "valid": true,
        "status": "resolved",
        "input_kind": input_kind,
        "requested": requested.trim(),
        "resolved_directory": path_to_string(&canonical_path(directory)),
        "selected_file": outcome.selected_file.map(path_to_string),
        "target_kind": outcome.target_kind,
        "shell_namespace": false,
        "history_effect": outcome.history_effect,
        "fallback_used": outcome.fallback_used,
        "repair": outcome.repair,
        "recovery": null,
    })
}

fn history_effect(intent: &str) -> &'static str {
    match intent {
        "back" | "forward" => "replace",
        "refresh" => "none",
        _ => "push",
    }
}

fn is_shell_namespace(path: &Path) -> bool {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        text.starts_with("::") || text.to_ascii_lowercase().starts_with("shell:")
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(windows)]
fn windows_drive_root(path: &Path) -> Option<PathBuf> {
    path.components().find_map(|component| match component {
        Component::Prefix(prefix) => Some(PathBuf::from(prefix.as_os_str())),
        _ => None,
    })
}

fn navigation_not_found(requested: &str) -> CoreError {
    CoreError::not_found("navigation_not_found", "navigation path does not exist")
        .with_details(json!({ "requested": requested.trim() }))
        .with_recovery("Provide an existing fallback path or select another directory.")
}

fn navigation_invalid(message: impl Into<String>) -> CoreError {
    CoreError::new("navigation_invalid_path", message)
        .with_kind(CoreErrorKind::InvalidInput)
        .with_recovery("Correct the path and platform-specific segments.")
}

fn navigation_working_directory_required() -> CoreError {
    CoreError::new(
        "navigation_working_directory_required",
        "an absolute working directory is required",
    )
    .with_kind(CoreErrorKind::InvalidInput)
    .with_recovery("Provide an absolute working_directory for a relative path.")
}

fn navigation_home_unavailable() -> CoreError {
    CoreError::new(
        "navigation_home_unavailable",
        "the current user home directory is unavailable",
    )
    .with_kind(CoreErrorKind::External)
    .retryable(true)
    .with_recovery("Use an absolute path.")
}

fn navigation_permission_denied(path: &str) -> CoreError {
    CoreError::forbidden(
        "navigation_permission_denied",
        "access to the navigation path was denied",
    )
    .with_details(json!({ "path": path }))
    .with_recovery("Grant access or select another directory.")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowGeometry {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    pub fullscreen: bool,
    pub display_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowStateEntry {
    pub window_key: String,
    #[serde(default = "default_main_surface")]
    pub surface: String,
    pub geometry: WindowGeometry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowStateDocument {
    pub schema_version: u32,
    pub revision: String,
    pub updated_at_unix_ms: u64,
    pub windows: BTreeMap<String, WindowStateEntry>,
}

impl Default for WindowStateDocument {
    fn default() -> Self {
        Self {
            schema_version: WINDOW_STATE_SCHEMA_VERSION,
            revision: "rev_default".to_string(),
            updated_at_unix_ms: 0,
            windows: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct DisplayBounds {
    x: i64,
    y: i64,
    width: u32,
    height: u32,
}

struct WindowSurfaceDefaults {
    width: u32,
    height: u32,
    min_width: u32,
    min_height: u32,
}

impl SettingsCapability {
    fn window_state_get(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let window_key = required_string(arguments, "window_key")?;
        if window_key.trim().is_empty() || window_key.contains('\0') {
            return Err(window_state_invalid("window_key is invalid"));
        }
        let requested_surface =
            optional_nonempty_string(arguments, "surface")?.unwrap_or_else(default_main_surface);
        validate_surface(&requested_surface)?;
        let display_bounds = optional_display_bounds(arguments.get("display_bounds"))?;
        let loaded = self.load_window_state()?;
        let found = loaded.document.windows.contains_key(window_key.trim());
        let mut entry = loaded
            .document
            .windows
            .get(window_key.trim())
            .cloned()
            .unwrap_or_else(|| default_window_entry(window_key.trim(), &requested_surface));
        let fallback_default = !found;
        let (geometry, offscreen, size_clamped) =
            normalize_window_geometry(&entry.surface, entry.geometry, display_bounds);
        entry.geometry = geometry;
        Ok(json!({
            "found": found,
            "window_key": window_key.trim(),
            "revision": loaded.document.revision,
            "state": entry,
            "recovered": {
                "offscreen": offscreen,
                "size_clamped": size_clamped,
                "fallback_default": fallback_default,
            },
            "source": loaded.source,
            "warnings": loaded.warnings,
        }))
    }

    fn window_state_update(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<(Value, bool), CoreError> {
        let expected_revision = optional_nonempty_string(arguments, "expected_revision")?;
        let state = arguments
            .get("state")
            .ok_or_else(|| window_state_invalid("state is required"))?;
        let mut entry: WindowStateEntry = serde_json::from_value(state.clone())
            .map_err(|error| window_state_invalid(error.to_string()))?;
        if entry.window_key.trim().is_empty() || entry.window_key.contains('\0') {
            return Err(window_state_invalid("window_key is invalid"));
        }
        validate_surface(&entry.surface)?;
        let (geometry, _, _) = normalize_window_geometry(&entry.surface, entry.geometry, None);
        entry.geometry = geometry;
        let mut loaded = self.load_window_state()?;
        if let Some(expected) = expected_revision.as_deref()
            && expected != loaded.document.revision
        {
            return Err(revision_conflict(
                "window_state_revision_conflict",
                "window state revision changed",
                expected,
                &loaded.document.revision,
            ));
        }
        if loaded.document.windows.len() >= MAX_WINDOWS
            && !loaded
                .document
                .windows
                .contains_key(entry.window_key.trim())
        {
            return Err(
                CoreError::new("window_state_invalid", "too many window keys")
                    .with_kind(CoreErrorKind::InvalidInput)
                    .with_recovery("Remove stale window entries before adding another key."),
            );
        }
        let previous = loaded
            .document
            .windows
            .get(entry.window_key.trim())
            .cloned();
        let changed = previous.as_ref() != Some(&entry);
        let recovered = json!({
            "offscreen": false,
            "size_clamped": previous.as_ref().is_some_and(|previous| {
                previous.geometry.width != entry.geometry.width
                    || previous.geometry.height != entry.geometry.height
            }),
            "fallback_default": previous.is_none(),
        });
        if changed {
            entry.window_key = entry.window_key.trim().to_string();
            loaded
                .document
                .windows
                .insert(entry.window_key.clone(), entry.clone());
            loaded.document.revision = self.next_revision("window");
            loaded.document.updated_at_unix_ms = (self.clock)();
            self.write_window_state(&loaded.document, loaded.rotate_backup)?;
        }
        Ok((
            json!({
                "found": true,
                "window_key": entry.window_key,
                "revision": loaded.document.revision,
                "state": entry,
                "recovered": recovered,
                "source": if changed { "primary" } else { loaded.source },
                "warnings": loaded.warnings,
            }),
            changed,
        ))
    }

    fn load_window_state(&self) -> Result<LoadedWindowState, CoreError> {
        let path = &self.paths.window_state;
        let backup = backup_path(path);
        if !path.exists() {
            return Ok(LoadedWindowState {
                document: WindowStateDocument::default(),
                source: "default",
                warnings: Vec::new(),
                rotate_backup: false,
            });
        }
        match read_bounded(path, MAX_WINDOW_STATE_BYTES, "window_state_invalid")
            .and_then(|bytes| parse_window_state(&bytes))
        {
            Ok(document) => Ok(LoadedWindowState {
                document,
                source: "primary",
                warnings: Vec::new(),
                rotate_backup: true,
            }),
            Err(primary_error) => {
                if backup.exists()
                    && let Ok(document) =
                        read_bounded(&backup, MAX_WINDOW_STATE_BYTES, "window_state_invalid")
                            .and_then(|bytes| parse_window_state(&bytes))
                {
                    return Ok(LoadedWindowState {
                        document,
                        source: "backup",
                        warnings: vec!["window_state_backup_recovered".to_string()],
                        rotate_backup: false,
                    });
                }
                Err(primary_error)
            }
        }
    }

    fn write_window_state(
        &self,
        document: &WindowStateDocument,
        rotate_backup: bool,
    ) -> Result<(), CoreError> {
        let bytes = serde_json::to_vec_pretty(document)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if bytes.len() as u64 > MAX_WINDOW_STATE_BYTES {
            return Err(
                CoreError::new("window_state_invalid", "window state is too large")
                    .with_kind(CoreErrorKind::InvalidInput)
                    .with_recovery("Remove stale window keys and retry."),
            );
        }
        atomic_write(
            &self.paths.window_state,
            &bytes,
            rotate_backup,
            "window_state_write_failed",
        )
    }
}

struct LoadedWindowState {
    document: WindowStateDocument,
    source: &'static str,
    warnings: Vec<String>,
    rotate_backup: bool,
}

fn parse_window_state(bytes: &[u8]) -> Result<WindowStateDocument, CoreError> {
    let mut document: WindowStateDocument = serde_json::from_slice(bytes)
        .map_err(|error| window_state_invalid(format!("invalid window-state JSON: {error}")))?;
    if document.schema_version > WINDOW_STATE_SCHEMA_VERSION {
        return Err(CoreError::conflict(
            "window_state_invalid",
            "window state schema is newer than this Kite build",
        )
        .with_details(json!({ "schema_version": document.schema_version })));
    }
    document.schema_version = WINDOW_STATE_SCHEMA_VERSION;
    if document.revision.trim().is_empty() {
        document.revision = "rev_default".to_string();
    }
    if document.windows.len() > MAX_WINDOWS {
        return Err(window_state_invalid("too many window keys"));
    }
    for (key, entry) in &mut document.windows {
        if key.trim().is_empty() || entry.window_key != *key {
            return Err(window_state_invalid("window key mismatch"));
        }
        validate_surface(&entry.surface)?;
        entry.geometry = normalize_window_geometry(&entry.surface, entry.geometry.clone(), None).0;
    }
    Ok(document)
}

fn optional_display_bounds(value: Option<&Value>) -> Result<Option<DisplayBounds>, CoreError> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let object = value
        .as_object()
        .ok_or_else(|| window_state_invalid("display_bounds must be an object"))?;
    let numeric = |key: &str| -> Result<i64, CoreError> {
        object
            .get(key)
            .and_then(Value::as_i64)
            .ok_or_else(|| window_state_invalid(format!("display_bounds.{key} is invalid")))
    };
    let width = numeric("width")?;
    let height = numeric("height")?;
    if width <= 0 || height <= 0 {
        return Err(window_state_invalid(
            "display_bounds dimensions must be positive",
        ));
    }
    Ok(Some(DisplayBounds {
        x: numeric("x")?,
        y: numeric("y")?,
        width: width as u32,
        height: height as u32,
    }))
}

fn normalize_window_geometry(
    surface: &str,
    mut geometry: WindowGeometry,
    display_bounds: Option<DisplayBounds>,
) -> (WindowGeometry, bool, bool) {
    let defaults = surface_defaults(surface);
    let original_width = geometry.width;
    let original_height = geometry.height;
    geometry.width = geometry.width.clamp(defaults.min_width, 3840);
    geometry.height = geometry.height.clamp(defaults.min_height, 2160);
    let mut offscreen = false;
    if let Some(display) = display_bounds {
        geometry.width = geometry.width.min(display.width.max(defaults.min_width));
        geometry.height = geometry.height.min(display.height.max(defaults.min_height));
        let min_x = display.x - i64::from(geometry.width) + MIN_VISIBLE_WINDOW_PIXELS;
        let max_x = display.x + i64::from(display.width) - MIN_VISIBLE_WINDOW_PIXELS;
        let min_y = display.y - i64::from(geometry.height) + MIN_VISIBLE_WINDOW_PIXELS;
        let max_y = display.y + i64::from(display.height) - MIN_VISIBLE_WINDOW_PIXELS;
        let clamped_x = geometry.x.clamp(min_x, max_x.max(min_x));
        let clamped_y = geometry.y.clamp(min_y, max_y.max(min_y));
        offscreen = clamped_x != geometry.x || clamped_y != geometry.y;
        geometry.x = clamped_x;
        geometry.y = clamped_y;
    }
    let size_clamped = original_width != geometry.width || original_height != geometry.height;
    (geometry, offscreen, size_clamped)
}

fn default_window_entry(window_key: &str, surface: &str) -> WindowStateEntry {
    let defaults = surface_defaults(surface);
    WindowStateEntry {
        window_key: window_key.to_string(),
        surface: surface.to_string(),
        geometry: WindowGeometry {
            x: 100,
            y: 100,
            width: defaults.width,
            height: defaults.height,
            maximized: false,
            fullscreen: false,
            display_id: None,
        },
    }
}

fn surface_defaults(surface: &str) -> WindowSurfaceDefaults {
    match surface {
        "main" => WindowSurfaceDefaults {
            width: 1240,
            height: 800,
            min_width: 720,
            min_height: 480,
        },
        "git_workspace" => WindowSurfaceDefaults {
            width: 1280,
            height: 820,
            min_width: 760,
            min_height: 520,
        },
        "document" | "preview" => WindowSurfaceDefaults {
            width: 980,
            height: 760,
            min_width: 640,
            min_height: 480,
        },
        "agent" => WindowSurfaceDefaults {
            width: 420,
            height: 720,
            min_width: 320,
            min_height: 480,
        },
        "search" => WindowSurfaceDefaults {
            width: 880,
            height: 640,
            min_width: 640,
            min_height: 420,
        },
        _ => WindowSurfaceDefaults {
            width: 800,
            height: 600,
            min_width: 400,
            min_height: 300,
        },
    }
}

fn validate_surface(surface: &str) -> Result<(), CoreError> {
    if matches!(
        surface,
        "main" | "git_workspace" | "document" | "agent" | "preview" | "search" | "other"
    ) {
        Ok(())
    } else {
        Err(window_state_invalid("unknown window surface"))
    }
}

fn default_main_surface() -> String {
    "main".to_string()
}

fn window_state_invalid(message: impl Into<String>) -> CoreError {
    CoreError::new("window_state_invalid", message)
        .with_kind(CoreErrorKind::InvalidInput)
        .with_recovery("Use a valid surface, geometry, and stable window key.")
}

fn optional_bool(arguments: &Map<String, Value>, key: &str) -> Result<Option<bool>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| CoreError::invalid_args(format!("{key} must be a boolean"))),
    }
}

fn optional_string(arguments: &Map<String, Value>, key: &str) -> Result<Option<String>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|value| Some(value.to_string()))
            .ok_or_else(|| CoreError::invalid_args(format!("{key} must be a string"))),
    }
}

fn optional_nonempty_string(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, CoreError> {
    let value = optional_string(arguments, key)?;
    Ok(value.filter(|value| !value.trim().is_empty()))
}

fn required_string(arguments: &Map<String, Value>, key: &str) -> Result<String, CoreError> {
    optional_string(arguments, key)?
        .ok_or_else(|| CoreError::invalid_args(format!("{key} is required")))
}

fn string_array(arguments: &Map<String, Value>, key: &str) -> Result<Vec<String>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| CoreError::invalid_args(format!("{key} must contain strings")))
            })
            .collect(),
        Some(_) => Err(CoreError::invalid_args(format!("{key} must be an array"))),
    }
}

fn string_map(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<BTreeMap<String, String>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(values)) => values
            .iter()
            .map(|(name, value)| {
                value
                    .as_str()
                    .map(|value| (name.clone(), value.to_string()))
                    .ok_or_else(|| {
                        CoreError::invalid_args(format!("{key}.{name} must be a string"))
                    })
            })
            .collect(),
        Some(_) => Err(CoreError::invalid_args(format!("{key} must be an object"))),
    }
}

fn revision_conflict(code: &str, message: &str, expected: &str, current: &str) -> CoreError {
    CoreError::conflict(code, message)
        .with_details(json!({
            "expected_revision": expected,
            "current_revision": current,
        }))
        .with_recovery("Read the current document again and retry with its revision.")
}

fn read_bounded(path: &Path, max_bytes: u64, code: &str) -> Result<Vec<u8>, CoreError> {
    let metadata = fs::metadata(path).map_err(|error| {
        CoreError::new(code, format!("cannot read {}: {error}", path.display()))
            .with_kind(CoreErrorKind::External)
    })?;
    if !metadata.is_file() {
        return Err(
            CoreError::new(code, "document path is not a file").with_kind(CoreErrorKind::External)
        );
    }
    if metadata.len() > max_bytes {
        return Err(CoreError::new(code, "document exceeds supported size")
            .with_kind(CoreErrorKind::InvalidInput)
            .with_details(json!({
                "max_bytes": max_bytes,
                "actual_bytes": metadata.len(),
            }))
            .with_recovery("Reduce the document size and retry."));
    }
    fs::read(path).map_err(|error| {
        CoreError::new(code, format!("cannot read {}: {error}", path.display()))
            .with_kind(CoreErrorKind::External)
    })
}

fn atomic_write(
    path: &Path,
    bytes: &[u8],
    rotate_backup: bool,
    error_code: &str,
) -> Result<(), CoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| CoreError::new(error_code, "document path has no parent"))?;
    fs::create_dir_all(parent).map_err(|error| {
        CoreError::new(
            error_code,
            format!("cannot create document directory: {error}"),
        )
        .with_kind(CoreErrorKind::External)
        .retryable(true)
    })?;
    let temporary = path.with_extension("json.tmp");
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| {
                CoreError::new(
                    error_code,
                    format!("cannot create temporary document: {error}"),
                )
                .with_kind(CoreErrorKind::External)
                .retryable(true)
            })?;
        file.write_all(bytes).map_err(|error| {
            CoreError::new(
                error_code,
                format!("cannot write temporary document: {error}"),
            )
            .with_kind(CoreErrorKind::External)
            .retryable(true)
        })?;
        file.sync_all().map_err(|error| {
            CoreError::new(
                error_code,
                format!("cannot sync temporary document: {error}"),
            )
            .with_kind(CoreErrorKind::External)
            .retryable(true)
        })?;
    }

    let backup = backup_path(path);
    if rotate_backup && path.exists() {
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        fs::rename(path, &backup).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            CoreError::new(
                error_code,
                format!("cannot rotate document backup: {error}"),
            )
            .with_kind(CoreErrorKind::External)
            .retryable(true)
        })?;
    } else if path.exists() {
        fs::remove_file(path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            CoreError::new(error_code, format!("cannot replace document: {error}"))
                .with_kind(CoreErrorKind::External)
                .retryable(true)
        })?;
    }

    if let Err(error) = fs::rename(&temporary, path) {
        if rotate_backup && backup.exists() && !path.exists() {
            let _ = fs::rename(&backup, path);
        }
        let _ = fs::remove_file(&temporary);
        return Err(
            CoreError::new(error_code, format!("cannot publish document: {error}"))
                .with_kind(CoreErrorKind::External)
                .retryable(true),
        );
    }
    Ok(())
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => output.push(prefix.as_os_str()),
            Component::RootDir => output.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    output.push(component.as_os_str());
                }
            }
            Component::Normal(value) => output.push(value),
        }
    }
    if output.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        output
    }
}

fn canonical_path(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
