use std::env;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub cli_dir: PathBuf,
    pub brain_dir: PathBuf,
    pub conversations_dir: PathBuf,
    pub summaries_db: PathBuf,
    pub stats_db: PathBuf,
    pub telemetry_log: PathBuf,
    pub pricing_custom: PathBuf,
    pub pricing_cache: PathBuf,
    pub accounts_vault: PathBuf,
    pub warmup_config: PathBuf,
    pub active_cache: PathBuf,
    pub agy_token_unified: PathBuf,
    pub agy_token_legacy: PathBuf,
    pub statusline_config: PathBuf,
    pub agy_settings: PathBuf,
    pub last_statusline: PathBuf,
    pub service_env: PathBuf,
    pub server_state: PathBuf,
}

pub fn resolve_home_dir() -> Option<PathBuf> {
    if let Ok(home) = env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        let trimmed = profile.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let (Ok(drive), Ok(path)) = (env::var("HOMEDRIVE"), env::var("HOMEPATH")) {
        let combined = format!("{}{}", drive.trim(), path.trim());
        if !combined.is_empty() {
            return Some(PathBuf::from(combined));
        }
    }
    None
}

impl AppPaths {
    pub fn resolve() -> Self {
        let cli_dir = env::var("AGY_CLI_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = resolve_home_dir()
                    .unwrap_or_else(|| env::temp_dir().join("agy-tools-nohome"));
                home.join(".gemini").join("antigravity-cli")
            });

        let stats_db = env::var("AGY_STATS_DB")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| cli_dir.join("agy-stats.db"));

        let accounts_vault = env::var("AGY_TOOLS_ACCOUNTS")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| cli_dir.join("agy-tools-accounts.json"));

        let warmup_config = env::var("AGY_TOOLS_WARMUP_CONFIG")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| cli_dir.join("agy-tools-warmup.json"));

        let statusline_config = env::var("AGY_STATUSLINE_CONFIG")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| cli_dir.join("agy-statusline.json"));

        Self {
            brain_dir: cli_dir.join("brain"),
            conversations_dir: cli_dir.join("conversations"),
            summaries_db: cli_dir.join("conversation_summaries.db"),
            stats_db,
            telemetry_log: cli_dir.join("agy-stats-telemetry.jsonl"),
            pricing_custom: cli_dir.join("agy-stats-pricing.json"),
            pricing_cache: cli_dir.join("agy-stats-pricing-cache.json"),
            accounts_vault,
            warmup_config,
            active_cache: cli_dir.join("agy-tools-active.json"),
            agy_token_unified: cli_dir.join("antigravity-oauth-token-unified"),
            agy_token_legacy: cli_dir.join("antigravity-oauth-token"),
            statusline_config,
            agy_settings: cli_dir.join("settings.json"),
            last_statusline: cli_dir.join("last_statusline.json"),
            service_env: cli_dir.join("agy-tools.env"),
            server_state: cli_dir.join("agy-tools-server.json"),
            cli_dir,
        }
    }
}
