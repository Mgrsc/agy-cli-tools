use anyhow::{anyhow, Context, Result};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const MAX_OAUTH_RESPONSE_BYTES: usize = 256 * 1024;
const OAUTH_CONN_READ_TIMEOUT: Duration = Duration::from_secs(5);

const DEFAULT_UNIFIED_CLIENT_ID: &str =
    "884354919052-36trc1jjb3tguiac32ov6cod268c5blh.apps.googleusercontent.com";
const DEFAULT_LEGACY_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
const OAUTH_CONFIG_FILE_NAME: &str = "agy-tools-oauth.json";
const OAUTH_CLIENT_ID_ENV: &str = "AGY_OAUTH_CLIENT_ID";
const OAUTH_CLIENT_SECRET_ENV: &str = "AGY_OAUTH_CLIENT_SECRET";
const OAUTH_LEGACY_CLIENT_ID_ENV: &str = "AGY_OAUTH_LEGACY_CLIENT_ID";
const OAUTH_LEGACY_CLIENT_SECRET_ENV: &str = "AGY_OAUTH_LEGACY_CLIENT_SECRET";
const OAUTH_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const OAUTH_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const OAUTH_SCOPES: &str = "openid https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile https://www.googleapis.com/auth/cclog https://www.googleapis.com/auth/experimentsandconfigs https://www.googleapis.com/auth/aicode";

#[derive(Default, Deserialize)]
struct OAuthClientConfig {
    client_id: Option<String>,
    client_secret: Option<String>,
    legacy_client_id: Option<String>,
    legacy_client_secret: Option<String>,
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn non_empty_opt(val: Option<String>) -> Option<String> {
    val.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn load_oauth_config_file() -> OAuthClientConfig {
    let path = crate::paths::AppPaths::resolve()
        .cli_dir
        .join(OAUTH_CONFIG_FILE_NAME);
    let Ok(raw) = crate::fs_atomic::read_to_string_bounded(&path, 64 * 1024) else {
        return OAuthClientConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn resolve_unified_client_id() -> String {
    let file_cfg = load_oauth_config_file();
    non_empty_env(OAUTH_CLIENT_ID_ENV)
        .or_else(|| non_empty_opt(file_cfg.client_id))
        .unwrap_or_else(|| DEFAULT_UNIFIED_CLIENT_ID.to_string())
}

fn resolve_unified_credentials() -> Result<(String, String)> {
    let file_cfg = load_oauth_config_file();
    let client_id = non_empty_env(OAUTH_CLIENT_ID_ENV)
        .or_else(|| non_empty_opt(file_cfg.client_id))
        .unwrap_or_else(|| DEFAULT_UNIFIED_CLIENT_ID.to_string());
    let client_secret = non_empty_env(OAUTH_CLIENT_SECRET_ENV)
        .or_else(|| non_empty_opt(file_cfg.client_secret))
        .ok_or_else(|| {
            anyhow!(
                "OAuth client secret is not configured; set {OAUTH_CLIENT_SECRET_ENV} or write {{\"client_secret\": \"...\"}} to ~/.gemini/antigravity-cli/{OAUTH_CONFIG_FILE_NAME}"
            )
        })?;
    Ok((client_id, client_secret))
}

fn resolve_refresh_clients() -> Result<Vec<(String, String)>> {
    let file_cfg = load_oauth_config_file();
    let mut clients = Vec::new();
    if let Some(secret) = non_empty_env(OAUTH_CLIENT_SECRET_ENV)
        .or_else(|| non_empty_opt(file_cfg.client_secret))
    {
        let id = non_empty_env(OAUTH_CLIENT_ID_ENV)
            .or_else(|| non_empty_opt(file_cfg.client_id))
            .unwrap_or_else(|| DEFAULT_UNIFIED_CLIENT_ID.to_string());
        clients.push((id, secret));
    }
    if let Some(secret) = non_empty_env(OAUTH_LEGACY_CLIENT_SECRET_ENV)
        .or_else(|| non_empty_opt(file_cfg.legacy_client_secret))
    {
        let id = non_empty_env(OAUTH_LEGACY_CLIENT_ID_ENV)
            .or_else(|| non_empty_opt(file_cfg.legacy_client_id))
            .unwrap_or_else(|| DEFAULT_LEGACY_CLIENT_ID.to_string());
        clients.push((id, secret));
    }
    if clients.is_empty() {
        return Err(anyhow!(
            "OAuth client secret is not configured; set {OAUTH_CLIENT_SECRET_ENV} or write {{\"client_secret\": \"...\"}} to ~/.gemini/antigravity-cli/{OAUTH_CONFIG_FILE_NAME}"
        ));
    }
    Ok(clients)
}

pub fn has_oauth_login_credentials() -> bool {
    resolve_unified_credentials().is_ok()
}

pub fn has_refresh_credentials() -> bool {
    resolve_refresh_clients().is_ok()
}

pub const TOKEN_REFRESH_SKEW_SECS: i64 = 600;

#[derive(Clone, Deserialize, Serialize)]
pub struct OAuthTokenResponse {
    pub access_token: String,
    #[serde(default = "default_expires_in")]
    pub expires_in: i64,
    #[serde(default = "default_token_type")]
    pub token_type: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
}

impl fmt::Debug for OAuthTokenResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthTokenResponse")
            .field("access_token", &"[REDACTED]")
            .field("expires_in", &self.expires_in)
            .field("token_type", &self.token_type)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "[REDACTED]"))
            .field("id_token", &self.id_token.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

fn default_expires_in() -> i64 {
    3599
}

fn default_token_type() -> String {
    "Bearer".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UserInfo {
    pub email: String,
    pub name: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
}

impl UserInfo {
    pub fn display_name(&self) -> Option<String> {
        if let Some(name) = &self.name {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        match (&self.given_name, &self.family_name) {
            (Some(g), Some(f)) => Some(format!("{} {}", g.trim(), f.trim()).trim().to_string()),
            (Some(g), None) => Some(g.trim().to_string()),
            (None, Some(f)) => Some(f.trim().to_string()),
            (None, None) => None,
        }
    }
}

#[derive(Clone)]
pub struct OAuthLoginResult {
    pub email: String,
    pub name: Option<String>,
    pub access_token: String,
    pub refresh_token: String,
    pub expiry_ts: i64,
    pub id_token: Option<String>,
    pub token_type: String,
}

impl fmt::Debug for OAuthLoginResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthLoginResult")
            .field("email", &self.email)
            .field("name", &self.name)
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("expiry_ts", &self.expiry_ts)
            .field("id_token", &self.id_token.as_ref().map(|_| "[REDACTED]"))
            .field("token_type", &self.token_type)
            .finish()
    }
}

pub fn upstream_user_agent() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "windows",
        _ => "linux",
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "amd64",
    };
    format!("antigravity/hub/2.32.1 (aidev_client; os_type={os}; arch={arch})")
}

pub fn build_http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(upstream_user_agent())
        .build()
        .context("failed to build HTTP client")
}

fn fill_random_bytes(buf: &mut [u8]) {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if f.read_exact(buf).is_ok() {
                return;
            }
        }
    }
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    for _ in 0..4 {
        use std::hash::{BuildHasher, Hasher};
        let rs = std::collections::hash_map::RandomState::new();
        let mut h = rs.build_hasher();
        h.write_u64(nanos as u64);
        hasher.update(h.finish().to_le_bytes());
    }
    let digest = hasher.finalize();
    for (dst, src) in buf.iter_mut().zip(digest.iter().cycle()) {
        *dst = *src;
    }
}

pub fn generate_state_token() -> String {
    let mut bytes = [0u8; 24];
    fill_random_bytes(&mut bytes);
    let mut hex = String::with_capacity(4 + bytes.len() * 2);
    hex.push_str("agy-");
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn build_auth_url(redirect_uri: &str, state: &str) -> Result<String> {
    let client_id = resolve_unified_client_id();
    let url = Url::parse_with_params(
        OAUTH_AUTH_URL,
        &[
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect_uri),
            ("response_type", "code"),
            ("scope", OAUTH_SCOPES),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("include_granted_scopes", "true"),
            ("state", state),
        ],
    )
    .context("failed to build Google OAuth authorization URL")?;
    Ok(url.to_string())
}

fn encode_form_body(params: &[(&str, &str)]) -> Result<String> {
    let url = Url::parse_with_params("https://localhost/form", params)
        .context("failed to serialize form parameters")?;
    Ok(url.query().unwrap_or_default().to_string())
}

pub async fn exchange_code(
    client: &Client,
    code: &str,
    redirect_uri: &str,
) -> Result<OAuthTokenResponse> {
    let (client_id, client_secret) = resolve_unified_credentials()?;
    let body = encode_form_body(&[
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
    ])?;

    let resp = client
        .post(OAUTH_TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .context("failed to reach Google OAuth token endpoint")?;

    let status = resp.status();
    let body_text = crate::fs_atomic::read_response_text_bounded(resp, MAX_OAUTH_RESPONSE_BYTES)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Err(anyhow!("OAuth token exchange failed ({status})"));
    }

    serde_json::from_str::<OAuthTokenResponse>(&body_text)
        .context("failed to parse OAuth token exchange response")
}

pub async fn refresh_access_token(
    client: &Client,
    refresh_token: &str,
) -> Result<OAuthTokenResponse> {
    let clients = resolve_refresh_clients()?;

    let mut last_err = anyhow!("OAuth token refresh failed");
    for (idx, (client_id, client_secret)) in clients.iter().enumerate() {
        let body = encode_form_body(&[
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("refresh_token", refresh_token),
            ("grant_type", "refresh_token"),
        ])?;

        let resp = client
            .post(OAUTH_TOKEN_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .context("failed to reach Google OAuth refresh endpoint")?;

        let status = resp.status();
        let text = crate::fs_atomic::read_response_text_bounded(resp, MAX_OAUTH_RESPONSE_BYTES)
            .await
            .unwrap_or_default();
        if status.is_success() {
            return serde_json::from_str::<OAuthTokenResponse>(&text)
                .context("failed to parse OAuth refresh response");
        }

        let lower = text.to_lowercase();
        let should_fallback =
            idx == 0 && (lower.contains("unauthorized_client") || lower.contains("invalid_client"));
        last_err = anyhow!("OAuth token refresh failed ({status})");
        if !should_fallback {
            return Err(last_err);
        }
    }

    Err(last_err)
}

pub async fn fetch_user_info(client: &Client, access_token: &str) -> Result<UserInfo> {
    let resp = client
        .get(OAUTH_USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
        .context("failed to reach Google userinfo endpoint")?;

    let status = resp.status();
    let text = crate::fs_atomic::read_response_text_bounded(resp, MAX_OAUTH_RESPONSE_BYTES)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Err(anyhow!("userinfo request failed ({status})"));
    }

    serde_json::from_str::<UserInfo>(&text).context("failed to parse Google userinfo response")
}

pub async fn complete_oauth_code(
    client: &Client,
    code: &str,
    redirect_uri: &str,
) -> Result<OAuthLoginResult> {
    let token_resp = exchange_code(client, code, redirect_uri).await?;
    let refresh_token = token_resp
        .refresh_token
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("Google OAuth did not return a refresh_token; revoke app access or retry with consent")
        })?;
    let user = fetch_user_info(client, &token_resp.access_token).await?;
    let now = chrono::Utc::now().timestamp();
    let expiry_ts = now.saturating_add(token_resp.expires_in.clamp(60, 86_400 * 30));

    Ok(OAuthLoginResult {
        email: user.email.trim().to_lowercase(),
        name: user.display_name(),
        access_token: token_resp.access_token,
        refresh_token,
        expiry_ts,
        id_token: token_resp.id_token,
        token_type: if token_resp.token_type.is_empty() {
            "Bearer".to_string()
        } else {
            token_resp.token_type
        },
    })
}

pub fn try_open_browser(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

pub struct PendingOAuthListener {
    listener: TcpListener,
    pub redirect_uri: String,
    pub state: String,
    pub auth_url: String,
}

impl PendingOAuthListener {
    pub async fn bind() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .context("failed to bind local OAuth callback port")?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}/oauth-callback");
        let state = generate_state_token();
        let auth_url = build_auth_url(&redirect_uri, &state)?;
        Ok(Self {
            listener,
            redirect_uri,
            state,
            auth_url,
        })
    }

    pub async fn wait_for_code_cancellable(
        self,
        timeout: Duration,
        mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(String, String)> {
        let expected_state = self.state;
        let redirect_uri = self.redirect_uri;
        let listener = self.listener;

        let code = tokio::time::timeout(timeout, async move {
            loop {
                let (mut stream, _) = tokio::select! {
                    _ = cancel_rx.changed() => {
                        return Err(anyhow!("OAuth listener cancelled"));
                    }
                    accepted = listener.accept() => accepted?,
                };
                let mut buf = [0u8; 8192];
                let n = match tokio::time::timeout(OAUTH_CONN_READ_TIMEOUT, stream.read(&mut buf)).await {
                    Ok(Ok(n)) if n > 0 => n,
                    _ => continue,
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default();
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                if !path.starts_with("/oauth-callback") {
                    let _ = send_http_response(
                        &mut stream,
                        "404 Not Found",
                        "<html><body>Not Found</body></html>",
                    )
                    .await;
                    continue;
                }

                let parsed = match Url::parse(&format!("http://127.0.0.1{path}")) {
                    Ok(u) => u,
                    Err(_) => {
                        let _ = send_http_response(
                            &mut stream,
                            "400 Bad Request",
                            "<html><body>Invalid callback request</body></html>",
                        )
                        .await;
                        continue;
                    }
                };
                let params: HashMap<String, String> = parsed
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();

                if params.get("state").map(String::as_str) != Some(expected_state.as_str()) {
                    let _ = send_http_response(
                        &mut stream,
                        "400 Bad Request",
                        "<html><body style='font-family:sans-serif;padding:40px'><h2>Invalid State</h2><p>State parameter mismatch.</p></body></html>",
                    )
                    .await;
                    continue;
                }

                if let Some(err) = params.get("error") {
                    let safe_err = escape_html(err);
                    let _ = send_http_response(
                        &mut stream,
                        "400 Bad Request",
                        &format!(
                            "<html><body style='font-family:sans-serif;padding:40px'><h2>Authorization Failed</h2><p>{safe_err}</p></body></html>"
                        ),
                    )
                    .await;
                    return Err(anyhow!("OAuth authorization denied: {err}"));
                }

                if let Some(code) = params.get("code").filter(|c| !c.is_empty()) {
                    let _ = send_http_response(
                        &mut stream,
                        "200 OK",
                        "<html><body style='font-family:-apple-system,sans-serif;display:flex;align-items:center;justify-content:center;height:90vh;background:#0b101b;color:#f1f5f9'><div style='text-align:center;padding:32px;border-radius:20px;background:#121928;border:1px solid #1e293b'><h2 style='margin:0 0 8px'>AGY Tools Login Successful</h2><p style='color:#94a3b8;margin:0'>You can close this tab and return to AGY Tools.</p></div></body></html>",
                    )
                    .await;
                    return Ok(code.clone());
                }

                let _ = send_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "<html><body>Missing authorization code</body></html>",
                )
                .await;
            }
        })
        .await
        .map_err(|_| anyhow!("timed out waiting for OAuth browser callback"))??;

        Ok((code, redirect_uri))
    }

    pub async fn wait_for_code(self, timeout: Duration) -> Result<(String, String)> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        self.wait_for_code_cancellable(timeout, rx).await
    }
}

async fn send_http_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    body: &str,
) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_url_contains_expected_params() {
        let url = build_auth_url("http://127.0.0.1:9999/oauth-callback", "state-123").unwrap();
        assert!(url.starts_with(OAUTH_AUTH_URL));
        assert!(url.contains("access_type=offline"));
        assert!(url.contains("state=state-123"));
        assert!(url.contains("aicode"));
    }
}
