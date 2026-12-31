use crate::paths::AppPaths;
use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const DEFAULT_BASE_URL: &str = "https://api.github.com";
const REPO_SLUG: &str = "Mgrsc/agy-cli-tools";
const BASE_URL_ENV: &str = "AGY_TOOLS_UPDATE_BASE_URL";
const TOKEN_ENV: &str = "AGY_TOOLS_UPDATE_TOKEN";
const TOKEN_FILE_NAME: &str = "agy-tools-update.json";
const CHECKSUMS_ASSET: &str = "SHA256SUMS.txt";
const TOOLS_BIN: &str = "agy-tools";
const SHORT_CLI_ALIAS: &str = "agt";
const STATUSLINE_BIN: &str = "agy-statusline";
const REQUEST_TIMEOUT_SECS: u64 = 120;
const EXECUTABLE_MODE: u32 = 0o755;
const MAX_META_BYTES: u64 = 2 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 128 * 1024 * 1024;

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub update_available: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ApplyReport {
    pub tag: String,
    pub updated: Vec<String>,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let trimmed = raw.trim().trim_start_matches('v');
    let without_build = trimmed.split('+').next()?;
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
        Some((c, _)) => (c, None),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

fn is_newer(latest: &str, current: &str) -> bool {
    let (Some((l_maj, l_min, l_pat, l_pre)), Some((c_maj, c_min, c_pat, c_pre))) =
        (parse_semver(latest), parse_semver(current))
    else {
        return false;
    };
    match (l_maj, l_min, l_pat).cmp(&(c_maj, c_min, c_pat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (l_pre, c_pre) {
            (None, Some(_)) => true,
            (Some(_), None) | (None, None) => false,
            (Some(lp), Some(cp)) => lp > cp,
        },
    }
}

fn asset_name(bin: &str) -> Result<String> {
    if env::consts::OS != "linux" {
        bail!(
            "self-update only supports Linux release assets (current OS: {})",
            env::consts::OS
        );
    }
    Ok(format!("{bin}-linux-{}", env::consts::ARCH))
}

fn find_asset<'a>(release: &'a Release, name: &str) -> Result<&'a ReleaseAsset> {
    release
        .assets
        .iter()
        .find(|a| a.name == name)
        .ok_or_else(|| anyhow!("release {} has no asset named {name}", release.tag_name))
}

fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (hash, name) = line.trim().split_once(char::is_whitespace)?;
            let name = name.trim().trim_start_matches('*');
            if hash.len() == 64 && !name.is_empty() {
                Some((name.to_string(), hash.to_ascii_lowercase()))
            } else {
                None
            }
        })
        .collect()
}

fn base_url() -> String {
    env::var(BASE_URL_ENV)
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
}

fn load_token(paths: &AppPaths) -> Option<String> {
    if let Some(token) = env::var(TOKEN_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        return Some(token);
    }
    let raw = fs::read_to_string(paths.cli_dir.join(TOKEN_FILE_NAME)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    value
        .get("token")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn validate_update_url(raw: &str) -> Result<Url> {
    let parsed = Url::parse(raw).with_context(|| format!("invalid update URL: {raw}"))?;
    let host = parsed.host_str().unwrap_or_default();
    let is_local_http = parsed.scheme() == "http" && matches!(host, "127.0.0.1" | "localhost" | "::1");
    if parsed.scheme() != "https" && !is_local_http {
        bail!("refusing non-HTTPS update URL: {raw}");
    }
    Ok(parsed)
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

struct Fetcher {
    client: Client,
    base_origin: Url,
    token: Option<String>,
}

impl Fetcher {
    fn new(paths: &AppPaths) -> Result<Self> {
        let base_origin = validate_update_url(&base_url())?;
        let https_only = base_origin.scheme() == "https";
        let allowed_host = base_origin.host_str().map(str::to_string);
        let client = Client::builder()
            .user_agent(format!("agy-tools/{}", current_version()))
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .https_only(https_only)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 5 {
                    return attempt.error("too many redirects");
                }
                if https_only && attempt.url().scheme() != "https" {
                    return attempt.error("redirect downgraded from HTTPS");
                }
                if let Some(ref host) = allowed_host {
                    let target_host = attempt.url().host_str().unwrap_or_default();
                    let trusted_cdn = target_host == "github.com"
                        || target_host.ends_with(".githubusercontent.com")
                        || target_host.ends_with(".amazonaws.com")
                        || target_host.ends_with(".r2.cloudflarestorage.com");
                    if target_host != host && !trusted_cdn {
                        return attempt.error("redirect to untrusted host");
                    }
                }
                attempt.follow()
            }))
            .build()
            .context("failed to build update HTTP client")?;
        Ok(Self {
            client,
            base_origin,
            token: load_token(paths),
        })
    }

    fn is_github_api(&self) -> bool {
        self.base_origin.host_str() == Some("api.github.com")
    }

    fn request(&self, url: &Url) -> RequestBuilder {
        let mut req = self.client.get(url.as_str());
        if same_origin(url, &self.base_origin) {
            if self.is_github_api() {
                req = req.header("Accept", "application/vnd.github+json");
            }
            if let Some(token) = &self.token {
                let auth = if self.is_github_api() {
                    format!("Bearer {token}")
                } else {
                    format!("token {token}")
                };
                req = req.header("Authorization", auth);
            }
        }
        req
    }

    fn get_bytes_bounded(&self, raw_url: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let url = validate_update_url(raw_url)?;
        let resp = self
            .request(&url)
            .send()
            .with_context(|| format!("failed to request {raw_url}"))?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            bail!(
                "update server rejected the request (HTTP {status}); set {TOKEN_ENV} or write {{\"token\": \"...\"}} to {TOKEN_FILE_NAME} in the agy CLI directory"
            );
        }
        if !status.is_success() {
            bail!("update server returned HTTP {status} for {raw_url}");
        }
        if let Some(len) = resp.content_length() {
            if len > max_bytes {
                bail!("update payload ({len} bytes) exceeds limit of {max_bytes} bytes");
            }
        }
        let mut out = Vec::new();
        resp.take(max_bytes.saturating_add(1))
            .read_to_end(&mut out)
            .with_context(|| format!("failed to read body from {raw_url}"))?;
        if out.len() as u64 > max_bytes {
            bail!("update payload exceeds limit of {max_bytes} bytes");
        }
        Ok(out)
    }

    fn download_to_staged_with_sha256(
        &self,
        raw_url: &str,
        staged: &Path,
        expected_sha: &str,
        name: &str,
    ) -> Result<()> {
        let url = validate_update_url(raw_url)?;
        let mut resp = self
            .request(&url)
            .send()
            .with_context(|| format!("failed to request {raw_url}"))?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            bail!(
                "update server rejected the request (HTTP {status}); set {TOKEN_ENV} or write {{\"token\": \"...\"}} to {TOKEN_FILE_NAME} in the agy CLI directory"
            );
        }
        if !status.is_success() {
            bail!("update server returned HTTP {status} for {raw_url}");
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_BINARY_BYTES {
                bail!("binary {name} ({len} bytes) exceeds limit of {MAX_BINARY_BYTES} bytes");
            }
        }

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(EXECUTABLE_MODE);
        }
        let mut file = opts
            .open(staged)
            .with_context(|| format!("failed to create staged binary {}", staged.display()))?;
        let mut hasher = Sha256::new();
        let mut total: u64 = 0;
        let mut buf = [0u8; 64 * 1024];

        let stream_res: Result<()> = (|| {
            loop {
                let n = resp
                    .read(&mut buf)
                    .with_context(|| format!("failed reading stream for {name}"))?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n as u64);
                if total > MAX_BINARY_BYTES {
                    bail!("binary {name} exceeds limit of {MAX_BINARY_BYTES} bytes");
                }
                hasher.update(&buf[..n]);
                file.write_all(&buf[..n])?;
            }
            file.sync_all()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(EXECUTABLE_MODE))?;
            }
            Ok(())
        })();

        if let Err(err) = stream_res {
            let _ = fs::remove_file(staged);
            return Err(err);
        }

        let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !actual.eq_ignore_ascii_case(expected_sha) {
            let _ = fs::remove_file(staged);
            bail!("checksum mismatch for {name} (expected {expected_sha}, got {actual})");
        }
        Ok(())
    }
}

pub fn check_update(paths: &AppPaths, tag: Option<&str>) -> Result<(UpdateInfo, Release)> {
    let fetcher = Fetcher::new(paths)?;
    let endpoint = match tag {
        Some(t) => {
            let trimmed = t.trim();
            if trimmed.is_empty()
                || !trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            {
                bail!("invalid release tag: {trimmed}");
            }
            format!("releases/tags/{trimmed}")
        }
        None => "releases/latest".to_string(),
    };
    let url = if fetcher.is_github_api() {
        format!("{}/repos/{REPO_SLUG}/{endpoint}", base_url())
    } else {
        format!("{}/api/v1/repos/{REPO_SLUG}/{endpoint}", base_url())
    };
    let body = fetcher.get_bytes_bounded(&url, MAX_META_BYTES)?;
    let release: Release =
        serde_json::from_slice(&body).context("failed to parse release metadata")?;
    let has_platform_asset = asset_name(TOOLS_BIN)
        .ok()
        .map(|name| release.assets.iter().any(|a| a.name == name))
        .unwrap_or(false);
    let info = UpdateInfo {
        current_version: current_version().to_string(),
        latest_version: release.tag_name.trim_start_matches('v').to_string(),
        tag: release.tag_name.clone(),
        update_available: is_newer(&release.tag_name, current_version()) && has_platform_asset,
    };
    Ok((info, release))
}

fn staged_path(target: &Path) -> Result<PathBuf> {
    let name = target
        .file_name()
        .ok_or_else(|| anyhow!("invalid target path {}", target.display()))?
        .to_string_lossy();
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(target.with_file_name(format!(".{name}.update-new.{}.{seq}", std::process::id())))
}

fn clean_deleted_suffix(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_suffix(" (deleted)") {
        PathBuf::from(stripped)
    } else {
        path
    }
}

fn install_targets() -> Result<Vec<(String, PathBuf)>> {
    let exe = env::current_exe().context("failed to determine current executable path")?;
    let exe = clean_deleted_suffix(fs::canonicalize(&exe).unwrap_or(exe));
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("executable has no parent directory"))?
        .to_path_buf();
    let mut targets = vec![(TOOLS_BIN.to_string(), exe)];
    let statusline = dir.join(STATUSLINE_BIN);
    if statusline.is_file() {
        targets.push((STATUSLINE_BIN.to_string(), statusline));
    }
    Ok(targets)
}

pub fn apply_update(paths: &AppPaths, release: &Release) -> Result<ApplyReport> {
    let fetcher = Fetcher::new(paths)?;
    let sums_asset = find_asset(release, CHECKSUMS_ASSET)?;
    let sums_text = String::from_utf8(
        fetcher.get_bytes_bounded(&sums_asset.browser_download_url, MAX_META_BYTES)?,
    )
    .context("checksum file is not valid UTF-8")?;
    let sums = parse_sha256sums(&sums_text);

    let mut staged_items: Vec<(String, PathBuf, PathBuf)> = Vec::new();
    for (bin, target) in install_targets()? {
        let name = asset_name(&bin)?;
        let asset = find_asset(release, &name)?;
        let expected = sums
            .get(&name)
            .ok_or_else(|| anyhow!("{CHECKSUMS_ASSET} has no entry for {name}"))?;
        let staged = staged_path(&target)?;
        if let Err(err) = fetcher.download_to_staged_with_sha256(
            &asset.browser_download_url,
            &staged,
            expected,
            &name,
        ) {
            for (_, _, prev_staged) in &staged_items {
                let _ = fs::remove_file(prev_staged);
            }
            return Err(err);
        }
        staged_items.push((bin, target, staged));
    }

    let mut backups: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut updated = Vec::new();
    for (bin, target, staged) in &staged_items {
        let backup = staged_path(target)?;
        if target.exists() {
            let _ = fs::hard_link(target, &backup).or_else(|_| fs::copy(target, &backup).map(|_| ()));
            if backup.exists() {
                backups.push((target.clone(), backup));
            }
        }
        if let Err(err) = fs::rename(staged, target)
            .with_context(|| format!("failed to replace {}", target.display()))
        {
            for (_, _, rem_staged) in &staged_items {
                let _ = fs::remove_file(rem_staged);
            }
            for (orig, bak) in backups.into_iter().rev() {
                let _ = fs::rename(&bak, &orig);
            }
            return Err(err);
        }
        if bin == TOOLS_BIN {
            ensure_short_alias_symlink(target);
        }
        updated.push(bin.clone());
    }

    for (_, bak) in backups {
        let _ = fs::remove_file(bak);
    }

    Ok(ApplyReport {
        tag: release.tag_name.clone(),
        updated,
    })
}

fn ensure_short_alias_symlink(tools_binary: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let Some(dir) = tools_binary.parent() else {
            return;
        };
        let Some(target_name) = tools_binary.file_name() else {
            return;
        };
        let alias_path = dir.join(SHORT_CLI_ALIAS);
        if alias_path == tools_binary {
            return;
        }
        match fs::symlink_metadata(&alias_path) {
            Ok(meta) if !meta.file_type().is_symlink() => return,
            _ => {}
        }
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_alias = dir.join(format!(".{SHORT_CLI_ALIAS}.tmp.{}.{seq}", std::process::id()));
        if symlink(target_name, &tmp_alias).is_ok()
            && fs::rename(&tmp_alias, &alias_path).is_err()
        {
            let _ = fs::remove_file(&tmp_alias);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tools_binary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_prefix_and_suffix() {
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3, None)));
        assert_eq!(
            parse_semver("0.10.0-rc1"),
            Some((0, 10, 0, Some("rc1".to_string())))
        );
        assert_eq!(parse_semver("latest"), None);
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("0.10.0", "0.10.0-rc1"));
        assert!(!is_newer("0.10.0-rc1", "0.10.0"));
        assert!(!is_newer("v0.1.0", "0.2.0"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("latest", "0.2.0"));
        assert_eq!(
            clean_deleted_suffix(PathBuf::from("/usr/local/bin/agy-tools (deleted)")),
            PathBuf::from("/usr/local/bin/agy-tools")
        );
    }

    #[test]
    fn parses_sha256sums_with_binary_marker() {
        let hash = "a".repeat(64);
        let text = format!(
            "{hash}  agy-tools-linux-x86_64\n{hash} *agy-statusline-linux-x86_64\nbad line\n"
        );
        let map = parse_sha256sums(&text);
        assert_eq!(map.len(), 2);
        assert_eq!(map["agy-tools-linux-x86_64"], hash);
        assert_eq!(map["agy-statusline-linux-x86_64"], hash);
    }

    #[test]
    fn find_asset_reports_missing_name() {
        let release = Release {
            tag_name: "v1.0.0".to_string(),
            assets: vec![ReleaseAsset {
                name: "SHA256SUMS.txt".to_string(),
                browser_download_url: "http://example/sums".to_string(),
            }],
        };
        assert!(find_asset(&release, CHECKSUMS_ASSET).is_ok());
        assert!(find_asset(&release, "agy-tools-linux-x86_64").is_err());
    }

    #[test]
    fn install_replaces_target_and_manages_short_alias_symlink() {
        let dir = std::env::temp_dir().join(format!("agy-update-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("agy-tools");
        fs::write(&target, b"old").unwrap();

        let payload = b"new-binary";
        crate::fs_atomic::write_atomic(&target, payload, crate::fs_atomic::WriteMode::Executable)
            .unwrap();
        assert_eq!(fs::read(&target).unwrap(), payload);
        assert!(!staged_path(&target).unwrap().exists());

        ensure_short_alias_symlink(&target);
        let alias = dir.join(SHORT_CLI_ALIAS);
        assert!(fs::symlink_metadata(&alias)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_link(&alias).unwrap(), PathBuf::from("agy-tools"));

        fs::remove_file(&alias).unwrap();
        fs::write(&alias, b"unrelated-user-binary").unwrap();
        ensure_short_alias_symlink(&target);
        assert!(!fs::symlink_metadata(&alias)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&alias).unwrap(), b"unrelated-user-binary");

        let _ = fs::remove_dir_all(&dir);
    }
}
