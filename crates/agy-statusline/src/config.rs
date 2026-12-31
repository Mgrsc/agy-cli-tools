use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;

pub const VALID_THEMES: &[&str] = &[
    "auto",
    "tokyo-night",
    "catppuccin-macchiato",
    "nord",
    "gruvbox-dark",
];

pub const VALID_BAR_STYLES: &[&str] = &["parallelogram", "line", "dot", "block"];

pub const VALID_MODULES: &[&str] = &[
    "state",
    "model",
    "mode",
    "path",
    "git",
    "account",
    "image_quota",
    "server",
    "status",
    "context",
    "quota",
    "activity",
];

const LEGACY_MODULE_EXPANSIONS: &[(&str, &[&str])] = &[
    ("location", &["path", "git"]),
    ("chips", &["account", "image_quota", "server", "status"]),
];

pub const MAX_ROWS: usize = 6;
pub const ACTIVITY_MODULE: &str = "activity";

pub const DEFAULT_ROW1_MODULES: &[&str] = &[
    "state",
    "model",
    "mode",
    "path",
    "git",
    "account",
    "image_quota",
    "server",
    "status",
];
pub const DEFAULT_ROW2_MODULES: &[&str] = &["context", "quota"];

const MIN_PATH_LEVELS: usize = 1;
const MAX_PATH_LEVELS: usize = 6;
const MAX_VISIBLE_TOOLS: usize = 12;
const MAX_VISIBLE_AGENTS: usize = 8;
const MIN_GIT_TIMEOUT_MS: u64 = 30;
const MAX_GIT_TIMEOUT_MS: u64 = 2000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: String,
    pub bar_style: String,
    pub show_activity_line: bool,
    pub show_cache_hit: bool,
    pub show_quota_reset: bool,
    pub show_git_ahead_behind: bool,
    pub show_default_mode: bool,
    pub show_sandbox_when_off: bool,
    pub compact_model_name: bool,
    pub show_model_variant: bool,
    pub path_levels: usize,
    pub context_warn_pct: f64,
    pub context_crit_pct: f64,
    pub quota_warn_pct: f64,
    pub quota_crit_pct: f64,
    pub tools_max_visible: usize,
    pub agents_max_visible: usize,
    pub git_timeout_ms: u64,
    pub telemetry_enabled: bool,
    pub show_account_badge: bool,
    pub show_image_quota: bool,
    pub show_server_badge: bool,
    pub row1_modules: Vec<String>,
    pub row2_modules: Vec<String>,
    #[serde(default = "Vec::new")]
    pub rows: Vec<Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "auto".to_string(),
            bar_style: "parallelogram".to_string(),
            show_activity_line: true,
            show_cache_hit: true,
            show_quota_reset: true,
            show_git_ahead_behind: true,
            show_default_mode: false,
            show_sandbox_when_off: false,
            compact_model_name: true,
            show_model_variant: true,
            path_levels: 1,
            context_warn_pct: 70.0,
            context_crit_pct: 85.0,
            quota_warn_pct: 40.0,
            quota_crit_pct: 15.0,
            tools_max_visible: 4,
            agents_max_visible: 2,
            git_timeout_ms: 150,
            telemetry_enabled: true,
            show_account_badge: true,
            show_image_quota: true,
            show_server_badge: true,
            row1_modules: DEFAULT_ROW1_MODULES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            row2_modules: DEFAULT_ROW2_MODULES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            rows: default_rows(),
        }
    }
}

pub fn default_rows() -> Vec<Vec<String>> {
    let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect();
    vec![
        to_vec(DEFAULT_ROW1_MODULES),
        to_vec(DEFAULT_ROW2_MODULES),
        to_vec(&[ACTIVITY_MODULE]),
    ]
}

impl Config {
    pub fn effective_rows(&self) -> Vec<Vec<String>> {
        let source = if self.rows.is_empty() {
            let mut legacy = vec![self.row1_modules.clone(), self.row2_modules.clone()];
            if self.show_activity_line {
                legacy.push(vec![ACTIVITY_MODULE.to_string()]);
            }
            legacy
        } else {
            self.rows.clone()
        };
        let mut seen = Vec::new();
        source
            .iter()
            .map(|row| sanitize_module_list(row, &mut seen))
            .filter(|row| !row.is_empty())
            .take(MAX_ROWS)
            .collect()
    }

    pub fn normalized(mut self) -> Self {
        let theme = self.theme.trim().to_lowercase();
        self.theme = match theme.as_str() {
            "" | "auto" => "auto".to_string(),
            "tokyo-night" | "tokyo night" => "tokyo-night".to_string(),
            "catppuccin-macchiato" | "catppuccin" => "catppuccin-macchiato".to_string(),
            "nord" => "nord".to_string(),
            "gruvbox-dark" | "gruvbox" => "gruvbox-dark".to_string(),
            _ => "auto".to_string(),
        };

        let bar_style = self.bar_style.trim().to_lowercase();
        self.bar_style = if VALID_BAR_STYLES.contains(&bar_style.as_str()) {
            bar_style
        } else {
            "parallelogram".to_string()
        };

        self.path_levels = self.path_levels.clamp(MIN_PATH_LEVELS, MAX_PATH_LEVELS);
        self.tools_max_visible = self.tools_max_visible.min(MAX_VISIBLE_TOOLS);
        self.agents_max_visible = self.agents_max_visible.min(MAX_VISIBLE_AGENTS);
        self.git_timeout_ms = self
            .git_timeout_ms
            .clamp(MIN_GIT_TIMEOUT_MS, MAX_GIT_TIMEOUT_MS);

        self.context_warn_pct = clamp_pct(self.context_warn_pct, 70.0);
        self.context_crit_pct = clamp_pct(self.context_crit_pct, 85.0);
        if self.context_crit_pct < self.context_warn_pct {
            self.context_crit_pct = self.context_warn_pct;
        }

        self.quota_warn_pct = clamp_pct(self.quota_warn_pct, 40.0);
        self.quota_crit_pct = clamp_pct(self.quota_crit_pct, 15.0);
        if self.quota_crit_pct > self.quota_warn_pct {
            self.quota_crit_pct = self.quota_warn_pct;
        }

        let rows = self.effective_rows();
        self.row1_modules = rows.first().cloned().unwrap_or_default();
        self.row2_modules = rows.get(1).cloned().unwrap_or_default();
        self.rows = rows;

        self
    }
}

fn sanitize_module_list(items: &[String], seen: &mut Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in items {
        let id = raw.trim().to_lowercase();
        let expanded: Vec<String> = match LEGACY_MODULE_EXPANSIONS.iter().find(|(old, _)| *old == id) {
            Some((_, parts)) => parts.iter().map(|p| (*p).to_string()).collect(),
            None => vec![id],
        };
        for part in expanded {
            if VALID_MODULES.contains(&part.as_str()) && !seen.iter().any(|s| s == &part) {
                seen.push(part.clone());
                out.push(part);
            }
        }
    }
    out
}

fn clamp_pct(value: f64, fallback: f64) -> f64 {
    if !value.is_finite() {
        return fallback;
    }
    value.clamp(0.0, 100.0)
}

pub fn cli_dir() -> PathBuf {
    if let Ok(dir) = env::var("AGY_CLI_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".gemini").join("antigravity-cli")
}

pub fn config_path() -> PathBuf {
    if let Ok(path) = env::var("AGY_STATUSLINE_CONFIG") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    cli_dir().join("agy-statusline.json")
}

pub fn load_config() -> Config {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(path) else {
        return Config::default();
    };
    serde_json::from_str::<Config>(&raw)
        .map(Config::normalized)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn legacy_config_migrates_to_rows_with_expanded_modules_and_activity() {
        let cfg: Config = serde_json::from_str(
            r#"{"row1_modules":["state","location","chips"],"row2_modules":["quota","context"]}"#,
        )
        .unwrap();
        assert!(cfg.rows.is_empty());
        let legacy = cfg.normalized();
        assert_eq!(
            legacy.rows,
            vec![
                row(&["state", "path", "git", "account", "image_quota", "server", "status"]),
                row(&["quota", "context"]),
                row(&["activity"]),
            ]
        );
        assert_eq!(legacy.row2_modules, row(&["quota", "context"]));
    }

    #[test]
    fn explicit_rows_in_file_win_over_legacy_fields() {
        let cfg: Config = serde_json::from_str(
            r#"{"rows":[["model"],["quota"]],"row1_modules":["state"],"show_activity_line":true}"#,
        )
        .unwrap();
        assert_eq!(cfg.normalized().rows, vec![row(&["model"]), row(&["quota"])]);
    }

    #[test]
    fn legacy_without_activity_line_has_no_activity_row() {
        let cfg = Config {
            rows: Vec::new(),
            show_activity_line: false,
            ..Config::default()
        }
        .normalized();
        assert!(!cfg.rows.iter().flatten().any(|id| id == ACTIVITY_MODULE));
    }

    #[test]
    fn rows_are_authoritative_deduplicated_and_bounded() {
        let mut rows = vec![row(&["model", "bogus", "model"]), Vec::new(), row(&["model", "git"])];
        for _ in 0..10 {
            rows.push(row(&["activity"]));
        }
        let cfg = Config {
            rows,
            row1_modules: row(&["context"]),
            ..Config::default()
        }
        .normalized();
        assert_eq!(cfg.rows[0], row(&["model"]));
        assert_eq!(cfg.rows[1], row(&["git"]));
        assert_eq!(cfg.rows[2], row(&["activity"]));
        assert_eq!(cfg.rows.len(), 3);
        assert_eq!(cfg.row1_modules, row(&["model"]));
        assert_eq!(cfg.row2_modules, row(&["git"]));
    }

    #[test]
    fn row_count_boundaries_around_max_rows() {
        let ids = ["state", "model", "mode", "path", "git", "account", "image_quota", "server"];
        for n in [0usize, 1, MAX_ROWS - 1, MAX_ROWS, MAX_ROWS + 1] {
            let rows: Vec<Vec<String>> = ids.iter().take(n).map(|id| row(&[id])).collect();
            let cfg = Config {
                rows,
                show_activity_line: false,
                ..Config::default()
            }
            .normalized();
            if n == 0 {
                assert_eq!(cfg.rows.len(), 2, "empty rows fall back to legacy rows");
            } else {
                assert_eq!(cfg.rows.len(), n.min(MAX_ROWS));
            }
        }
    }

    #[test]
    fn normalization_is_idempotent() {
        let once = Config::default().normalized();
        assert_eq!(once.clone().normalized(), once);
    }
}
