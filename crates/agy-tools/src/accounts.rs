use crate::oauth::{
    has_refresh_credentials, refresh_access_token, OAuthLoginResult, TOKEN_REFRESH_SKEW_SECS,
};
use crate::paths::AppPaths;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::Client;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const VAULT_VERSION: u32 = 1;
const ISOLATED_REFRESH_DIR_PREFIX: &str = "agy-tools-refresh-";
const ISOLATED_REFRESH_TIMEOUT_SECS: u64 = 25;
const ISOLATED_REFRESH_STALE_SECS: u64 = 120;
const ISOLATED_REFRESH_PLACEHOLDER_TOKEN: &str = "agy-tools-expired-placeholder";
const ISOLATED_REFRESH_EXPIRED_RFC3339: &str = "2020-01-01T00:00:00.000000Z";
const MAX_AGY_STDERR_BYTES: usize = 512;

static AGY_REFRESH_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static ISOLATED_REFRESH_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountToken {
    pub access_token: String,
    pub refresh_token: String,
    pub expiry_ts: i64,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default = "default_token_type")]
    pub token_type: String,
}

fn default_token_type() -> String {
    "Bearer".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaBucketSnapshot {
    pub bucket_id: String,
    pub display_name: String,
    pub window: String,
    pub remaining_fraction: f64,
    #[serde(default)]
    pub reset_time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaGroupSnapshot {
    pub display_name: String,
    pub buckets: Vec<QuotaBucketSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelQuotaSnapshot {
    pub name: String,
    pub display_name: String,
    pub category: String,
    pub is_image: bool,
    pub remaining_fraction: f64,
    #[serde(default)]
    pub reset_time: String,
    #[serde(default)]
    pub supports_images: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveQuotaSnapshot {
    pub fetched_at: i64,
    pub subscription_tier: String,
    #[serde(default)]
    pub raw_tier: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub groups: Vec<QuotaGroupSnapshot>,
    #[serde(default)]
    pub models: Vec<ModelQuotaSnapshot>,
    #[serde(default)]
    pub image_models: Vec<ModelQuotaSnapshot>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub http_status: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredAccount {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub auto_warmup: bool,
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: Option<i64>,
    pub token: AccountToken,
    #[serde(default)]
    pub quota: Option<LiveQuotaSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountsVault {
    pub version: u32,
    pub accounts: Vec<StoredAccount>,
}

impl Default for AccountsVault {
    fn default() -> Self {
        Self {
            version: VAULT_VERSION,
            accounts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountPublicView {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub alias: Option<String>,
    pub auto_warmup: bool,
    pub is_active: bool,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub token_expiry_ts: i64,
    pub quota: Option<LiveQuotaSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveStatuslineCache {
    pub email: String,
    pub alias: Option<String>,
    pub tier: Option<String>,
    pub image_remaining_pct: Option<f64>,
    pub image_reset_time: Option<String>,
    pub image_model: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AgyTokenInner {
    access_token: String,
    #[serde(default = "default_token_type")]
    token_type: String,
    refresh_token: String,
    expiry: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AgyTokenFile {
    token: AgyTokenInner,
    #[serde(default = "default_auth_method")]
    auth_method: String,
    #[serde(default = "default_unified")]
    unified: bool,
    #[serde(default)]
    id_token_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id_token: Option<String>,
}

fn default_auth_method() -> String {
    "consumer".to_string()
}

fn default_unified() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrentAgyIdentity {
    pub email: String,
    pub source: String,
    pub expiry_ts: i64,
}

const MAX_VAULT_BYTES: u64 = 16 * 1024 * 1024;

pub fn load_vault(paths: &AppPaths) -> Result<AccountsVault> {
    if !paths.accounts_vault.exists() {
        return Ok(AccountsVault::default());
    }
    let raw = crate::fs_atomic::read_to_string_bounded(&paths.accounts_vault, MAX_VAULT_BYTES)
        .with_context(|| {
            format!(
                "failed to read accounts vault {}",
                paths.accounts_vault.display()
            )
        })?;
    let vault: AccountsVault = serde_json::from_str(&raw).with_context(|| {
        format!(
            "failed to parse accounts vault {}",
            paths.accounts_vault.display()
        )
    })?;
    Ok(vault)
}

pub fn save_vault(paths: &AppPaths, vault: &AccountsVault) -> Result<()> {
    let payload = serde_json::to_vec_pretty(vault).context("failed to serialize accounts vault")?;
    write_atomic_secure(&paths.accounts_vault, &payload)
}

pub fn update_vault<T, F>(paths: &AppPaths, mutate: F) -> Result<T>
where
    F: FnOnce(&mut AccountsVault) -> Result<T>,
{
    let _proc_guard = crate::fs_atomic::vault_mutex()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let lock_path = paths.accounts_vault.with_extension("lock");
    let _file_guard = crate::fs_atomic::lock_path_exclusive(&lock_path)?;
    let mut vault = load_vault(paths)?;
    let outcome = mutate(&mut vault)?;
    save_vault(paths, &vault)?;
    Ok(outcome)
}

pub fn write_atomic_secure(path: &Path, content: &[u8]) -> Result<()> {
    crate::fs_atomic::write_atomic_private(path, content)
}

fn parse_expiry_ts(raw: &str) -> i64 {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.timestamp();
    }
    raw.trim()
        .parse::<i64>()
        .map(|n| if n > 10_000_000_000 { n / 1000 } else { n })
        .unwrap_or_else(|_| Utc::now().timestamp() + 300)
}

fn format_expiry_rfc3339(ts: i64) -> String {
    let secs = if ts > 10_000_000_000 { ts / 1000 } else { ts };
    DateTime::<Utc>::from_timestamp(secs, 0)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn read_agy_token_file(paths: &AppPaths) -> Result<(AgyTokenFile, PathBuf)> {
    for candidate in [&paths.agy_token_unified, &paths.agy_token_legacy] {
        if candidate.exists() {
            let raw = fs::read_to_string(candidate)
                .with_context(|| format!("failed to read {}", candidate.display()))?;
            let parsed: AgyTokenFile = serde_json::from_str(&raw)
                .with_context(|| format!("failed to parse {}", candidate.display()))?;
            return Ok((parsed, candidate.clone()));
        }
    }
    Err(anyhow!(
        "no agy CLI token file found at {}",
        paths.agy_token_unified.display()
    ))
}

const CLI_LOG_TAIL_BYTES: u64 = 512 * 1024;
const AUTH_RESULT_MARKER: &str = "applyAuthResult: email=";

fn parse_last_auth_email(log_tail: &str) -> Option<String> {
    let line = log_tail
        .lines()
        .rev()
        .find(|l| l.contains(AUTH_RESULT_MARKER))?;
    let rest = line.split(AUTH_RESULT_MARKER).nth(1)?;
    let email = rest.split(',').next()?.trim().to_lowercase();
    (!email.is_empty()).then_some(email)
}

pub fn read_last_agy_session_email(paths: &AppPaths) -> Option<String> {
    let mut file = fs::File::open(paths.cli_dir.join("cli.log")).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(CLI_LOG_TAIL_BYTES)))
        .ok()?;
    let mut buf = Vec::new();
    file.take(CLI_LOG_TAIL_BYTES).read_to_end(&mut buf).ok()?;
    parse_last_auth_email(&String::from_utf8_lossy(&buf))
}

pub fn read_current_agy_identity(paths: &AppPaths) -> Option<CurrentAgyIdentity> {
    let (file, src) = read_agy_token_file(paths).ok()?;
    let email = file
        .id_token_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())?;
    Some(CurrentAgyIdentity {
        email,
        source: src.display().to_string(),
        expiry_ts: parse_expiry_ts(&file.token.expiry),
    })
}

pub fn normalize_alias(alias: Option<String>) -> Option<String> {
    alias
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn make_account_id(email: &str) -> String {
    use sha2::{Digest, Sha256};
    let normalized = email.trim().to_lowercase();
    let slug: String = normalized
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let digest = Sha256::digest(normalized.as_bytes());
    let suffix = format!("{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2]);
    format!("{slug}-{suffix}")
}

pub fn import_current_agy_account(
    paths: &AppPaths,
    alias: Option<String>,
) -> Result<StoredAccount> {
    let (token_file, _) = read_agy_token_file(paths)?;
    let email = token_file
        .id_token_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("current agy token file is missing id_token_email"))?
        .to_lowercase();

    if token_file.token.refresh_token.trim().is_empty() {
        return Err(anyhow!("current agy token file has an empty refresh_token"));
    }

    let expiry_ts = parse_expiry_ts(&token_file.token.expiry);
    let now = Utc::now().timestamp();
    let alias = normalize_alias(alias);

    let mut vault = load_vault(paths)?;
    let account = upsert_account_in_vault(
        &mut vault,
        email,
        None,
        alias,
        AccountToken {
            access_token: token_file.token.access_token,
            refresh_token: token_file.token.refresh_token,
            expiry_ts,
            id_token: token_file.id_token,
            token_type: token_file.token.token_type,
        },
        now,
    );
    save_vault(paths, &vault)?;
    sync_active_cache(paths, &vault);
    Ok(account)
}

pub fn upsert_oauth_account(
    paths: &AppPaths,
    login: OAuthLoginResult,
    alias: Option<String>,
) -> Result<StoredAccount> {
    let now = Utc::now().timestamp();
    let alias = normalize_alias(alias);
    let mut vault = load_vault(paths)?;
    let account = upsert_account_in_vault(
        &mut vault,
        login.email,
        login.name,
        alias,
        AccountToken {
            access_token: login.access_token,
            refresh_token: login.refresh_token,
            expiry_ts: login.expiry_ts,
            id_token: login.id_token,
            token_type: login.token_type,
        },
        now,
    );
    save_vault(paths, &vault)?;
    sync_active_cache(paths, &vault);
    Ok(account)
}

fn upsert_account_in_vault(
    vault: &mut AccountsVault,
    email: String,
    name: Option<String>,
    alias: Option<String>,
    token: AccountToken,
    now: i64,
) -> StoredAccount {
    let normalized = email.trim().to_lowercase();
    if let Some(existing) = vault
        .accounts
        .iter_mut()
        .find(|a| a.email.eq_ignore_ascii_case(&normalized))
    {
        existing.token = token;
        if name.is_some() {
            existing.name = name;
        }
        if alias.is_some() {
            existing.alias = alias;
        }
        existing.last_used_at = Some(now);
        return existing.clone();
    }

    let acc = StoredAccount {
        id: make_account_id(&normalized),
        email: normalized,
        name,
        alias,
        auto_warmup: false,
        created_at: now,
        last_used_at: Some(now),
        token,
        quota: None,
    };
    vault.accounts.push(acc.clone());
    acc
}

pub fn update_account_settings(
    paths: &AppPaths,
    query: &str,
    alias: Option<Option<String>>,
    auto_warmup: Option<bool>,
) -> Result<StoredAccount> {
    let mut vault = load_vault(paths)?;
    let idx = resolve_account_index(&vault, query)?;
    if let Some(new_alias) = alias {
        vault.accounts[idx].alias = normalize_alias(new_alias);
    }
    if let Some(warmup) = auto_warmup {
        vault.accounts[idx].auto_warmup = warmup;
    }
    let updated = vault.accounts[idx].clone();
    save_vault(paths, &vault)?;
    sync_active_cache(paths, &vault);
    Ok(updated)
}

pub fn delete_account(paths: &AppPaths, query: &str) -> Result<StoredAccount> {
    let mut vault = load_vault(paths)?;
    let idx = resolve_account_index(&vault, query)?;
    let removed = vault.accounts.remove(idx);
    save_vault(paths, &vault)?;
    sync_active_cache(paths, &vault);
    Ok(removed)
}

pub fn resolve_account_index(vault: &AccountsVault, query: &str) -> Result<usize> {
    let q = query.trim();
    if q.is_empty() {
        return Err(anyhow!("account selector cannot be empty"));
    }

    if let Ok(one_based) = q.parse::<usize>() {
        if one_based >= 1 && one_based <= vault.accounts.len() {
            return Ok(one_based - 1);
        }
    }

    let q_lower = q.to_lowercase();

    if let Some(idx) = vault
        .accounts
        .iter()
        .position(|a| a.id.eq_ignore_ascii_case(&q_lower) || a.email.eq_ignore_ascii_case(&q_lower))
    {
        return Ok(idx);
    }

    if let Some(idx) = vault.accounts.iter().position(|a| {
        a.alias
            .as_deref()
            .map(|al| al.eq_ignore_ascii_case(&q_lower))
            .unwrap_or(false)
    }) {
        return Ok(idx);
    }

    let prefix_matches: Vec<usize> = vault
        .accounts
        .iter()
        .enumerate()
        .filter(|(_, a)| {
            a.email.to_lowercase().starts_with(&q_lower)
                || a.alias
                    .as_deref()
                    .map(|al| al.to_lowercase().starts_with(&q_lower))
                    .unwrap_or(false)
        })
        .map(|(i, _)| i)
        .collect();

    match prefix_matches.len() {
        1 => Ok(prefix_matches[0]),
        0 => Err(anyhow!("account not found matching '{q}'")),
        _ => {
            let candidates: Vec<String> = prefix_matches
                .iter()
                .map(|&i| vault.accounts[i].email.clone())
                .collect();
            Err(anyhow!(
                "ambiguous account selector '{q}', matches: {}",
                candidates.join(", ")
            ))
        }
    }
}

fn agy_token_session_path(token_path: &Path) -> PathBuf {
    let mut os = token_path.as_os_str().to_os_string();
    os.push("-session");
    PathBuf::from(os)
}

struct IsolatedRefreshDir {
    path: PathBuf,
}

impl IsolatedRefreshDir {
    fn create_in(base: &Path) -> Result<Self> {
        let seq = ISOLATED_REFRESH_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = base.join(format!(
            "{ISOLATED_REFRESH_DIR_PREFIX}{}-{nanos}-{seq}",
            std::process::id()
        ));
        crate::fs_atomic::ensure_private_dir(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for IsolatedRefreshDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn cleanup_stale_refresh_dirs() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let cutoff = Duration::from_secs(ISOLATED_REFRESH_STALE_SECS);
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(ISOLATED_REFRESH_DIR_PREFIX) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let is_stale = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .map(|age| age >= cutoff)
            .unwrap_or(false);
        if is_stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

struct RefreshedTokenUpdate {
    access_token: String,
    expiry_ts: i64,
    refresh_token: Option<String>,
    id_token: Option<String>,
    token_type: Option<String>,
}

fn apply_token_update(acc: &mut StoredAccount, upd: &RefreshedTokenUpdate) {
    acc.token.access_token = upd.access_token.clone();
    acc.token.expiry_ts = upd.expiry_ts;
    if let Some(ref rt_val) = upd.refresh_token {
        acc.token.refresh_token = rt_val.clone();
    }
    if let Some(ref id_val) = upd.id_token {
        acc.token.id_token = Some(id_val.clone());
    }
    if let Some(ref tt_val) = upd.token_type {
        acc.token.token_type = tt_val.clone();
    }
}

fn persist_token_update(
    paths: &AppPaths,
    account_id: &str,
    account_idx: usize,
    vault: &mut AccountsVault,
    upd: &RefreshedTokenUpdate,
) -> Result<()> {
    if let Some(acc) = vault.accounts.get_mut(account_idx) {
        if acc.id == account_id {
            apply_token_update(acc, upd);
        }
    }
    update_vault(paths, |latest| {
        if let Some(acc) = latest.accounts.iter_mut().find(|a| a.id == account_id) {
            apply_token_update(acc, upd);
        }
        Ok(())
    })
}

fn try_sync_token_from_disk(
    paths: &AppPaths,
    account_idx: usize,
    vault: &mut AccountsVault,
) -> Option<String> {
    let (disk_file, _) = read_agy_token_file(paths).ok()?;
    let disk_email = disk_file.id_token_email.as_deref()?.trim();
    let acc = vault.accounts.get(account_idx)?;
    if !disk_email.eq_ignore_ascii_case(&acc.email) {
        return None;
    }
    let disk_access = disk_file.token.access_token.trim();
    if disk_access.is_empty() {
        return None;
    }
    let disk_expiry = parse_expiry_ts(&disk_file.token.expiry);
    if disk_expiry <= acc.token.expiry_ts {
        return None;
    }

    let account_id = acc.id.clone();
    let upd = RefreshedTokenUpdate {
        access_token: disk_access.to_string(),
        expiry_ts: disk_expiry,
        refresh_token: Some(disk_file.token.refresh_token)
            .filter(|s| !s.trim().is_empty()),
        id_token: disk_file.id_token.filter(|s| !s.trim().is_empty()),
        token_type: Some(disk_file.token.token_type)
            .filter(|s| !s.trim().is_empty()),
    };
    let _ = persist_token_update(paths, &account_id, account_idx, vault, &upd);

    let now = Utc::now().timestamp();
    if disk_expiry > now + TOKEN_REFRESH_SKEW_SECS {
        Some(upd.access_token)
    } else {
        None
    }
}

fn build_isolated_agy_refresh_command(agy_bin: &Path, isolated_home: &Path) -> Command {
    let mut cmd = Command::new(agy_bin);
    cmd.arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .env("HOME", isolated_home)
        .env("USERPROFILE", isolated_home)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("AGY_CLI_DIR");

    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ANTIGRAVITY_") {
            cmd.env_remove(key);
        }
    }

    // Linux agy reads file-backed OAuth tokens only when SSH_CONNECTION is set.
    #[cfg(target_os = "linux")]
    {
        cmd.env("SSH_CONNECTION", "1");
    }

    cmd
}

fn refresh_token_via_isolated_agy_blocking(
    agy_bin: &Path,
    account: &StoredAccount,
) -> Result<RefreshedTokenUpdate> {
    if account.token.refresh_token.trim().is_empty() {
        return Err(anyhow!(
            "account '{}' has an empty refresh_token; re-login via `agy login` and re-import",
            account.email
        ));
    }

    let tmp_dir = IsolatedRefreshDir::create_in(&std::env::temp_dir())?;
    let isolated_cli_dir = tmp_dir.path().join(".gemini").join("antigravity-cli");
    crate::fs_atomic::ensure_private_dir(&isolated_cli_dir)?;

    let token_path = isolated_cli_dir.join("antigravity-oauth-token-unified");
    let session_path = agy_token_session_path(&token_path);

    let seed_file = AgyTokenFile {
        token: AgyTokenInner {
            access_token: ISOLATED_REFRESH_PLACEHOLDER_TOKEN.to_string(),
            token_type: if account.token.token_type.trim().is_empty() {
                "Bearer".to_string()
            } else {
                account.token.token_type.clone()
            },
            refresh_token: account.token.refresh_token.clone(),
            expiry: ISOLATED_REFRESH_EXPIRED_RFC3339.to_string(),
        },
        auth_method: "consumer".to_string(),
        unified: true,
        id_token_email: Some(account.email.clone()),
        id_token: account.token.id_token.clone(),
    };
    let payload =
        serde_json::to_vec_pretty(&seed_file).context("failed to serialize isolated token seed")?;
    write_atomic_secure(&token_path, &payload)?;
    write_atomic_secure(&session_path, b"")?;

    let mut child = build_isolated_agy_refresh_command(agy_bin, tmp_dir.path())
        .spawn()
        .with_context(|| format!("failed to spawn {}", agy_bin.display()))?;

    let deadline = Instant::now() + Duration::from_secs(ISOLATED_REFRESH_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait().context("failed to wait on isolated agy")? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!(
                    "isolated agy token refresh timed out after {ISOLATED_REFRESH_TIMEOUT_SECS}s"
                ));
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };

    let mut stderr_tail = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let mut buf = vec![0u8; MAX_AGY_STDERR_BYTES];
        if let Ok(n) = stderr.read(&mut buf) {
            stderr_tail = String::from_utf8_lossy(&buf[..n]).trim().to_string();
        }
    }

    let raw = fs::read_to_string(&token_path)
        .with_context(|| "isolated agy did not leave a readable token file".to_string())?;
    let refreshed: AgyTokenFile = serde_json::from_str(&raw)
        .context("failed to parse token file written by isolated agy")?;

    let access_token = refreshed.token.access_token.trim().to_string();
    let new_expiry = parse_expiry_ts(&refreshed.token.expiry);
    let now = Utc::now().timestamp();

    if access_token.is_empty()
        || access_token == ISOLATED_REFRESH_PLACEHOLDER_TOKEN
        || new_expiry <= now + 60
    {
        let detail = if !stderr_tail.is_empty() {
            stderr_tail
        } else {
            format!("exit status: {status}")
        };
        return Err(anyhow!(
            "isolated agy did not refresh token ({detail}); re-login via `agy login` or configure agy-tools-oauth.json"
        ));
    }

    Ok(RefreshedTokenUpdate {
        access_token,
        expiry_ts: new_expiry,
        refresh_token: Some(refreshed.token.refresh_token).filter(|s| !s.trim().is_empty()),
        id_token: refreshed.id_token.filter(|s| !s.trim().is_empty()),
        token_type: Some(refreshed.token.token_type).filter(|s| !s.trim().is_empty()),
    })
}

async fn refresh_token_via_isolated_agy(account: StoredAccount) -> Result<RefreshedTokenUpdate> {
    let agy_bin = crate::advisor::detect_agy_binary().ok_or_else(|| {
        anyhow!(
            "OAuth client secret is not configured and `agy` CLI was not found in PATH; install `agy` or configure ~/.gemini/antigravity-cli/agy-tools-oauth.json"
        )
    })?;
    tokio::task::spawn_blocking(move || refresh_token_via_isolated_agy_blocking(&agy_bin, &account))
        .await
        .map_err(|e| anyhow!("isolated agy refresh task failed: {e}"))?
}

pub async fn ensure_fresh_token(
    client: &Client,
    paths: &AppPaths,
    account_idx: usize,
    vault: &mut AccountsVault,
) -> Result<String> {
    let now = Utc::now().timestamp();
    let needs_refresh = {
        let acc = &vault.accounts[account_idx];
        acc.token.access_token.trim().is_empty()
            || acc.token.expiry_ts <= now + TOKEN_REFRESH_SKEW_SECS
    };

    if !needs_refresh {
        return Ok(vault.accounts[account_idx].token.access_token.clone());
    }

    if let Some(synced) = try_sync_token_from_disk(paths, account_idx, vault) {
        return Ok(synced);
    }

    let account_id = vault.accounts[account_idx].id.clone();

    if has_refresh_credentials() {
        let rt = vault.accounts[account_idx].token.refresh_token.clone();
        let refreshed = refresh_access_token(client, &rt).await?;
        let new_expiry = Utc::now()
            .timestamp()
            .saturating_add(refreshed.expires_in.clamp(60, 86_400 * 30));
        let upd = RefreshedTokenUpdate {
            access_token: refreshed.access_token,
            expiry_ts: new_expiry,
            refresh_token: refreshed.refresh_token.filter(|s| !s.trim().is_empty()),
            id_token: refreshed.id_token.filter(|s| !s.trim().is_empty()),
            token_type: Some(refreshed.token_type).filter(|s| !s.trim().is_empty()),
        };
        let access_token = upd.access_token.clone();
        persist_token_update(paths, &account_id, account_idx, vault, &upd)?;
        return Ok(access_token);
    }

    // Serialize isolated agy runs to cap peak memory and coalesce concurrent refreshes.
    let _guard = AGY_REFRESH_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;

    if let Ok(latest) = load_vault(paths) {
        if let Some(latest_acc) = latest.accounts.iter().find(|a| a.id == account_id) {
            let now_after_lock = Utc::now().timestamp();
            if !latest_acc.token.access_token.trim().is_empty()
                && latest_acc.token.expiry_ts > now_after_lock + TOKEN_REFRESH_SKEW_SECS
            {
                vault.accounts[account_idx].token = latest_acc.token.clone();
                return Ok(latest_acc.token.access_token.clone());
            }
        }
    }

    if let Some(synced) = try_sync_token_from_disk(paths, account_idx, vault) {
        return Ok(synced);
    }

    let account_snapshot = vault.accounts[account_idx].clone();
    let upd = refresh_token_via_isolated_agy(account_snapshot).await?;
    let access_token = upd.access_token.clone();
    persist_token_update(paths, &account_id, account_idx, vault, &upd)?;
    Ok(access_token)
}

pub fn write_agy_token_files(paths: &AppPaths, account: &StoredAccount) -> Result<()> {
    let token_file = AgyTokenFile {
        token: AgyTokenInner {
            access_token: account.token.access_token.clone(),
            token_type: if account.token.token_type.is_empty() {
                "Bearer".to_string()
            } else {
                account.token.token_type.clone()
            },
            refresh_token: account.token.refresh_token.clone(),
            expiry: format_expiry_rfc3339(account.token.expiry_ts),
        },
        auth_method: "consumer".to_string(),
        unified: true,
        id_token_email: Some(account.email.clone()),
        id_token: account.token.id_token.clone(),
    };

    let payload =
        serde_json::to_vec_pretty(&token_file).context("failed to serialize agy token file")?;
    write_atomic_secure(&paths.agy_token_unified, &payload)?;
    write_atomic_secure(&agy_token_session_path(&paths.agy_token_unified), b"")?;

    if paths.agy_token_legacy.exists() {
        let _ = write_atomic_secure(&paths.agy_token_legacy, &payload);
    }

    Ok(())
}

pub async fn switch_account(
    client: &Client,
    paths: &AppPaths,
    query: &str,
) -> Result<StoredAccount> {
    let mut vault = load_vault(paths)?;
    let idx = resolve_account_index(&vault, query)?;
    let account_id = vault.accounts[idx].id.clone();

    let _ = try_sync_token_from_disk(paths, idx, &mut vault);

    if has_refresh_credentials() {
        ensure_fresh_token(client, paths, idx, &mut vault).await?;
    } else if vault.accounts[idx].token.refresh_token.trim().is_empty() {
        return Err(anyhow!(
            "account '{}' has an empty refresh_token; re-login via `agy login` and re-import",
            vault.accounts[idx].email
        ));
    }

    let now = Utc::now().timestamp();
    let (target, latest_vault) = update_vault(paths, |latest| {
        let Some(pos) = latest.accounts.iter().position(|a| a.id == account_id) else {
            anyhow::bail!("account disappeared during switch: {account_id}");
        };
        latest.accounts[pos].last_used_at = Some(now);
        let chosen = latest.accounts[pos].clone();
        Ok((chosen, latest.clone()))
    })?;
    write_agy_token_files(paths, &target)?;
    sync_active_cache(paths, &latest_vault);
    Ok(target)
}

pub fn list_public_accounts(paths: &AppPaths) -> Result<Vec<AccountPublicView>> {
    let vault = load_vault(paths)?;
    let active_email = read_current_agy_identity(paths).map(|id| id.email);
    Ok(vault
        .accounts
        .into_iter()
        .map(|acc| {
            let is_active = active_email
                .as_deref()
                .map(|e| e.eq_ignore_ascii_case(&acc.email))
                .unwrap_or(false);
            AccountPublicView {
                id: acc.id,
                email: acc.email,
                name: acc.name,
                alias: acc.alias,
                auto_warmup: acc.auto_warmup,
                is_active,
                created_at: acc.created_at,
                last_used_at: acc.last_used_at,
                token_expiry_ts: acc.token.expiry_ts,
                quota: acc.quota,
            }
        })
        .collect())
}

pub fn sync_active_cache(paths: &AppPaths, vault: &AccountsVault) {
    let Some(identity) = read_current_agy_identity(paths) else {
        return;
    };
    let matched = vault
        .accounts
        .iter()
        .find(|a| a.email.eq_ignore_ascii_case(&identity.email));

    let (alias, tier, image_pct, image_reset, image_model) = match matched {
        Some(acc) => {
            let tier = acc.quota.as_ref().map(|q| q.subscription_tier.clone());
            let best_img = acc.quota.as_ref().and_then(|q| {
                q.image_models
                    .iter()
                    .min_by(|a, b| a.remaining_fraction.total_cmp(&b.remaining_fraction))
            });
            (
                acc.alias.clone(),
                tier,
                best_img.map(|m| (m.remaining_fraction * 100.0).clamp(0.0, 100.0)),
                best_img
                    .map(|m| m.reset_time.clone())
                    .filter(|s| !s.is_empty()),
                best_img.map(|m| m.display_name.clone()),
            )
        }
        None => (None, None, None, None, None),
    };

    let cache = ActiveStatuslineCache {
        email: identity.email,
        alias,
        tier,
        image_remaining_pct: image_pct,
        image_reset_time: image_reset,
        image_model,
        updated_at: Utc::now().timestamp(),
    };

    if let Ok(bytes) = serde_json::to_vec(&cache) {
        let _ = write_atomic_secure(&paths.active_cache, &bytes);
    }
}

pub fn find_latest_workspace_conversation(
    paths: &AppPaths,
    cwd: &Path,
) -> Option<(String, String)> {
    let cwd_norm = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let cwd_str = cwd_norm.to_string_lossy().to_string();

    if paths.stats_db.exists() {
        if let Ok(conn) =
            Connection::open_with_flags(&paths.stats_db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        {
            let mut stmt = conn
                .prepare(
                    "SELECT conversation_id, title
                     FROM sessions
                     WHERE workspace_path = ?1 AND parent_conversation_id = ''
                     ORDER BY last_modified_ts DESC
                     LIMIT 1",
                )
                .ok()?;
            if let Ok(pair) = stmt.query_row([&cwd_str], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }) {
                return Some(pair);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_last_auth_email_picks_latest_line() {
        let log = "I1 a applyAuthResult: email=Old@x.com, authMethod=consumer\nnoise\nI2 b applyAuthResult: email=New@x.com, authMethod=consumer, quotaProject=\nmore";
        assert_eq!(parse_last_auth_email(log), Some("new@x.com".to_string()));
    }

    #[test]
    fn parse_last_auth_email_handles_empty_and_missing() {
        assert_eq!(parse_last_auth_email(""), None);
        assert_eq!(parse_last_auth_email("no marker here"), None);
        assert_eq!(parse_last_auth_email("applyAuthResult: email=, x"), None);
        assert_eq!(
            parse_last_auth_email("applyAuthResult: email=a@b.c"),
            Some("a@b.c".to_string())
        );
    }

    fn sample_vault() -> AccountsVault {
        AccountsVault {
            version: 1,
            accounts: vec![
                StoredAccount {
                    id: "alice-example-com".to_string(),
                    email: "alice@example.com".to_string(),
                    name: Some("Alice".to_string()),
                    alias: Some("work".to_string()),
                    auto_warmup: false,
                    created_at: 100,
                    last_used_at: None,
                    token: AccountToken {
                        access_token: "a".to_string(),
                        refresh_token: "r1".to_string(),
                        expiry_ts: 9999999999,
                        id_token: None,
                        token_type: "Bearer".to_string(),
                    },
                    quota: None,
                },
                StoredAccount {
                    id: "bob-example-com".to_string(),
                    email: "bob@example.com".to_string(),
                    name: Some("Bob".to_string()),
                    alias: Some("pro1".to_string()),
                    auto_warmup: true,
                    created_at: 200,
                    last_used_at: None,
                    token: AccountToken {
                        access_token: "b".to_string(),
                        refresh_token: "r2".to_string(),
                        expiry_ts: 9999999999,
                        id_token: None,
                        token_type: "Bearer".to_string(),
                    },
                    quota: None,
                },
            ],
        }
    }

    #[test]
    fn resolve_account_by_index_alias_and_prefix() {
        let vault = sample_vault();
        assert_eq!(resolve_account_index(&vault, "1").unwrap(), 0);
        assert_eq!(resolve_account_index(&vault, "2").unwrap(), 1);
        assert_eq!(resolve_account_index(&vault, "PRO1").unwrap(), 1);
        assert_eq!(resolve_account_index(&vault, "ali").unwrap(), 0);
        assert!(resolve_account_index(&vault, "missing").is_err());
    }

    #[test]
    fn write_and_import_unified_token_roundtrip() {
        let dir = std::env::temp_dir().join(format!("agy-tools-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let paths = AppPaths {
            cli_dir: dir.clone(),
            brain_dir: dir.join("brain"),
            conversations_dir: dir.join("conversations"),
            summaries_db: dir.join("conversation_summaries.db"),
            stats_db: dir.join("agy-stats.db"),
            telemetry_log: dir.join("telemetry.jsonl"),
            pricing_custom: dir.join("pricing.json"),
            pricing_cache: dir.join("pricing-cache.json"),
            accounts_vault: dir.join("accounts.json"),
            warmup_config: dir.join("warmup.json"),
            active_cache: dir.join("active.json"),
            agy_token_unified: dir.join("antigravity-oauth-token-unified"),
            agy_token_legacy: dir.join("antigravity-oauth-token"),
            statusline_config: dir.join("agy-statusline.json"),
            agy_settings: dir.join("settings.json"),
            last_statusline: dir.join("last_statusline.json"),
            service_env: dir.join("agy-tools.env"),
            server_state: dir.join("agy-tools-server.json"),
        };

        let acc = sample_vault().accounts.remove(0);
        write_agy_token_files(&paths, &acc).unwrap();
        assert!(agy_token_session_path(&paths.agy_token_unified).exists());

        let imported = import_current_agy_account(&paths, Some("main".to_string())).unwrap();
        assert_eq!(imported.email, "alice@example.com");
        assert_eq!(imported.alias.as_deref(), Some("main"));
        assert_eq!(imported.token.refresh_token, "r1");

        let ident = read_current_agy_identity(&paths).unwrap();
        assert_eq!(ident.email, "alice@example.com");

        let _ = fs::remove_dir_all(&dir);
    }

    fn test_paths(dir: &Path) -> AppPaths {
        AppPaths {
            cli_dir: dir.to_path_buf(),
            brain_dir: dir.join("brain"),
            conversations_dir: dir.join("conversations"),
            summaries_db: dir.join("conversation_summaries.db"),
            stats_db: dir.join("agy-stats.db"),
            telemetry_log: dir.join("telemetry.jsonl"),
            pricing_custom: dir.join("pricing.json"),
            pricing_cache: dir.join("pricing-cache.json"),
            accounts_vault: dir.join("accounts.json"),
            warmup_config: dir.join("warmup.json"),
            active_cache: dir.join("active.json"),
            agy_token_unified: dir.join("antigravity-oauth-token-unified"),
            agy_token_legacy: dir.join("antigravity-oauth-token"),
            statusline_config: dir.join("agy-statusline.json"),
            agy_settings: dir.join("settings.json"),
            last_statusline: dir.join("last_statusline.json"),
            service_env: dir.join("agy-tools.env"),
            server_state: dir.join("agy-tools-server.json"),
        }
    }

    #[test]
    fn try_sync_token_from_disk_updates_only_when_newer_and_matching_email() {
        let dir = std::env::temp_dir().join(format!("agy-tools-sync-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = test_paths(&dir);

        let now = Utc::now().timestamp();
        let mut vault = sample_vault();
        vault.accounts[0].token.access_token = "old-access".to_string();
        vault.accounts[0].token.expiry_ts = now - 100;
        save_vault(&paths, &vault).unwrap();

        let mut newer_acc = vault.accounts[0].clone();
        newer_acc.token.access_token = "fresh-disk-access".to_string();
        newer_acc.token.expiry_ts = now + 3600;
        write_agy_token_files(&paths, &newer_acc).unwrap();

        let synced = try_sync_token_from_disk(&paths, 0, &mut vault);
        assert_eq!(synced.as_deref(), Some("fresh-disk-access"));
        assert_eq!(vault.accounts[0].token.access_token, "fresh-disk-access");
        assert_eq!(vault.accounts[0].token.expiry_ts, now + 3600);

        let persisted = load_vault(&paths).unwrap();
        assert_eq!(persisted.accounts[0].token.access_token, "fresh-disk-access");

        // Stale disk token must not overwrite newer vault token.
        let mut stale_acc = vault.accounts[0].clone();
        stale_acc.token.access_token = "stale-disk-access".to_string();
        stale_acc.token.expiry_ts = now + 100;
        write_agy_token_files(&paths, &stale_acc).unwrap();
        assert!(try_sync_token_from_disk(&paths, 0, &mut vault).is_none());
        assert_eq!(vault.accounts[0].token.access_token, "fresh-disk-access");

        // Different account email on disk must be ignored.
        assert!(try_sync_token_from_disk(&paths, 1, &mut vault).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn isolated_refresh_dir_cleans_up_on_drop() {
        let base = std::env::temp_dir().join(format!("agy-tools-iso-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let created_path = {
            let guard = IsolatedRefreshDir::create_in(&base).unwrap();
            let p = guard.path().to_path_buf();
            assert!(p.is_dir());
            p
        };
        assert!(!created_path.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn switch_account_succeeds_without_oauth_secret_and_rejects_empty_refresh_token() {
        if has_refresh_credentials() {
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("agy-tools-switch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = test_paths(&dir);

        let mut vault = sample_vault();
        vault.accounts[0].token.expiry_ts = 1;
        vault.accounts[1].token.expiry_ts = 1;
        vault.accounts[1].token.refresh_token = String::new();
        save_vault(&paths, &vault).unwrap();

        let client = Client::new();
        let switched = switch_account(&client, &paths, "alice@example.com")
            .await
            .expect("switch should succeed with expired access_token when refresh_token exists");
        assert_eq!(switched.email, "alice@example.com");
        assert!(paths.agy_token_unified.exists());
        assert!(agy_token_session_path(&paths.agy_token_unified).exists());

        let err = switch_account(&client, &paths, "bob@example.com")
            .await
            .expect_err("switch must fail when refresh_token is empty");
        assert!(err.to_string().contains("empty refresh_token"));

        let _ = fs::remove_dir_all(&dir);
    }
}
