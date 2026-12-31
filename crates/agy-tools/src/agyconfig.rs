use crate::paths::AppPaths;
use crate::statusline::atomic_write_preserving_perms;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const BACKUP_KEEP: usize = 20;
const SECRET_MASK: &str = "********";
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_SETTING_TEXT_CHARS: usize = 200;
const MAX_SETTING_LIST_ITEMS: usize = 200;
const MAX_MCP_NAME_CHARS: usize = 64;
const MAX_MCP_ARG_CHARS: usize = 1000;
const MAX_MCP_ARGS: usize = 64;
const MAX_MCP_ENV_ENTRIES: usize = 64;
const MAX_SKILL_NAME_CHARS: usize = 64;
const CHARS_PER_TOKEN: f64 = 3.5;
const SECRET_KEY_HINTS: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASS",
    "AUTH",
    "CREDENTIAL",
];
const SKILL_FILE: &str = "SKILL.md";
const SKILL_DELETED_DIR: &str = "skills-deleted";
const SKILL_BACKUP_DIR: &str = "skills";

#[derive(Clone, Debug)]
pub struct ConfigPaths {
    pub home: PathBuf,
    pub agy_bin: PathBuf,
    pub settings: PathBuf,
    pub rules: PathBuf,
    pub mcp_config: PathBuf,
    pub mcp_enablement: PathBuf,
    pub plugins_dir: PathBuf,
    pub config_skills_dir: PathBuf,
    pub linked_skills_dir: PathBuf,
    pub user_skills_dir: PathBuf,
    pub builtin_skills_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub agyenv: PathBuf,
    pub compact_tune: PathBuf,
    pub mcp_cache_dir: PathBuf,
    pub themes_dir: PathBuf,
    pub accounts_file: PathBuf,
}

impl ConfigPaths {
    pub fn from_app(paths: &AppPaths) -> Self {
        let gemini_dir = paths
            .cli_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| paths.cli_dir.clone());
        let home = crate::paths::resolve_home_dir()
            .unwrap_or_else(|| env::temp_dir().join("agy-tools-nohome"));
        Self::build(&gemini_dir, &paths.cli_dir, &home, &paths.agy_settings)
    }

    fn build(gemini_dir: &Path, cli_dir: &Path, home: &Path, settings: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            agy_bin: cli_dir.join("bin").join("agy-tools"),
            settings: settings.to_path_buf(),
            rules: gemini_dir.join("GEMINI.md"),
            mcp_config: gemini_dir.join("config").join("mcp_config.json"),
            mcp_enablement: gemini_dir.join("mcp-server-enablement.json"),
            plugins_dir: gemini_dir.join("config").join("plugins"),
            config_skills_dir: gemini_dir.join("config").join("skills"),
            linked_skills_dir: gemini_dir.join("skills"),
            user_skills_dir: home.join(".agents").join("skills"),
            builtin_skills_dir: cli_dir.join("builtin").join("skills"),
            backups_dir: gemini_dir.join(".agy-tools-backups"),
            agyenv: cli_dir.join("agy-tools-agyenv.json"),
            compact_tune: cli_dir.join("agy-tools-compact-tune.json"),
            mcp_cache_dir: cli_dir.join("mcp"),
            themes_dir: cli_dir.join("themes"),
            accounts_file: cli_dir.join("agy-tools-accounts.json"),
        }
    }

    #[cfg(test)]
    pub fn under(root: &Path) -> Self {
        let gemini_dir = root.join(".gemini");
        let cli_dir = gemini_dir.join("antigravity-cli");
        let settings = cli_dir.join("settings.json");
        Self::build(&gemini_dir, &cli_dir, root, &settings)
    }
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn est_tokens(text: &str) -> usize {
    (text.chars().count() as f64 / CHARS_PER_TOKEN).ceil() as usize
}

fn check_text_size(content: &str) -> Result<()> {
    if content.len() > MAX_TEXT_BYTES {
        bail!("content exceeds {} KB", MAX_TEXT_BYTES / 1024);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackupKind {
    Settings,
    Rules,
    Mcp,
    Enablement,
}

impl BackupKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Rules => "rules",
            Self::Mcp => "mcp",
            Self::Enablement => "mcp-enablement",
        }
    }

    fn target(self, cfg: &ConfigPaths) -> &Path {
        match self {
            Self::Settings => &cfg.settings,
            Self::Rules => &cfg.rules,
            Self::Mcp => &cfg.mcp_config,
            Self::Enablement => &cfg.mcp_enablement,
        }
    }

    fn is_json(self) -> bool {
        !matches!(self, Self::Rules)
    }
}

#[derive(Debug, Serialize)]
pub struct BackupEntry {
    pub file: String,
    pub ts_ms: u128,
    pub bytes: u64,
}

pub fn list_backups(cfg: &ConfigPaths, kind: BackupKind) -> Result<Vec<BackupEntry>> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&cfg.backups_dir) else {
        return Ok(out);
    };
    let head = format!("{}.", kind.prefix());
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(rest) = name.strip_prefix(&head) else {
            continue;
        };
        let Some(ts_text) = rest.strip_suffix(".bak") else {
            continue;
        };
        let Ok(ts_ms) = ts_text.parse::<u128>() else {
            continue;
        };
        let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.push(BackupEntry {
            file: name,
            ts_ms,
            bytes,
        });
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.ts_ms));
    Ok(out)
}

fn prune_backups(cfg: &ConfigPaths, kind: BackupKind) -> Result<()> {
    for stale in list_backups(cfg, kind)?.into_iter().skip(BACKUP_KEEP) {
        let _ = fs::remove_file(cfg.backups_dir.join(stale.file));
    }
    Ok(())
}

pub fn write_with_backup(cfg: &ConfigPaths, kind: BackupKind, content: &str) -> Result<()> {
    check_text_size(content)?;
    let target = kind.target(cfg);
    if let Ok(existing) = crate::fs_atomic::read_bounded(target, MAX_TEXT_BYTES as u64) {
        crate::fs_atomic::ensure_private_dir(&cfg.backups_dir)?;
        let name = format!("{}.{}.bak", kind.prefix(), now_millis());
        crate::fs_atomic::write_atomic_private(&cfg.backups_dir.join(name), &existing)
            .context("failed to write backup")?;
    }
    atomic_write_preserving_perms(target, content)?;
    let _ = prune_backups(cfg, kind);
    Ok(())
}

pub fn restore_backup(cfg: &ConfigPaths, kind: BackupKind, file: &str) -> Result<()> {
    if !list_backups(cfg, kind)?.iter().any(|b| b.file == file) {
        bail!("unknown backup file");
    }
    let content = fs::read_to_string(cfg.backups_dir.join(file)).context("failed to read backup")?;
    if kind.is_json() {
        serde_json::from_str::<Value>(&content).context("backup is not valid JSON")?;
    }
    write_with_backup(cfg, kind, &content)
}

#[derive(Debug, Serialize)]
pub struct RulesView {
    pub exists: bool,
    pub content: String,
    pub bytes: usize,
    pub est_tokens: usize,
}

pub fn read_rules(cfg: &ConfigPaths) -> Result<RulesView> {
    match fs::read_to_string(&cfg.rules) {
        Ok(content) => Ok(RulesView {
            exists: true,
            bytes: content.len(),
            est_tokens: est_tokens(&content),
            content,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RulesView {
            exists: false,
            content: String::new(),
            bytes: 0,
            est_tokens: 0,
        }),
        Err(e) => Err(e).context("failed to read GEMINI.md"),
    }
}

pub fn write_rules(cfg: &ConfigPaths, content: &str) -> Result<()> {
    write_with_backup(cfg, BackupKind::Rules, content)
}

#[derive(Clone, Copy)]
enum SettingKind {
    Text,
    Bool,
    TextList,
    Uint { min: u64, max: u64 },
}

const SETTING_KEYS: &[(&str, SettingKind)] = &[
    ("model", SettingKind::Text),
    ("modelProvider", SettingKind::Text),
    ("orchestrator.planner", SettingKind::Text),
    ("orchestrator.executor", SettingKind::Text),
    ("useG1Credits", SettingKind::Bool),
    ("agentMode", SettingKind::Text),
    ("toolPermission", SettingKind::Text),
    ("artifactReviewPolicy", SettingKind::Text),
    ("enableTerminalSandbox", SettingKind::Bool),
    ("allowNonWorkspaceAccess", SettingKind::Bool),
    ("permissions.allow", SettingKind::TextList),
    ("permissions.ask", SettingKind::TextList),
    ("permissions.deny", SettingKind::TextList),
    ("colorScheme", SettingKind::Text),
    ("lightColorScheme", SettingKind::Text),
    ("darkColorScheme", SettingKind::Text),
    ("altScreenMode", SettingKind::Text),
    ("showThinking", SettingKind::Bool),
    ("runningLightSpeed", SettingKind::Text),
    ("usageIndicators", SettingKind::TextList),
    ("hideActiveItems", SettingKind::Bool),
    ("notifications", SettingKind::Bool),
    ("showTips", SettingKind::Bool),
    ("showFeedbackSurvey", SettingKind::Bool),
    ("editor", SettingKind::Text),
    ("editorMode", SettingKind::Text),
    ("vimInsertFirst", SettingKind::Bool),
    ("copyOnSelect", SettingKind::Bool),
    ("queuedMessages", SettingKind::Text),
    ("pickerGrouping", SettingKind::Text),
    ("clearScrollbackOnResize", SettingKind::Bool),
    ("disableSlashCommands", SettingKind::Bool),
    ("historySize", SettingKind::Uint { min: 10, max: 100_000 }),
    ("useTerminalCursor", SettingKind::Bool),
    ("agentViewOnStart", SettingKind::Bool),
    ("sharedServer", SettingKind::Text),
];

const BUILTIN_MODELS: &[&str] = &[
    "Gemini Neon (High)",
    "Gemini Neon (XHigh)",
    "Gemini Neon (Medium)",
    "Gemini Neon (Low)",
    "Gemini Carbon (High)",
    "Gemini Carbon (Medium)",
    "Gemini Carbon (Low)",
    "Gemini Helium (High)",
    "Gemini Helium (XHigh)",
    "Gemini Helium (Medium)",
    "Gemini Helium (Low)",
    "Gemini Hydrogen (High)",
    "Gemini Hydrogen (XHigh)",
    "Gemini Hydrogen (Medium)",
    "Gemini Hydrogen (Low)",
    "Orchestrator (Neon)",
    "Orchestrator (Carbon)",
    "Claude Opus 5.5 (High)",
    "Claude Opus 5.5 (Medium)",
    "Claude Opus 5.5 (Low)",
    "Claude Sonnet 5.5 (High)",
    "Claude Sonnet 5.5 (Medium)",
    "Claude Sonnet 5.5 (Low)",
];

const BUILTIN_COLOR_SCHEMES: &[&str] = &[
    "terminal",
    "light",
    "solarized light",
    "colorblind-friendly light",
    "dark",
    "solarized dark",
    "colorblind-friendly dark",
    "tokyo night",
    "adaptive",
];

fn read_json_object(path: &Path) -> Result<Value> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let value: Value = serde_json::from_str(&raw)
                .with_context(|| format!("{} is not valid JSON", path.display()))?;
            if !value.is_object() {
                bail!("{} must contain a JSON object", path.display());
            }
            Ok(value)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn validate_plain_text(label: &str, text: &str) -> Result<()> {
    if text.trim().is_empty() {
        bail!("{label} must not be empty");
    }
    if text.chars().count() > MAX_SETTING_TEXT_CHARS {
        bail!("{label} is longer than {MAX_SETTING_TEXT_CHARS} characters");
    }
    if text.chars().any(char::is_control) {
        bail!("{label} contains control characters");
    }
    Ok(())
}

fn validate_setting(kind: SettingKind, key: &str, value: &Value) -> Result<()> {
    match kind {
        SettingKind::Text => {
            let text = value
                .as_str()
                .ok_or_else(|| anyhow!("{key} must be a string"))?;
            validate_plain_text(key, text)
        }
        SettingKind::Bool => {
            if value.is_boolean() {
                Ok(())
            } else {
                bail!("{key} must be a boolean")
            }
        }
        SettingKind::TextList => {
            let items = value
                .as_array()
                .ok_or_else(|| anyhow!("{key} must be an array of strings"))?;
            if items.len() > MAX_SETTING_LIST_ITEMS {
                bail!("{key} has more than {MAX_SETTING_LIST_ITEMS} items");
            }
            for item in items {
                let text = item
                    .as_str()
                    .ok_or_else(|| anyhow!("{key} must be an array of strings"))?;
                validate_plain_text(key, text)?;
            }
            Ok(())
        }
        SettingKind::Uint { min, max } => {
            let n = value
                .as_u64()
                .ok_or_else(|| anyhow!("{key} must be an integer between {min} and {max}"))?;
            if n < min || n > max {
                bail!("{key} must be between {min} and {max}");
            }
            Ok(())
        }
    }
}

fn set_path(root: &mut Value, key: &str, value: Value) -> Result<()> {
    let obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow!("settings root is not an object"))?;
    match key.split_once('.') {
        None => {
            obj.insert(key.to_string(), value);
        }
        Some((parent, child)) => {
            let slot = obj.entry(parent.to_string()).or_insert_with(|| json!({}));
            let nested = slot
                .as_object_mut()
                .ok_or_else(|| anyhow!("{parent} is not an object in settings.json"))?;
            nested.insert(child.to_string(), value);
        }
    }
    Ok(())
}

fn remove_path(root: &mut Value, key: &str) {
    let Some(obj) = root.as_object_mut() else {
        return;
    };
    match key.split_once('.') {
        None => {
            obj.remove(key);
        }
        Some((parent, child)) => {
            let now_empty = match obj.get_mut(parent).and_then(Value::as_object_mut) {
                Some(nested) => {
                    nested.remove(child);
                    nested.is_empty()
                }
                None => false,
            };
            if now_empty {
                obj.remove(parent);
            }
        }
    }
}

fn discover_custom_themes(themes_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "json" | "toml" | "yaml" | "yml") {
                return None;
            }
            path.file_stem()?.to_str().map(str::to_string)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

fn discover_models(accounts_file: &Path) -> Vec<String> {
    let mut out: Vec<String> = BUILTIN_MODELS.iter().map(|s| (*s).to_string()).collect();
    let Ok(raw) = fs::read_to_string(accounts_file) else {
        return out;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
        return out;
    };
    let Some(accounts) = doc.get("accounts").and_then(Value::as_array) else {
        return out;
    };
    for acc in accounts {
        let Some(models) = acc
            .get("quota")
            .and_then(|q| q.get("models"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for m in models {
            let Some(name) = m.get("display_name").and_then(Value::as_str) else {
                continue;
            };
            let trimmed = name.trim();
            if trimmed.is_empty()
                || trimmed.to_ascii_lowercase().contains("image")
                || trimmed.to_ascii_lowercase().contains("banana")
            {
                continue;
            }
            if !out.iter().any(|existing| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

pub fn settings_view(cfg: &ConfigPaths) -> Result<Value> {
    let mut root = read_json_object(&cfg.settings)?;
    let trusted = root
        .get("trustedWorkspaces")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    if let Some(obj) = root.as_object_mut() {
        obj.remove("trustedWorkspaces");
    }
    let custom_themes = discover_custom_themes(&cfg.themes_dir);
    let mut color_schemes: Vec<String> = BUILTIN_COLOR_SCHEMES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    for theme in &custom_themes {
        if !color_schemes.iter().any(|existing| existing == theme) {
            color_schemes.push(theme.clone());
        }
    }
    let models = discover_models(&cfg.accounts_file);
    Ok(json!({
        "settings": root,
        "trusted_workspace_count": trusted,
        "options": {
            "models": models,
            "color_schemes": color_schemes,
            "custom_themes": custom_themes,
        }
    }))
}

pub fn read_settings_raw(cfg: &ConfigPaths) -> Result<String> {
    match fs::read_to_string(&cfg.settings) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("{}\n".to_string()),
        Err(e) => Err(e).context("failed to read settings.json"),
    }
}

pub fn write_settings_raw(cfg: &ConfigPaths, content: &str) -> Result<()> {
    let value: Value = serde_json::from_str(content).context("not valid JSON")?;
    if !value.is_object() {
        bail!("settings.json must contain a JSON object");
    }
    let mut text = content.trim_end().to_string();
    text.push('\n');
    write_with_backup(cfg, BackupKind::Settings, &text)
}

pub fn patch_settings(cfg: &ConfigPaths, patch: &Map<String, Value>) -> Result<()> {
    let mut root = read_json_object(&cfg.settings)?;
    for (key, value) in patch {
        let kind = SETTING_KEYS
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, kind)| *kind)
            .ok_or_else(|| anyhow!("unsupported setting key: {key}"))?;
        if value.is_null() {
            remove_path(&mut root, key);
        } else {
            validate_setting(kind, key, value)?;
            set_path(&mut root, key, value.clone())?;
        }
    }
    let encoded = serde_json::to_string_pretty(&root).context("failed to serialize settings")?;
    write_with_backup(cfg, BackupKind::Settings, &format!("{encoded}\n"))
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvKind {
    Compact,
    Count,
    Flag,
    Text,
}

pub struct EnvSpec {
    pub name: &'static str,
    pub kind: EnvKind,
    pub max: u64,
    pub description: &'static str,
}

pub const ENV_SPECS: &[EnvSpec] = &[
    EnvSpec {
        name: "AGY_CLI_AUTO_COMPACT_OVERRIDE",
        kind: EnvKind::Compact,
        max: 0,
        description: "Context size that triggers auto-compaction (e.g. 250K, 300K, 0.3M or 25%)",
    },
    EnvSpec {
        name: "AGY_CLI_MODEL_API_MAX_RETRIES",
        kind: EnvKind::Count,
        max: 20,
        description: "Maximum retries for model API requests",
    },
    EnvSpec {
        name: "AGY_CLI_BACKGROUND_TASK_IDLE_NUDGE_SECONDS",
        kind: EnvKind::Count,
        max: 86_400,
        description: "Idle seconds before a background task nudges the agent",
    },
    EnvSpec {
        name: "AGY_CLI_DISABLE_AUTO_UPDATE",
        kind: EnvKind::Flag,
        max: 0,
        description: "Disable agy self-update when set to 1",
    },
    EnvSpec {
        name: "AGY_CLI_GRAPHICS",
        kind: EnvKind::Text,
        max: 0,
        description: "Terminal graphics protocol override (off, kitty, iterm2, sixel)",
    },
    EnvSpec {
        name: "AGY_CLI_OSC94",
        kind: EnvKind::Text,
        max: 0,
        description: "Terminal OSC 9;4 progress indicator (1 to force on, 0 to disable)",
    },
    EnvSpec {
        name: "AGY_CLI_MAC_OPTION_AS_ALT",
        kind: EnvKind::Flag,
        max: 0,
        description: "Treat macOS Option key as Alt in terminal input when set to 1",
    },
];

const MAX_PERCENT: f64 = 100.0;

pub fn validate_env_value(spec: &EnvSpec, raw: &str) -> Result<String> {
    let value = raw.trim();
    match spec.kind {
        EnvKind::Compact => normalize_compact(value),
        EnvKind::Count => {
            let n: u64 = value
                .parse()
                .map_err(|_| anyhow!("{} must be a non-negative integer", spec.name))?;
            if n > spec.max {
                bail!("{} must be at most {}", spec.name, spec.max);
            }
            Ok(n.to_string())
        }
        EnvKind::Text => validate_custom_value(value),
        EnvKind::Flag => {
            if value == "1" {
                Ok("1".to_string())
            } else {
                bail!("{} only accepts 1 (clear the value to unset it)", spec.name)
            }
        }
    }
}

const CUSTOM_ENV_PREFIX: &str = "AGY_";
const MAX_CUSTOM_ENV_NAME_CHARS: usize = 80;
const MAX_CUSTOM_ENV_VALUE_CHARS: usize = 200;

fn is_custom_env_name(name: &str) -> bool {
    name.starts_with(CUSTOM_ENV_PREFIX)
        && name.len() > CUSTOM_ENV_PREFIX.len()
        && name.len() <= MAX_CUSTOM_ENV_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn validate_custom_value(value: &str) -> Result<String> {
    if value.is_empty() || value.chars().count() > MAX_CUSTOM_ENV_VALUE_CHARS {
        bail!("value must be 1-{MAX_CUSTOM_ENV_VALUE_CHARS} characters");
    }
    if value.chars().any(|c| c.is_control() || c == '\'') {
        bail!("value must not contain control characters or single quotes");
    }
    Ok(value.to_string())
}

fn normalize_compact(value: &str) -> Result<String> {
    let invalid = || anyhow!("expected a token count such as 150K, 0.5M, 200000 or 15%");
    if value.is_empty() {
        return Err(invalid());
    }
    let (number, suffix) = match value.chars().last() {
        Some(c @ ('%' | 'K' | 'k' | 'M' | 'm')) => {
            (&value[..value.len() - 1], Some(c.to_ascii_uppercase()))
        }
        _ => (value, None),
    };
    let well_formed = number.starts_with(|c: char| c.is_ascii_digit())
        && number.chars().all(|c| c.is_ascii_digit() || c == '.');
    if !well_formed {
        return Err(invalid());
    }
    let parsed: f64 = number.parse().map_err(|_| invalid())?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return Err(invalid());
    }
    match suffix {
        Some('%') => {
            if parsed > MAX_PERCENT {
                return Err(invalid());
            }
        }
        Some(_) => {}
        None => {
            if number.contains('.') {
                return Err(invalid());
            }
        }
    }
    Ok(format!("{number}{}", suffix.map(String::from).unwrap_or_default()))
}

fn env_spec(name: &str) -> Option<&'static EnvSpec> {
    ENV_SPECS.iter().find(|s| s.name == name)
}

fn read_env_map(cfg: &ConfigPaths) -> Result<BTreeMap<String, String>> {
    let root = read_json_object(&cfg.agyenv)?;
    let mut out = BTreeMap::new();
    if let Some(obj) = root.as_object() {
        for (name, value) in obj {
            let known = env_spec(name).is_some() || is_custom_env_name(name);
            if let (true, Some(v)) = (known, value.as_str()) {
                out.insert(name.clone(), v.to_string());
            }
        }
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct EnvVarView {
    pub name: String,
    pub kind: EnvKind,
    pub custom: bool,
    pub max: u64,
    pub description: String,
    pub value: Option<String>,
}

pub fn env_view(cfg: &ConfigPaths) -> Result<Vec<EnvVarView>> {
    let values = read_env_map(cfg)?;
    let mut out: Vec<EnvVarView> = ENV_SPECS
        .iter()
        .map(|s| EnvVarView {
            name: s.name.to_string(),
            kind: s.kind,
            custom: false,
            max: s.max,
            description: s.description.to_string(),
            value: values.get(s.name).cloned(),
        })
        .collect();
    for (name, value) in &values {
        if env_spec(name).is_none() {
            out.push(EnvVarView {
                name: name.clone(),
                kind: EnvKind::Text,
                custom: true,
                max: 0,
                description: "Custom variable".to_string(),
                value: Some(value.clone()),
            });
        }
    }
    Ok(out)
}

pub fn patch_env(cfg: &ConfigPaths, patch: &BTreeMap<String, Option<String>>) -> Result<()> {
    let mut values = read_env_map(cfg)?;
    for (name, raw) in patch {
        let cleaned = raw.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let Some(text) = cleaned else {
            values.remove(name);
            continue;
        };
        let validated = match env_spec(name) {
            Some(spec) => validate_env_value(spec, text)?,
            None if is_custom_env_name(name) => validate_custom_value(text)?,
            None => bail!("unsupported environment variable: {name} (custom names must match AGY_[A-Z0-9_]+)"),
        };
        values.insert(name.clone(), validated);
    }
    let encoded = serde_json::to_string_pretty(&values).context("failed to serialize env values")?;
    atomic_write_preserving_perms(&cfg.agyenv, &format!("{encoded}\n"))
}

pub fn get_env_value(cfg: &ConfigPaths, name: &str) -> Option<String> {
    read_env_map(cfg).ok()?.remove(name)
}

pub fn render_env_exports(cfg: &ConfigPaths) -> Result<String> {
    let values = read_env_map(cfg)?;
    let mut out = String::new();
    for (name, raw) in &values {
        let valid = match env_spec(name) {
            Some(spec) => validate_env_value(spec, raw),
            None => validate_custom_value(raw),
        };
        if let Ok(valid) = valid {
            out.push_str(&format!("export {name}='{valid}'\n"));
        }
    }
    Ok(out)
}

pub fn render_env_refresh(cfg: &ConfigPaths) -> Result<String> {
    let values = read_env_map(cfg)?;
    let mut exported = HashSet::new();
    let mut exports = String::new();
    for (name, raw) in &values {
        let valid = match env_spec(name) {
            Some(spec) => validate_env_value(spec, raw),
            None => validate_custom_value(raw),
        };
        if let Ok(valid) = valid {
            exported.insert(name.as_str());
            exports.push_str(&format!("export {name}='{valid}'\n"));
        }
    }
    let mut out = String::new();
    for spec in ENV_SPECS {
        if !exported.contains(spec.name) {
            out.push_str(&format!("unset {}\n", spec.name));
        }
    }
    out.push_str(&exports);
    Ok(out)
}

fn is_valid_name(name: &str, max_chars: usize, allow_upper: bool) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let first_ok = first.is_ascii_lowercase()
        || first.is_ascii_digit()
        || (allow_upper && first.is_ascii_uppercase());
    first_ok
        && name.chars().count() <= max_chars
        && chars.all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || (allow_upper && c.is_ascii_uppercase())
                || matches!(c, '-' | '_' | '.')
        })
}

fn is_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SECRET_KEY_HINTS.iter().any(|hint| upper.contains(hint))
}

fn command_exists(cmd: &str) -> bool {
    let candidate = Path::new(cmd);
    if candidate.components().count() > 1 {
        return is_executable(candidate);
    }
    env::var_os("PATH")
        .map(|paths| env::split_paths(&paths).any(|dir| is_executable(&dir.join(cmd))))
        .unwrap_or(false)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[derive(Debug, Serialize)]
pub struct McpServerView {
    pub name: String,
    pub source: String,
    pub editable: bool,
    pub enabled: bool,
    pub transport: &'static str,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub env: BTreeMap<String, String>,
    pub command_found: Option<bool>,
    pub description: Option<String>,
    pub tool_count: usize,
}

fn read_enablement(cfg: &ConfigPaths) -> Result<Map<String, Value>> {
    Ok(read_json_object(&cfg.mcp_enablement)?
        .as_object()
        .cloned()
        .unwrap_or_default())
}

const MAX_DESCRIPTION_CHARS: usize = 240;

fn mcp_cache_info(cfg: &ConfigPaths, name: &str) -> (Option<String>, usize) {
    let suffix = format!("_{name}");
    let Ok(rd) = fs::read_dir(&cfg.mcp_cache_dir) else {
        return (None, 0);
    };
    let dir = rd.flatten().map(|e| e.path()).find(|p| {
        p.is_dir()
            && p.file_name()
                .map(|n| n.to_string_lossy())
                .is_some_and(|n| n == name || n.ends_with(&suffix))
    });
    let Some(dir) = dir else {
        return (None, 0);
    };
    let tool_count = fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0);
    let description = fs::read_to_string(dir.join("instructions.md"))
        .ok()
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty())
        .map(|t| {
            if t.chars().count() > MAX_DESCRIPTION_CHARS {
                format!("{}…", t.chars().take(MAX_DESCRIPTION_CHARS).collect::<String>())
            } else {
                t
            }
        });
    (description, tool_count)
}

fn server_view(
    cfg: &ConfigPaths,
    name: &str,
    source: &str,
    editable: bool,
    enablement: &Map<String, Value>,
    def: &Value,
) -> McpServerView {
    let command = def.get("command").and_then(Value::as_str).map(String::from);
    let url = def
        .get("url")
        .or_else(|| def.get("serverUrl"))
        .and_then(Value::as_str)
        .map(String::from);
    let args = def
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let env = def
        .get("env")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| {
                    let text = v.as_str().unwrap_or_default();
                    let shown = if is_secret_key(k) && !text.is_empty() {
                        SECRET_MASK.to_string()
                    } else {
                        text.to_string()
                    };
                    (k.clone(), shown)
                })
                .collect()
        })
        .unwrap_or_default();
    let enabled = enablement
        .get(name)
        .and_then(|v| v.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (description, tool_count) = mcp_cache_info(cfg, name);
    McpServerView {
        description,
        tool_count,
        name: name.to_string(),
        source: source.to_string(),
        editable,
        enabled,
        transport: if command.is_some() { "stdio" } else { "http" },
        command_found: command.as_deref().map(command_exists),
        command,
        args,
        url,
        env,
    }
}

fn servers_of(config: &Value) -> Option<&Map<String, Value>> {
    config.get("mcpServers").and_then(Value::as_object)
}

pub fn list_mcp(cfg: &ConfigPaths) -> Result<Vec<McpServerView>> {
    let enablement = read_enablement(cfg)?;
    let mut out = Vec::new();
    let user = read_json_object(&cfg.mcp_config)?;
    if let Some(map) = servers_of(&user) {
        for (name, def) in map {
            out.push(server_view(cfg, name, "user", true, &enablement, def));
        }
    }
    if let Ok(rd) = fs::read_dir(&cfg.plugins_dir) {
        let mut plugin_dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        plugin_dirs.sort();
        for dir in plugin_dirs {
            let plugin = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let Ok(config) = read_json_object(&dir.join("mcp_config.json")) else {
                continue;
            };
            if let Some(map) = servers_of(&config) {
                for (name, def) in map {
                    out.push(server_view(
                        cfg,
                        name,
                        &format!("plugin:{plugin}"),
                        false,
                        &enablement,
                        def,
                    ));
                }
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
pub struct McpUpsert {
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub url: Option<String>,
    pub env: Option<BTreeMap<String, String>>,
}

fn validate_mcp_name(name: &str) -> Result<()> {
    if is_valid_name(name, MAX_MCP_NAME_CHARS, true) {
        Ok(())
    } else {
        bail!("MCP server name must be 1-{MAX_MCP_NAME_CHARS} chars of letters, digits, '-', '_' or '.'")
    }
}

fn validate_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn upsert_mcp(cfg: &ConfigPaths, name: &str, body: &McpUpsert) -> Result<()> {
    validate_mcp_name(name)?;
    let command = body.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let url = body.url.as_deref().map(str::trim).filter(|s| !s.is_empty());
    match (command, url) {
        (Some(_), Some(_)) | (None, None) => bail!("provide exactly one of command or url"),
        _ => {}
    }
    if let Some(u) = url {
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            bail!("url must start with http:// or https://");
        }
    }
    let args = body.args.clone().unwrap_or_default();
    if args.len() > MAX_MCP_ARGS || args.iter().any(|a| a.chars().count() > MAX_MCP_ARG_CHARS) {
        bail!("too many or too long arguments");
    }
    let env_in = body.env.clone().unwrap_or_default();
    if env_in.len() > MAX_MCP_ENV_ENTRIES || !env_in.keys().all(|k| validate_env_key(k)) {
        bail!("invalid environment variable entries");
    }

    let mut root = read_json_object(&cfg.mcp_config)?;
    let root_obj = root.as_object_mut().expect("object checked");
    let servers = root_obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("mcpServers must be an object"))?;
    let entry = servers
        .entry(name.to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("server definition must be an object"))?;

    let previous_env = entry
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut merged_env = Map::new();
    for (key, value) in env_in {
        if value == SECRET_MASK {
            let kept = previous_env
                .get(&key)
                .cloned()
                .ok_or_else(|| anyhow!("no stored value for masked variable {key}"))?;
            merged_env.insert(key, kept);
        } else {
            merged_env.insert(key, Value::String(value));
        }
    }

    for key in ["command", "args", "url", "serverUrl", "env"] {
        entry.remove(key);
    }
    if let Some(c) = command {
        entry.insert("command".into(), json!(c));
        if !args.is_empty() {
            entry.insert("args".into(), json!(args));
        }
    }
    if let Some(u) = url {
        entry.insert("url".into(), json!(u));
    }
    if !merged_env.is_empty() {
        entry.insert("env".into(), Value::Object(merged_env));
    }
    let encoded = serde_json::to_string_pretty(&root).context("failed to serialize mcp config")?;
    write_with_backup(cfg, BackupKind::Mcp, &format!("{encoded}\n"))
}

pub fn delete_mcp(cfg: &ConfigPaths, name: &str) -> Result<bool> {
    validate_mcp_name(name)?;
    let mut root = read_json_object(&cfg.mcp_config)?;
    let removed = root
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .map(|m| m.remove(name).is_some())
        .unwrap_or(false);
    if removed {
        let encoded =
            serde_json::to_string_pretty(&root).context("failed to serialize mcp config")?;
        write_with_backup(cfg, BackupKind::Mcp, &format!("{encoded}\n"))?;
    }
    Ok(removed)
}

pub fn set_mcp_enabled(cfg: &ConfigPaths, name: &str, enabled: bool) -> Result<()> {
    validate_mcp_name(name)?;
    let mut map = read_enablement(cfg)?;
    map.insert(name.to_string(), json!({ "enabled": enabled }));
    let encoded = serde_json::to_string_pretty(&Value::Object(map))
        .context("failed to serialize enablement")?;
    write_with_backup(cfg, BackupKind::Enablement, &format!("{encoded}\n"))
}

#[derive(Debug, Serialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub source: String,
    pub path: String,
    pub editable: bool,
    pub is_symlink: bool,
    pub bytes: usize,
    pub desc_tokens: usize,
}

pub fn parse_frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let block: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
    let mut name = None;
    let mut description = None;
    let mut i = 0;
    while i < block.len() {
        let line = block[i];
        i += 1;
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let rest = rest.trim();
        let value = if matches!(rest, ">" | ">-" | "|" | "|-") {
            let mut parts = Vec::new();
            while i < block.len() && (block[i].starts_with(char::is_whitespace) || block[i].is_empty())
            {
                parts.push(block[i].trim());
                i += 1;
            }
            parts.retain(|p| !p.is_empty());
            parts.join(" ")
        } else {
            rest.trim_matches(|c| c == '"' || c == '\'').to_string()
        };
        match key.trim() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => {}
        }
    }
    (name, description)
}

fn skill_roots(cfg: &ConfigPaths) -> Vec<(String, PathBuf, bool)> {
    let mut roots = vec![
        ("user".to_string(), cfg.user_skills_dir.clone(), true),
        ("linked".to_string(), cfg.linked_skills_dir.clone(), false),
        ("config".to_string(), cfg.config_skills_dir.clone(), false),
    ];
    if let Ok(rd) = fs::read_dir(&cfg.plugins_dir) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let plugin = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            roots.push((format!("plugin:{plugin}"), dir.join("skills"), false));
        }
    }
    roots.push(("builtin".to_string(), cfg.builtin_skills_dir.clone(), false));
    roots
}

pub fn list_skills(cfg: &ConfigPaths) -> Vec<SkillInfo> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for (source, root, root_editable) in skill_roots(cfg) {
        let Ok(rd) = fs::read_dir(&root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let skill_md = dir.join(SKILL_FILE);
            let Ok(text) = fs::read_to_string(&skill_md) else {
                continue;
            };
            let canonical = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if !seen.insert(canonical) {
                continue;
            }
            let is_symlink = fs::symlink_metadata(&dir)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            let dir_name = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let (fm_name, fm_desc) = parse_frontmatter(&text);
            let name = fm_name.unwrap_or(dir_name);
            let description = fm_desc.unwrap_or_default();
            out.push(SkillInfo {
                desc_tokens: est_tokens(&format!("{name} {description}")),
                name,
                description,
                source: source.clone(),
                path: dir.to_string_lossy().to_string(),
                editable: root_editable && !is_symlink,
                is_symlink,
                bytes: text.len(),
            });
        }
    }
    out
}

pub fn read_skill(cfg: &ConfigPaths, path: &str) -> Result<String> {
    let known = list_skills(cfg)
        .into_iter()
        .find(|s| s.path == path)
        .ok_or_else(|| anyhow!("unknown skill path"))?;
    fs::read_to_string(Path::new(&known.path).join(SKILL_FILE)).context("failed to read SKILL.md")
}

fn validate_skill_name(name: &str) -> Result<()> {
    if is_valid_name(name, MAX_SKILL_NAME_CHARS, false) && !name.contains(['_', '.']) {
        Ok(())
    } else {
        bail!("skill name must be 1-{MAX_SKILL_NAME_CHARS} chars of lowercase letters, digits or '-'")
    }
}

fn user_skill_dir(cfg: &ConfigPaths, name: &str) -> Result<PathBuf> {
    validate_skill_name(name)?;
    let dir = cfg.user_skills_dir.join(name);
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            bail!("skill {name} is a symlink and cannot be modified here");
        }
    }
    Ok(dir)
}

pub fn write_skill(cfg: &ConfigPaths, name: &str, content: &str) -> Result<()> {
    check_text_size(content)?;
    let dir = user_skill_dir(cfg, name)?;
    let (fm_name, fm_desc) = parse_frontmatter(content);
    if fm_name.as_deref() != Some(name) {
        bail!("frontmatter name must equal the skill directory name ({name})");
    }
    if fm_desc.as_deref().map(str::trim).unwrap_or_default().is_empty() {
        bail!("frontmatter description must not be empty");
    }
    let target = dir.join(SKILL_FILE);
    if let Ok(existing) = crate::fs_atomic::read_bounded(&target, MAX_TEXT_BYTES as u64) {
        let backup_dir = cfg.backups_dir.join(SKILL_BACKUP_DIR);
        crate::fs_atomic::ensure_private_dir(&backup_dir)?;
        crate::fs_atomic::write_atomic_private(
            &backup_dir.join(format!("{name}.{}.bak", now_millis())),
            &existing,
        )
        .context("failed to back up SKILL.md")?;
        prune_dir_entries(&backup_dir, BACKUP_KEEP);
    }
    atomic_write_preserving_perms(&target, content)
}

fn prune_dir_entries(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(u128, PathBuf)> = entries
        .flatten()
        .map(|e| {
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            (mtime, e.path())
        })
        .collect();
    items.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime));
    for (_, path) in items.into_iter().skip(keep) {
        if path.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn delete_skill(cfg: &ConfigPaths, name: &str) -> Result<bool> {
    let dir = user_skill_dir(cfg, name)?;
    if !dir.is_dir() {
        return Ok(false);
    }
    let trash = cfg.backups_dir.join(SKILL_DELETED_DIR);
    crate::fs_atomic::ensure_private_dir(&trash)?;
    let dest = trash.join(format!("{name}.{}", now_millis()));
    if fs::rename(&dir, &dest).is_err() {
        copy_dir_recursive(&dir, &dest).context("failed to copy skill to trash")?;
        fs::remove_dir_all(&dir).context("failed to remove skill after copy")?;
    }
    prune_dir_entries(&trash, BACKUP_KEEP);
    Ok(true)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if ty.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

const SHELL_RC_FILES: &[&str] = &[".zshrc", ".bashrc"];
const HOOK_BEGIN: &str = "# >>> agy-tools env >>>";
const HOOK_END: &str = "# <<< agy-tools env <<<";
const HOOK_WRAPPER_MARKER: &str = "agy() {";
const SHELL_BACKUP_PREFIX: &str = "shellrc";

#[derive(Debug, Serialize)]
pub struct ShellHookStatus {
    pub file: String,
    pub exists: bool,
    pub installed: bool,
    pub has_wrapper: bool,
}

fn shell_single_quote(raw: &str) -> String {
    let cleaned = raw.replace(['\r', '\n', '\0'], "");
    format!("'{}'", cleaned.replace('\'', "'\\''"))
}

fn hook_block(cfg: &ConfigPaths) -> String {
    let bin = shell_single_quote(&cfg.agy_bin.to_string_lossy());
    format!(
        "{HOOK_BEGIN}\n[ -x {bin} ] && eval \"$({bin} env 2>/dev/null)\"\n{HOOK_WRAPPER_MARKER}\n  [ -x {bin} ] && eval \"$({bin} env --refresh 2>/dev/null)\"\n  command agy \"$@\"\n}}\n{HOOK_END}\n"
    )
}

fn has_hook_wrapper(text: &str) -> bool {
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == HOOK_BEGIN {
            inside = true;
            continue;
        }
        if inside {
            if trimmed == HOOK_END {
                inside = false;
                continue;
            }
            if trimmed == HOOK_WRAPPER_MARKER {
                return true;
            }
        }
    }
    false
}

fn strip_hook(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending = String::new();
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed == HOOK_BEGIN {
            if skipping {
                out.push_str(&pending);
                pending.clear();
            }
            skipping = true;
            pending.push_str(line);
            continue;
        }
        if skipping {
            pending.push_str(line);
            if trimmed == HOOK_END {
                skipping = false;
                pending.clear();
            }
            continue;
        }
        out.push_str(line);
    }
    if skipping {
        out.push_str(&pending);
    }
    out
}

pub fn shell_hook_status(cfg: &ConfigPaths) -> Vec<ShellHookStatus> {
    SHELL_RC_FILES
        .iter()
        .map(|name| {
            let text = fs::read_to_string(cfg.home.join(name));
            let installed = text.as_ref().map(|t| t.contains(HOOK_BEGIN)).unwrap_or(false);
            let has_wrapper = text.as_ref().map(|t| has_hook_wrapper(t)).unwrap_or(false);
            ShellHookStatus {
                file: format!("~/{name}"),
                exists: text.is_ok(),
                installed,
                has_wrapper,
            }
        })
        .collect()
}

pub fn set_shell_hook(cfg: &ConfigPaths, install: bool) -> Result<()> {
    for name in SHELL_RC_FILES {
        let path = cfg.home.join(name);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let base = strip_hook(&text);
        let next = if install {
            let sep = if base.is_empty() || base.ends_with('\n') { "" } else { "\n" };
            format!("{base}{sep}{}", hook_block(cfg))
        } else {
            base
        };
        if next == text {
            continue;
        }
        crate::fs_atomic::ensure_private_dir(&cfg.backups_dir)?;
        let backup = format!("{SHELL_BACKUP_PREFIX}-{}.{}.bak", name.trim_start_matches('.'), now_millis());
        crate::fs_atomic::write_atomic_private(&cfg.backups_dir.join(backup), text.as_bytes())
            .context("failed to back up shell rc")?;
        prune_shell_backups(&cfg.backups_dir, name.trim_start_matches('.'));
        crate::fs_atomic::write_atomic_symlink_preserving(&path, next.as_bytes())?;
    }
    Ok(())
}

fn prune_shell_backups(backups_dir: &Path, rc_stem: &str) {
    let prefix = format!("{SHELL_BACKUP_PREFIX}-{rc_stem}.");
    let Ok(entries) = fs::read_dir(backups_dir) else {
        return;
    };
    let mut matching: Vec<(u128, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts = name
                .strip_prefix(&prefix)?
                .strip_suffix(".bak")?
                .parse::<u128>()
                .ok()?;
            Some((ts, e.path()))
        })
        .collect();
    matching.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
    for (_, path) in matching.into_iter().skip(BACKUP_KEEP) {
        let _ = fs::remove_file(path);
    }
}

#[derive(Debug, Serialize)]
pub struct PluginInfo {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub skills: usize,
    pub rules: usize,
    pub has_mcp: bool,
    pub has_hooks: bool,
}

fn count_entries(dir: &Path, want_dirs: bool) -> usize {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let p = e.path();
                    if want_dirs {
                        p.is_dir()
                    } else {
                        p.extension().is_some_and(|x| x == "md")
                    }
                })
                .count()
        })
        .unwrap_or(0)
}

pub fn list_plugins(cfg: &ConfigPaths) -> Vec<PluginInfo> {
    let Ok(rd) = fs::read_dir(&cfg.plugins_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.into_iter()
        .map(|dir| {
            let manifest = read_json_object(&dir.join("plugin.json")).unwrap_or_else(|_| json!({}));
            let text = |key: &str| manifest.get(key).and_then(Value::as_str).map(String::from);
            PluginInfo {
                name: text("name").unwrap_or_else(|| {
                    dir.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                }),
                version: text("version"),
                description: text("description"),
                skills: count_entries(&dir.join("skills"), true),
                rules: count_entries(&dir.join("rules"), false),
                has_mcp: dir.join("mcp_config.json").is_file(),
                has_hooks: dir.join("hooks.json").is_file(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn sandbox() -> (ConfigPaths, PathBuf) {
        let root = env::temp_dir().join(format!(
            "agyconfig-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        (ConfigPaths::under(&root), root)
    }

    fn compact(v: &str) -> Result<String> {
        validate_env_value(&ENV_SPECS[0], v)
    }

    #[test]
    fn compact_accepts_documented_forms() {
        assert_eq!(compact("150K").unwrap(), "150K");
        assert_eq!(compact(" 0.5m ").unwrap(), "0.5M");
        assert_eq!(compact("200000").unwrap(), "200000");
        assert_eq!(compact("15%").unwrap(), "15%");
        assert_eq!(compact("100%").unwrap(), "100%");
    }

    #[test]
    fn compact_rejects_boundaries_and_garbage() {
        for bad in ["", "0", "0K", "-5", "101%", "1.5", "K", "%", "1e3", "12 3", "1;rm", "NaN", "inf"] {
            assert!(compact(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn custom_env_names_and_values_are_validated() {
        let (cfg, root) = sandbox();
        let put = |name: &str, value: &str| {
            let mut patch = BTreeMap::new();
            patch.insert(name.to_string(), Some(value.to_string()));
            patch_env(&cfg, &patch)
        };
        assert!(put("AGY_EXPERIMENTAL_X", "on").is_ok());
        for bad_name in ["PATH", "AGY_", "agy_x", "AGY_a", "AGY_X Y", "AGY_X;rm"] {
            assert!(put(bad_name, "1").is_err(), "{bad_name:?}");
        }
        for bad_value in ["it's", "a\nb", &"x".repeat(201)] {
            assert!(put("AGY_EXPERIMENTAL_X", bad_value).is_err(), "{bad_value:?}");
        }
        assert!(render_env_exports(&cfg).unwrap().contains("export AGY_EXPERIMENTAL_X='on'\n"));
        let view = env_view(&cfg).unwrap();
        assert!(view.iter().any(|v| v.custom && v.name == "AGY_EXPERIMENTAL_X"));
        assert!(put("AGY_EXPERIMENTAL_X", "").is_ok());
        assert!(!render_env_exports(&cfg).unwrap().contains("EXPERIMENTAL"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn raw_settings_validate_and_keep_formatting() {
        let (cfg, root) = sandbox();
        assert_eq!(read_settings_raw(&cfg).unwrap(), "{}\n");
        for bad in ["", "[]", "42", "{", "null"] {
            assert!(write_settings_raw(&cfg, bad).is_err(), "{bad:?}");
        }
        write_settings_raw(&cfg, "{\"experimental\":{\"a\":1}}  \n\n").unwrap();
        assert_eq!(read_settings_raw(&cfg).unwrap(), "{\"experimental\":{\"a\":1}}\n");
        write_settings_raw(&cfg, "{}").unwrap();
        assert_eq!(list_backups(&cfg, BackupKind::Settings).unwrap().len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn mcp_description_comes_from_cached_instructions() {
        let (cfg, root) = sandbox();
        let dir = cfg.mcp_cache_dir.join("plug_ctx");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("instructions.md"), "Does   a\nthing.").unwrap();
        fs::write(dir.join("t1.json"), "{}").unwrap();
        fs::write(dir.join("t2.json"), "{}").unwrap();
        let (desc, count) = mcp_cache_info(&cfg, "ctx");
        assert_eq!((desc.as_deref(), count), (Some("Does a thing."), 2));
        assert_eq!(mcp_cache_info(&cfg, "missing"), (None, 0));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn count_and_flag_boundaries() {
        let retries = &ENV_SPECS[1];
        assert_eq!(validate_env_value(retries, "0").unwrap(), "0");
        assert_eq!(validate_env_value(retries, "20").unwrap(), "20");
        assert!(validate_env_value(retries, "21").is_err());
        assert!(validate_env_value(retries, "-1").is_err());
        let flag = &ENV_SPECS[3];
        assert!(validate_env_value(flag, "1").is_ok());
        assert!(validate_env_value(flag, "0").is_err());
    }

    #[test]
    fn env_patch_roundtrip_and_exports() {
        let (cfg, root) = sandbox();
        let mut patch = BTreeMap::new();
        patch.insert("AGY_CLI_AUTO_COMPACT_OVERRIDE".to_string(), Some("150K".to_string()));
        patch.insert("AGY_CLI_DISABLE_AUTO_UPDATE".to_string(), Some("1".to_string()));
        patch_env(&cfg, &patch).unwrap();
        let exports = render_env_exports(&cfg).unwrap();
        assert!(exports.contains("export AGY_CLI_AUTO_COMPACT_OVERRIDE='150K'\n"));
        assert!(exports.contains("export AGY_CLI_DISABLE_AUTO_UPDATE='1'\n"));
        let mut clear = BTreeMap::new();
        clear.insert("AGY_CLI_AUTO_COMPACT_OVERRIDE".to_string(), None);
        patch_env(&cfg, &clear).unwrap();
        assert!(!render_env_exports(&cfg).unwrap().contains("COMPACT"));
        let refresh = render_env_refresh(&cfg).unwrap();
        assert!(refresh.contains("unset AGY_CLI_AUTO_COMPACT_OVERRIDE\n"));
        assert!(refresh.contains("export AGY_CLI_DISABLE_AUTO_UPDATE='1'\n"));
        assert!(!refresh.contains("unset AGY_CLI_DISABLE_AUTO_UPDATE\n"));
        assert_eq!(get_env_value(&cfg, "AGY_CLI_DISABLE_AUTO_UPDATE").as_deref(), Some("1"));
        assert_eq!(get_env_value(&cfg, "AGY_CLI_AUTO_COMPACT_OVERRIDE"), None);
        let mut unknown = BTreeMap::new();
        unknown.insert("PATH".to_string(), Some("x".to_string()));
        assert!(patch_env(&cfg, &unknown).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn settings_patch_preserves_unknown_and_cleans_empty_parents() {
        let (cfg, root) = sandbox();
        fs::create_dir_all(cfg.settings.parent().unwrap()).unwrap();
        fs::write(
            &cfg.settings,
            r#"{"model":"a","trustedWorkspaces":["/x"],"custom":{"k":1},"orchestrator":{"planner":"p"}}"#,
        )
        .unwrap();
        let mut patch = Map::new();
        patch.insert("model".into(), json!("b"));
        patch.insert("orchestrator.planner".into(), Value::Null);
        patch.insert("permissions.ask".into(), json!(["command(rm)"]));
        patch_settings(&cfg, &patch).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&cfg.settings).unwrap()).unwrap();
        assert_eq!(v["model"], "b");
        assert!(v.get("orchestrator").is_none());
        assert_eq!(v["custom"]["k"], 1);
        assert_eq!(v["trustedWorkspaces"][0], "/x");
        assert_eq!(v["permissions"]["ask"][0], "command(rm)");
        assert_eq!(list_backups(&cfg, BackupKind::Settings).unwrap().len(), 1);

        let view = settings_view(&cfg).unwrap();
        assert_eq!(view["trusted_workspace_count"], 1);
        assert!(view["settings"].get("trustedWorkspaces").is_none());

        for (key, val) in [
            ("trustedWorkspaces", json!([])),
            ("model", json!(5)),
            ("model", json!("")),
            ("allowNonWorkspaceAccess", json!("yes")),
            ("permissions.allow", json!([1])),
            ("historySize", json!(5)),
            ("historySize", json!(200_000)),
            ("historySize", json!("2000")),
        ] {
            let mut bad = Map::new();
            bad.insert(key.into(), val);
            assert!(patch_settings(&cfg, &bad).is_err(), "{key} should be rejected");
        }

        fs::create_dir_all(&cfg.themes_dir).unwrap();
        fs::write(cfg.themes_dir.join("catppuccin-custom.json"), "{}").unwrap();
        let mut ext_patch = Map::new();
        ext_patch.insert("orchestrator.executor".into(), json!("Gemini Carbon (Medium)"));
        ext_patch.insert("permissions.deny".into(), json!(["command(rm -rf)"]));
        ext_patch.insert("usageIndicators".into(), json!(["context", "quota"]));
        ext_patch.insert("historySize".into(), json!(5000));
        ext_patch.insert("colorScheme".into(), json!("adaptive"));
        ext_patch.insert("lightColorScheme".into(), json!("solarized light"));
        ext_patch.insert("darkColorScheme".into(), json!("tokyo night"));
        patch_settings(&cfg, &ext_patch).unwrap();
        let updated = settings_view(&cfg).unwrap();
        assert_eq!(updated["settings"]["orchestrator"]["executor"], "Gemini Carbon (Medium)");
        assert_eq!(updated["settings"]["permissions"]["deny"][0], "command(rm -rf)");
        assert_eq!(updated["settings"]["historySize"], 5000);
        assert!(updated["options"]["custom_themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "catppuccin-custom"));
        assert!(!updated["options"]["models"].as_array().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn backups_prune_to_limit_and_restore_validates_name() {
        let (cfg, root) = sandbox();
        fs::create_dir_all(&cfg.backups_dir).unwrap();
        fs::write(&cfg.rules, "v0").unwrap();
        for i in 0..(BACKUP_KEEP + 3) {
            fs::write(
                cfg.backups_dir.join(format!("rules.{}.bak", 1000 + i)),
                format!("old{i}"),
            )
            .unwrap();
        }
        write_rules(&cfg, "v1").unwrap();
        let backups = list_backups(&cfg, BackupKind::Rules).unwrap();
        assert_eq!(backups.len(), BACKUP_KEEP);
        assert!(restore_backup(&cfg, BackupKind::Rules, "../../etc/passwd").is_err());
        assert!(restore_backup(&cfg, BackupKind::Rules, "mcp.1.bak").is_err());
        let newest = backups[0].file.clone();
        restore_backup(&cfg, BackupKind::Rules, &newest).unwrap();
        assert_eq!(fs::read_to_string(&cfg.rules).unwrap(), "v0");
        assert!(write_rules(&cfg, &"x".repeat(MAX_TEXT_BYTES + 1)).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn mcp_masks_secrets_and_keeps_them_on_edit() {
        let (cfg, root) = sandbox();
        fs::create_dir_all(cfg.mcp_config.parent().unwrap()).unwrap();
        fs::write(
            &cfg.mcp_config,
            r#"{"other":1,"mcpServers":{"a":{"command":"sh","args":["-c","true"],"env":{"API_KEY":"s3cret","MODE":"x"},"extra":true}}}"#,
        )
        .unwrap();
        let list = list_mcp(&cfg).unwrap();
        assert_eq!(list[0].env["API_KEY"], SECRET_MASK);
        assert_eq!(list[0].env["MODE"], "x");
        assert_eq!(list[0].command_found, Some(true));

        let mut env_in = BTreeMap::new();
        env_in.insert("API_KEY".to_string(), SECRET_MASK.to_string());
        env_in.insert("NEW".to_string(), "1".to_string());
        let body = McpUpsert {
            command: Some("sh".into()),
            args: Some(vec!["-c".into(), "false".into()]),
            url: None,
            env: Some(env_in),
        };
        upsert_mcp(&cfg, "a", &body).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&cfg.mcp_config).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["a"]["env"]["API_KEY"], "s3cret");
        assert_eq!(v["mcpServers"]["a"]["extra"], true);
        assert_eq!(v["other"], 1);
        assert!(v["mcpServers"]["a"]["env"].get("MODE").is_none());

        let mut masked_unknown = BTreeMap::new();
        masked_unknown.insert("GHOST_TOKEN".to_string(), SECRET_MASK.to_string());
        let bad = McpUpsert {
            command: Some("sh".into()),
            args: None,
            url: None,
            env: Some(masked_unknown),
        };
        assert!(upsert_mcp(&cfg, "a", &bad).is_err());

        for (cmd, url) in [(Some("sh"), Some("http://x")), (None, None), (None, Some("ftp://x"))] {
            let b = McpUpsert {
                command: cmd.map(String::from),
                args: None,
                url: url.map(String::from),
                env: None,
            };
            assert!(upsert_mcp(&cfg, "b", &b).is_err());
        }
        assert!(upsert_mcp(&cfg, "bad name", &body).is_err());
        assert!(delete_mcp(&cfg, "a").unwrap());
        assert!(!delete_mcp(&cfg, "a").unwrap());
        set_mcp_enabled(&cfg, "a", false).unwrap();
        assert!(!read_enablement(&cfg).unwrap()["a"]["enabled"].as_bool().unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn frontmatter_parses_folded_quoted_and_missing() {
        let folded = "---\nname: demo\ndescription: >-\n  first line\n  second line\n---\nbody";
        assert_eq!(
            parse_frontmatter(folded),
            (Some("demo".into()), Some("first line second line".into()))
        );
        let quoted = "---\nname: \"q\"\ndescription: 'short one'\n---\n";
        assert_eq!(parse_frontmatter(quoted), (Some("q".into()), Some("short one".into())));
        assert_eq!(parse_frontmatter("no frontmatter"), (None, None));
        assert_eq!(parse_frontmatter("---\nname: x\n"), (Some("x".into()), None));
        assert_eq!(parse_frontmatter(""), (None, None));
    }

    #[test]
    fn skills_lifecycle_and_guards() {
        let (cfg, root) = sandbox();
        let good = "---\nname: demo-skill\ndescription: does things\n---\nbody";
        write_skill(&cfg, "demo-skill", good).unwrap();
        let skills = list_skills(&cfg);
        assert_eq!(skills.len(), 1);
        assert!(skills[0].editable);
        assert_eq!(read_skill(&cfg, &skills[0].path).unwrap(), good);
        assert!(read_skill(&cfg, "/etc").is_err());

        write_skill(&cfg, "demo-skill", &good.replace("does things", "changed")).unwrap();
        assert_eq!(
            fs::read_dir(cfg.backups_dir.join(SKILL_BACKUP_DIR)).unwrap().count(),
            1
        );

        for bad_name in ["", "Demo", "a/b", "..", "a_b", "a.b", &"x".repeat(65)] {
            assert!(write_skill(&cfg, bad_name, good).is_err(), "{bad_name:?}");
        }
        assert!(write_skill(&cfg, "other", good).is_err());
        assert!(write_skill(&cfg, "other", "---\nname: other\n---\n").is_err());

        #[cfg(unix)]
        {
            let target = root.join("elsewhere");
            fs::create_dir_all(&target).unwrap();
            std::os::unix::fs::symlink(&target, cfg.user_skills_dir.join("linked-one")).unwrap();
            let l = "---\nname: linked-one\ndescription: d\n---\n";
            assert!(write_skill(&cfg, "linked-one", l).is_err());
            assert!(delete_skill(&cfg, "linked-one").is_err());
        }

        assert!(delete_skill(&cfg, "demo-skill").unwrap());
        assert!(!delete_skill(&cfg, "demo-skill").unwrap());
        assert!(list_skills(&cfg).is_empty());
        assert!(cfg.backups_dir.join(SKILL_DELETED_DIR).is_dir());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shell_hook_install_is_idempotent_and_reversible() {
        let (cfg, root) = sandbox();
        fs::write(root.join(".zshrc"), "export A=1").unwrap();
        fs::write(root.join(".bashrc"), "# user\n").unwrap();
        assert!(shell_hook_status(&cfg).iter().all(|s| s.exists && !s.installed && !s.has_wrapper));
        set_shell_hook(&cfg, true).unwrap();
        set_shell_hook(&cfg, true).unwrap();
        let zsh = fs::read_to_string(root.join(".zshrc")).unwrap();
        assert_eq!(zsh.matches(HOOK_BEGIN).count(), 1);
        assert!(zsh.starts_with("export A=1\n"));
        assert!(zsh.contains("env --refresh"));
        assert!(zsh.contains("command agy \"$@\""));
        assert!(shell_hook_status(&cfg).iter().all(|s| s.installed && s.has_wrapper));
        set_shell_hook(&cfg, false).unwrap();
        assert_eq!(fs::read_to_string(root.join(".zshrc")).unwrap(), "export A=1\n");
        assert_eq!(fs::read_to_string(root.join(".bashrc")).unwrap(), "# user\n");
        assert!(shell_hook_status(&cfg).iter().all(|s| !s.installed && !s.has_wrapper));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shell_hook_detects_legacy_block_and_upgrades() {
        let (cfg, root) = sandbox();
        let legacy = format!("{HOOK_BEGIN}\n[ -x '/bin/agy-tools' ] && eval \"$('/bin/agy-tools' env 2>/dev/null)\"\n{HOOK_END}\n");
        fs::write(root.join(".zshrc"), legacy).unwrap();
        let before = shell_hook_status(&cfg);
        assert!(before[0].installed && !before[0].has_wrapper);
        set_shell_hook(&cfg, true).unwrap();
        let after = shell_hook_status(&cfg);
        assert!(after[0].installed && after[0].has_wrapper);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shell_hook_skips_missing_rc_files() {
        let (cfg, root) = sandbox();
        set_shell_hook(&cfg, true).unwrap();
        assert!(!root.join(".zshrc").exists());
        assert!(shell_hook_status(&cfg).iter().all(|s| !s.exists));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn plugins_listing_counts_components() {
        let (cfg, root) = sandbox();
        let plugin = cfg.plugins_dir.join("demo");
        fs::create_dir_all(plugin.join("skills").join("s1")).unwrap();
        fs::create_dir_all(plugin.join("rules")).unwrap();
        fs::write(plugin.join("rules").join("r.md"), "x").unwrap();
        fs::write(plugin.join("hooks.json"), "{}").unwrap();
        fs::write(plugin.join("plugin.json"), r#"{"name":"demo","version":"1.0"}"#).unwrap();
        let plugins = list_plugins(&cfg);
        assert_eq!(plugins.len(), 1);
        assert_eq!(
            (plugins[0].skills, plugins[0].rules, plugins[0].has_hooks, plugins[0].has_mcp),
            (1, 1, true, false)
        );
        let _ = fs::remove_dir_all(root);
    }
}
