use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use atomicwrites::{AllowOverwrite, AtomicFile};
use serde::{Deserialize, Serialize};

use crate::fs::SortSpec;
use crate::tool_registry::ToolPolicy;

const UI_PREFERENCES_SCHEMA_VERSION: u32 = 1;
const MAX_UI_PREFERENCES_BYTES: u64 = 64 * 1024;
const MAX_COLUMN_RULES: usize = 512;
const MAX_PALETTE_RECENT_PATHS: usize = 32;
const MAX_PALETTE_RECENT_COMMANDS: usize = 12;
const MAX_PALETTE_SEARCH_MAPPINGS: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteSearchMapping {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteHistory {
    #[serde(default)]
    pub recent_paths: Vec<String>,
    #[serde(default)]
    pub recent_commands: Vec<String>,
    #[serde(default)]
    pub search_mappings: Vec<PaletteSearchMapping>,
}

impl PaletteHistory {
    /// Records a local file or directory, keeping the newest unique entries first.
    pub fn record_path(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            return;
        }
        let key = palette_path_key(path);
        self.recent_paths
            .retain(|item| palette_path_key(item) != key);
        self.recent_paths.insert(0, path.to_string());
        self.recent_paths.truncate(MAX_PALETTE_RECENT_PATHS);
    }

    /// Records a command-palette entry so the next palette opens put it first.
    pub fn record_command(&mut self, command_id: &str) {
        let command_id = command_id.trim();
        if command_id.is_empty() {
            return;
        }
        self.recent_commands
            .retain(|item| !item.eq_ignore_ascii_case(command_id));
        self.recent_commands.insert(0, command_id.to_string());
        self.recent_commands.truncate(MAX_PALETTE_RECENT_COMMANDS);
    }

    /// Remembers the path chosen for a palette query. Repeating the same query surfaces
    /// that mapping first, even when the path text itself does not contain the query.
    pub fn record_search_mapping(&mut self, query: &str, path: &str) {
        let query = query.trim();
        let path = path.trim();
        if query.is_empty() || path.is_empty() || query.starts_with('>') {
            return;
        }
        let query_key = query.to_lowercase();
        self.search_mappings
            .retain(|mapping| mapping.query.to_lowercase() != query_key);
        self.search_mappings.insert(
            0,
            PaletteSearchMapping {
                query: query.to_string(),
                path: path.to_string(),
            },
        );
        self.search_mappings.truncate(MAX_PALETTE_SEARCH_MAPPINGS);
    }

    pub fn normalize(&mut self) {
        dedupe_palette_paths(&mut self.recent_paths, MAX_PALETTE_RECENT_PATHS);
        dedupe_palette_values(&mut self.recent_commands, MAX_PALETTE_RECENT_COMMANDS);

        let mut normalized = Vec::new();
        for mapping in &self.search_mappings {
            let query = mapping.query.trim();
            let path = mapping.path.trim();
            if query.is_empty()
                || path.is_empty()
                || query.starts_with('>')
                || normalized.iter().any(|existing: &PaletteSearchMapping| {
                    existing.query.to_lowercase() == query.to_lowercase()
                })
            {
                continue;
            }
            normalized.push(PaletteSearchMapping {
                query: query.to_string(),
                path: path.to_string(),
            });
            if normalized.len() == MAX_PALETTE_SEARCH_MAPPINGS {
                break;
            }
        }
        self.search_mappings = normalized;
    }
}

fn palette_path_key(path: &str) -> String {
    let path = path.trim();
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

fn dedupe_palette_paths(values: &mut Vec<String>, limit: usize) {
    let mut seen = BTreeSet::new();
    values.retain(|value| {
        let trimmed = value.trim();
        !trimmed.is_empty() && seen.insert(palette_path_key(trimmed))
    });
    for value in values.iter_mut() {
        *value = value.trim().to_string();
    }
    values.truncate(limit);
}

fn dedupe_palette_values(values: &mut Vec<String>, limit: usize) {
    let mut seen = BTreeSet::new();
    values.retain(|value| {
        let trimmed = value.trim().to_lowercase();
        !trimmed.is_empty() && seen.insert(trimmed)
    });
    for value in values.iter_mut() {
        *value = value.trim().to_string();
    }
    values.truncate(limit);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitRepositoryPreferences {
    pub favorites: BTreeSet<String>,
    pub protected_patterns: BTreeSet<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppearancePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiPreferences {
    pub restore_session: bool,
    pub appearance: AppearancePreference,
    pub sidebar_visible: bool,
    pub preview_visible: bool,
    pub column_details_visible: bool,
    pub date_column_visible: bool,
    pub kind_column_visible: bool,
    pub size_column_visible: bool,
    pub column_width: u16,
    pub git_auto_fetch: bool,
    pub git_auto_fetch_minutes: u32,
    pub default_column_rule: ColumnViewRule,
    pub column_rules: BTreeMap<String, ColumnViewRule>,
    pub git_branch_favorites: BTreeMap<String, BTreeSet<String>>,
    pub git_protected_patterns: BTreeMap<String, BTreeSet<String>>,
    pub tool_policy: ToolPolicy,
    pub palette_history: PaletteHistory,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            restore_session: true,
            appearance: AppearancePreference::System,
            sidebar_visible: true,
            preview_visible: true,
            column_details_visible: false,
            date_column_visible: true,
            kind_column_visible: true,
            size_column_visible: true,
            column_width: 320,
            git_auto_fetch: false,
            git_auto_fetch_minutes: 15,
            default_column_rule: ColumnViewRule::default(),
            column_rules: BTreeMap::new(),
            git_branch_favorites: BTreeMap::new(),
            git_protected_patterns: BTreeMap::new(),
            tool_policy: ToolPolicy::default(),
            palette_history: PaletteHistory::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnGroupPreference {
    #[default]
    None,
    Kind,
    Extension,
    Modified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnViewRule {
    #[serde(default)]
    pub sort: SortSpec,
    #[serde(default)]
    pub group: ColumnGroupPreference,
    #[serde(default)]
    pub collapsed_groups: BTreeSet<String>,
}

impl UiPreferences {
    pub fn column_view_rule(&self, path: &Path) -> ColumnViewRule {
        self.column_rules
            .get(&column_rule_key(path))
            .cloned()
            .unwrap_or_else(|| {
                let mut rule = self.default_column_rule.clone();
                rule.collapsed_groups.clear();
                rule
            })
    }
}

#[derive(Serialize, Deserialize)]
struct UiPreferencesFile {
    schema_version: u32,
    #[serde(default = "default_true")]
    restore_session: bool,
    #[serde(default)]
    appearance: AppearancePreference,
    #[serde(default = "default_true")]
    sidebar_visible: bool,
    #[serde(default = "default_true")]
    preview_visible: bool,
    #[serde(default)]
    column_details_visible: bool,
    #[serde(default = "default_true")]
    date_column_visible: bool,
    #[serde(default = "default_true")]
    kind_column_visible: bool,
    #[serde(default = "default_true")]
    size_column_visible: bool,
    #[serde(default = "default_column_width")]
    column_width: u16,
    #[serde(default)]
    git_auto_fetch: bool,
    #[serde(default = "default_git_auto_fetch_minutes")]
    git_auto_fetch_minutes: u32,
    #[serde(default)]
    default_column_rule: ColumnViewRule,
    #[serde(default)]
    column_rules: BTreeMap<String, ColumnViewRule>,
    #[serde(default)]
    git_branch_favorites: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    git_protected_patterns: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    tool_policy: ToolPolicy,
    #[serde(default)]
    palette_history: PaletteHistory,
}

pub fn load_ui_preferences() -> UiPreferences {
    ui_preferences_path()
        .and_then(|path| load_ui_preferences_at(&path))
        .unwrap_or_default()
}

pub fn save_ui_preferences(preferences: UiPreferences) -> Result<(), String> {
    let path = ui_preferences_path().ok_or_else(|| "无法确定界面配置目录".to_string())?;
    save_ui_preferences_at(&path, preferences)
}

pub fn record_tool_use(tool_id: &str) {
    let Some(path) = ui_preferences_path() else {
        return;
    };
    let mut preferences = load_ui_preferences_at(&path).unwrap_or_default();
    preferences.tool_policy.record_recent(tool_id);
    let _ = save_ui_preferences_at(&path, preferences);
}

pub fn save_column_view_rule(path: &Path, rule: ColumnViewRule) -> Result<(), String> {
    let preferences_path =
        ui_preferences_path().ok_or_else(|| "无法确定界面配置目录".to_string())?;
    save_column_view_rule_at(&preferences_path, path, rule)
}

pub fn load_git_repository_preferences(path: &Path) -> GitRepositoryPreferences {
    let preferences = load_ui_preferences();
    git_repository_preferences(&preferences, path)
}

pub fn save_git_branch_favorite(
    repository_root: &Path,
    name: &str,
    favorite: bool,
) -> Result<(), String> {
    let preferences_path =
        ui_preferences_path().ok_or_else(|| "无法确定界面配置目录".to_string())?;
    let mut preferences = load_ui_preferences_at(&preferences_path).unwrap_or_default();
    let key = repository_preference_key(repository_root);
    if favorite {
        preferences
            .git_branch_favorites
            .entry(key)
            .or_default()
            .insert(name.to_string());
    } else if let Some(favorites) = preferences.git_branch_favorites.get_mut(&key) {
        favorites.remove(name);
        if favorites.is_empty() {
            preferences.git_branch_favorites.remove(&key);
        }
    }
    prune_repository_preferences(&mut preferences.git_branch_favorites);
    save_ui_preferences_at(&preferences_path, preferences)
}

pub fn save_git_protected_pattern(
    repository_root: &Path,
    pattern: &str,
    protected: bool,
) -> Result<(), String> {
    let preferences_path =
        ui_preferences_path().ok_or_else(|| "无法确定界面配置目录".to_string())?;
    let mut preferences = load_ui_preferences_at(&preferences_path).unwrap_or_default();
    let key = repository_preference_key(repository_root);
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err("受保护分支规则不能为空".to_string());
    }
    if protected {
        preferences
            .git_protected_patterns
            .entry(key)
            .or_default()
            .insert(pattern.to_string());
    } else if let Some(patterns) = preferences.git_protected_patterns.get_mut(&key) {
        patterns.remove(pattern);
        if patterns.is_empty() {
            preferences.git_protected_patterns.remove(&key);
        }
    }
    prune_repository_preferences(&mut preferences.git_protected_patterns);
    save_ui_preferences_at(&preferences_path, preferences)
}

fn git_repository_preferences(
    preferences: &UiPreferences,
    path: &Path,
) -> GitRepositoryPreferences {
    let key = repository_preference_key(path);
    GitRepositoryPreferences {
        favorites: preferences
            .git_branch_favorites
            .get(&key)
            .cloned()
            .unwrap_or_default(),
        protected_patterns: preferences
            .git_protected_patterns
            .get(&key)
            .cloned()
            .unwrap_or_default(),
    }
}
pub fn save_default_column_sort(sort: SortSpec) -> Result<(), String> {
    let path = ui_preferences_path().ok_or_else(|| "无法确定界面配置目录".to_string())?;
    save_default_column_sort_at(&path, sort)
}

fn save_column_view_rule_at(
    preferences_path: &Path,
    rule_path: &Path,
    rule: ColumnViewRule,
) -> Result<(), String> {
    let mut preferences = load_ui_preferences_at(preferences_path).unwrap_or_default();
    let mut default_rule = rule.clone();
    default_rule.collapsed_groups.clear();
    preferences.default_column_rule = default_rule;
    preferences
        .column_rules
        .insert(column_rule_key(rule_path), rule);
    prune_column_rules(&mut preferences.column_rules);
    save_ui_preferences_at(preferences_path, preferences)
}

fn save_default_column_sort_at(path: &Path, sort: SortSpec) -> Result<(), String> {
    let mut preferences = load_ui_preferences_at(path).unwrap_or_default();
    preferences.default_column_rule.sort = sort;
    save_ui_preferences_at(path, preferences)
}

fn ui_preferences_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KITE_UI_PREFERENCES_PATH") {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir()
        .or_else(dirs::data_local_dir)
        .map(|path| path.join("Kite").join("ui.json"))
}

fn column_rule_key(path: &Path) -> String {
    let key = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        key.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        key
    }
}

fn load_ui_preferences_at(path: &Path) -> Option<UiPreferences> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_UI_PREFERENCES_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let file = serde_json::from_slice::<UiPreferencesFile>(&bytes).ok()?;
    if file.schema_version != UI_PREFERENCES_SCHEMA_VERSION {
        return None;
    }
    let mut column_rules = file.column_rules;
    prune_column_rules(&mut column_rules);
    Some(UiPreferences {
        restore_session: file.restore_session,
        appearance: file.appearance,
        sidebar_visible: file.sidebar_visible,
        preview_visible: file.preview_visible,
        column_details_visible: file.column_details_visible,
        date_column_visible: file.date_column_visible,
        kind_column_visible: file.kind_column_visible,
        size_column_visible: file.size_column_visible,
        column_width: file.column_width.clamp(240, 480),
        git_auto_fetch: file.git_auto_fetch,
        git_auto_fetch_minutes: file.git_auto_fetch_minutes.clamp(5, 240),
        default_column_rule: file.default_column_rule,
        column_rules,
        git_branch_favorites: file.git_branch_favorites,
        git_protected_patterns: file.git_protected_patterns,
        tool_policy: file.tool_policy,
        palette_history: file.palette_history,
    })
}

fn save_ui_preferences_at(path: &Path, preferences: UiPreferences) -> Result<(), String> {
    let UiPreferences {
        restore_session,
        appearance,
        sidebar_visible,
        preview_visible,
        column_details_visible,
        date_column_visible,
        kind_column_visible,
        size_column_visible,
        column_width,
        git_auto_fetch,
        git_auto_fetch_minutes,
        default_column_rule,
        mut column_rules,
        git_branch_favorites,
        git_protected_patterns,
        tool_policy,
        mut palette_history,
    } = preferences;
    prune_column_rules(&mut column_rules);
    palette_history.normalize();
    let file = UiPreferencesFile {
        schema_version: UI_PREFERENCES_SCHEMA_VERSION,
        restore_session,
        appearance,
        sidebar_visible,
        preview_visible,
        column_details_visible,
        date_column_visible,
        kind_column_visible,
        size_column_visible,
        column_width: column_width.clamp(240, 480),
        git_auto_fetch,
        git_auto_fetch_minutes: git_auto_fetch_minutes.clamp(5, 240),
        default_column_rule,
        column_rules,
        git_branch_favorites,
        git_protected_patterns,
        tool_policy,
        palette_history,
    };
    let bytes =
        serde_json::to_vec_pretty(&file).map_err(|error| format!("无法序列化界面配置：{error}"))?;
    if bytes.len() as u64 > MAX_UI_PREFERENCES_BYTES {
        return Err("界面配置过大".to_string());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("无法创建界面配置目录：{error}"))?;
    }
    AtomicFile::new(path, AllowOverwrite)
        .write(|file| file.write_all(&bytes))
        .map_err(|error| format!("无法保存界面配置：{error}"))
}

fn repository_preference_key(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn prune_repository_preferences<T>(preferences: &mut BTreeMap<String, BTreeSet<T>>) {
    const MAX_REPOSITORIES: usize = 128;
    while preferences.len() > MAX_REPOSITORIES {
        let Some(key) = preferences.keys().next().cloned() else {
            break;
        };
        preferences.remove(&key);
    }
}
fn default_true() -> bool {
    true
}

fn default_column_width() -> u16 {
    320
}

fn default_git_auto_fetch_minutes() -> u32 {
    15
}

fn prune_column_rules(rules: &mut BTreeMap<String, ColumnViewRule>) {
    if rules.len() <= MAX_COLUMN_RULES {
        return;
    }
    let overflow = rules.len() - MAX_COLUMN_RULES;
    let keys = rules.keys().take(overflow).cloned().collect::<Vec<_>>();
    for key in keys {
        rules.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::SortKey;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn test_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "kite-ui-preferences-{}-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn saves_and_loads_column_details_visibility() {
        let path = test_path();
        save_ui_preferences_at(
            &path,
            UiPreferences {
                column_details_visible: true,
                ..UiPreferences::default()
            },
        )
        .expect("save preferences");

        assert_eq!(
            load_ui_preferences_at(&path),
            Some(UiPreferences {
                column_details_visible: true,
                ..UiPreferences::default()
            })
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn saves_and_loads_window_preferences() {
        let path = test_path();
        save_ui_preferences_at(
            &path,
            UiPreferences {
                restore_session: false,
                appearance: AppearancePreference::Dark,
                sidebar_visible: false,
                preview_visible: false,
                column_details_visible: true,
                ..UiPreferences::default()
            },
        )
        .expect("save preferences");

        let preferences = load_ui_preferences_at(&path).expect("load preferences");
        assert!(!preferences.restore_session);
        assert_eq!(preferences.appearance, AppearancePreference::Dark);
        assert!(!preferences.sidebar_visible);
        assert!(!preferences.preview_visible);
        assert!(preferences.column_details_visible);
        fs::remove_file(path).expect("remove preferences");
    }

    #[test]
    fn saves_and_loads_tool_policy_and_recent_tools() {
        let path = test_path();
        let mut policy = ToolPolicy::default();
        policy.set_pinned("editor.vscode", true);
        policy.set_hidden("diff.meld", true);
        policy.user_order = vec!["editor.vscode".to_string(), "diff.kdiff3".to_string()];
        policy.record_recent("editor.vscode");
        save_ui_preferences_at(
            &path,
            UiPreferences {
                tool_policy: policy.clone(),
                ..UiPreferences::default()
            },
        )
        .expect("save preferences");

        let loaded = load_ui_preferences_at(&path).expect("load preferences");
        assert_eq!(loaded.tool_policy, policy);
        assert_eq!(loaded.tool_policy.recent_tool_ids, vec!["editor.vscode"]);
        fs::remove_file(path).expect("remove preferences");
    }

    #[test]
    fn rejects_corrupt_preferences() {
        let path = test_path();
        fs::write(&path, b"not json").expect("write corrupt preferences");

        assert_eq!(load_ui_preferences_at(&path), None);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn loads_legacy_preferences_with_default_columns() {
        let path = test_path();
        fs::write(
            &path,
            br#"{"schema_version":1,"column_details_visible":true}"#,
        )
        .expect("write legacy preferences");

        assert_eq!(
            load_ui_preferences_at(&path),
            Some(UiPreferences {
                column_details_visible: true,
                ..UiPreferences::default()
            })
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn saves_and_loads_per_path_column_view_rules() {
        let path = test_path();
        let rule = ColumnViewRule {
            sort: SortSpec {
                key: SortKey::Size,
                ascending: false,
            },
            group: ColumnGroupPreference::Extension,
            collapsed_groups: BTreeSet::from(["PNG".to_string()]),
        };
        let rule_path = PathBuf::from("/repo/assets");

        save_column_view_rule_at(&path, &rule_path, rule.clone()).expect("save column rule");

        let preferences = load_ui_preferences_at(&path).expect("load preferences");
        assert_eq!(preferences.column_view_rule(&rule_path), rule);
        assert_eq!(
            preferences.column_view_rule(Path::new("/repo/other")),
            ColumnViewRule {
                sort: rule.sort,
                group: rule.group,
                collapsed_groups: BTreeSet::new(),
            }
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn saves_and_loads_the_default_sort() {
        let path = test_path();
        let sort = SortSpec {
            key: SortKey::Modified,
            ascending: false,
        };

        save_default_column_sort_at(&path, sort).expect("save default sort");

        assert_eq!(
            load_ui_preferences_at(&path)
                .expect("load preferences")
                .default_column_rule
                .sort,
            sort
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn palette_history_records_recent_paths_commands_and_search_mappings() {
        let mut history = PaletteHistory::default();
        history.record_path("/repo");
        history.record_path("/repo/docs");
        history.record_path("/repo");
        assert_eq!(history.recent_paths, ["/repo", "/repo/docs"]);

        history.record_command("show_files");
        history.record_command("toggle_vertical_split");
        history.record_command("show_files");
        assert_eq!(
            history.recent_commands,
            ["show_files", "toggle_vertical_split"]
        );

        history.record_search_mapping("docs", "/repo/docs");
        history.record_search_mapping("notes", "/repo/docs");
        history.record_search_mapping("docs", "/repo/other");
        assert_eq!(history.search_mappings.len(), 2);
        assert_eq!(history.search_mappings[0].query, "docs");
        assert_eq!(history.search_mappings[0].path, "/repo/other");
        assert_eq!(history.search_mappings[1].query, "notes");
    }

    #[test]
    fn palette_history_round_trips_with_ui_preferences() {
        let path = test_path();
        let mut preferences = UiPreferences::default();
        preferences.palette_history.record_path("/repo/docs");
        preferences
            .palette_history
            .record_search_mapping("docs", "/repo/docs");
        preferences
            .palette_history
            .record_command("toggle_vertical_split");

        save_ui_preferences_at(&path, preferences.clone()).expect("save preferences");
        assert_eq!(load_ui_preferences_at(&path), Some(preferences));

        let _ = fs::remove_file(path);
    }
}
