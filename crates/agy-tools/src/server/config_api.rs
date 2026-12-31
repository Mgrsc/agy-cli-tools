use super::AppState;
use crate::agyconfig::{
    delete_mcp, delete_skill, env_view, list_backups, list_mcp, list_plugins, list_skills,
    patch_env, patch_settings, read_rules, read_settings_raw, read_skill, restore_backup, set_mcp_enabled,
    set_shell_hook, settings_view, shell_hook_status, write_settings_raw, ShellHookStatus, upsert_mcp, write_rules, write_skill, BackupEntry, BackupKind, ConfigPaths,
    EnvVarView, McpServerView, McpUpsert, PluginInfo, RulesView, SkillInfo,
};
use crate::compact_tune::{
    analyze_compact, apply_strategy, mark_manual_override, update_auto_tune, CompactAnalysis,
    COMPACT_ENV_VAR,
};
use crate::db::open_stats_db;
use axum::extract::{ConnectInfo, Path as AxumPath, Query, Request, State};
use axum::http::uri::Authority;
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<Value>)>;

const PROXY_HEADERS: &[&str] = &[
    "x-forwarded-for",
    "forwarded",
    "x-real-ip",
    "cf-connecting-ip",
    "via",
];
const CGNAT_FIRST_OCTET: u8 = 100;
const CGNAT_SECOND_OCTET_MASK: u8 = 0xc0;
const CGNAT_SECOND_OCTET_BITS: u8 = 0x40;
const IPV6_ULA_MASK: u16 = 0xfe00;
const IPV6_ULA_PREFIX: u16 = 0xfc00;
const IPV6_LINK_LOCAL_MASK: u16 = 0xffc0;
const IPV6_LINK_LOCAL_PREFIX: u16 = 0xfe80;

fn bad_request(e: anyhow::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": format!("{e:#}") })),
    )
}

fn forbidden(message: &str) -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": message }))).into_response()
}

fn cfg(state: &AppState) -> ConfigPaths {
    ConfigPaths::from_app(&state.paths)
}

fn is_private_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (o[0] == CGNAT_FIRST_OCTET && o[1] & CGNAT_SECOND_OCTET_MASK == CGNAT_SECOND_OCTET_BITS)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_peer(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || first & IPV6_ULA_MASK == IPV6_ULA_PREFIX
                || first & IPV6_LINK_LOCAL_MASK == IPV6_LINK_LOCAL_PREFIX
        }
    }
}

fn parse_authority_strict(raw: &str) -> Option<(String, Option<u16>)> {
    if raw.contains('@') || raw.contains('/') || raw.contains('\\') || raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let close = rest.find(']')?;
        let after = &rest[close + 1..];
        if !after.is_empty() && !after.starts_with(':') {
            return None;
        }
    }
    let auth: Authority = raw.parse().ok()?;
    let host = auth.host().trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some((host, auth.port_u16()))
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

pub(super) fn host_allowed(host_header: &str, bound_host: &str, bound_port: u16) -> bool {
    let Some((req_host, req_port)) = parse_authority_strict(host_header) else {
        return false;
    };
    let effective_port = req_port.unwrap_or(80);
    if effective_port != bound_port {
        return false;
    }
    let bound_norm = bound_host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if is_loopback_host(&req_host) {
        return true;
    }
    if matches!(bound_norm.as_str(), "0.0.0.0" | "::") {
        return req_host.parse::<IpAddr>().map(is_private_peer).unwrap_or(false);
    }
    req_host == bound_norm
}

pub(super) fn origin_allowed(origin: &str, host: &str) -> bool {
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    let Some(authority) = authority else {
        return false;
    };
    let (Some((orig_host, orig_port)), Some((req_host, req_port))) =
        (parse_authority_strict(authority), parse_authority_strict(host))
    else {
        return false;
    };
    orig_host == req_host && orig_port == req_port
}

pub(super) async fn security_guard(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    let is_api = path.starts_with("/api/");

    if let Some(host_val) = req.headers().get(header::HOST) {
        let host_ok = host_val
            .to_str()
            .map(|h| host_allowed(h, &state.bound_host, state.bound_port))
            .unwrap_or(false);
        if !host_ok {
            return forbidden("invalid Host header");
        }
    } else if is_api {
        return forbidden("missing Host header");
    }

    if is_api && path != "/api/health" {
        if !is_private_peer(peer.ip()) {
            return forbidden("API is only available from loopback or private networks");
        }
        if PROXY_HEADERS.iter().any(|h| req.headers().contains_key(*h)) {
            return forbidden("API is not available through a reverse proxy");
        }
    }

    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe {
        if let Some(fetch_site) = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
        {
            if !matches!(fetch_site, "same-origin" | "none") {
                return forbidden("cross-site write requests are not allowed");
            }
        }
        if let Some(origin) = req.headers().get(header::ORIGIN) {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            let allowed = origin
                .to_str()
                .map(|o| origin_allowed(o, host))
                .unwrap_or(false);
            if !allowed {
                return forbidden("cross-origin write requests are not allowed");
            }
        }
    }
    next.run(req).await
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/agyconfig/settings", get(get_settings).patch(patch_settings_api))
        .route("/api/agyconfig/settings/raw", get(get_settings_raw).put(put_settings_raw))
        .route("/api/agyconfig/env", get(get_env).put(put_env))
        .route("/api/agyconfig/compact/analysis", get(get_compact_analysis))
        .route("/api/agyconfig/compact/apply", post(post_compact_apply))
        .route("/api/agyconfig/compact/autotune", put(put_compact_autotune))
        .route("/api/agyconfig/shell", get(get_shell).post(post_shell))
        .route("/api/agyconfig/rules", get(get_rules).put(put_rules))
        .route("/api/agyconfig/mcp", get(get_mcp))
        .route("/api/agyconfig/mcp/{name}", put(put_mcp).delete(delete_mcp_api))
        .route("/api/agyconfig/mcp/{name}/enabled", put(put_mcp_enabled))
        .route("/api/agyconfig/skills", get(get_skills))
        .route("/api/agyconfig/skill", get(get_skill))
        .route("/api/agyconfig/skills/{name}", put(put_skill).delete(delete_skill_api))
        .route("/api/agyconfig/plugins", get(get_plugins))
        .route("/api/agyconfig/backups", get(get_backups))
        .route("/api/agyconfig/backups/restore", post(post_restore))
}

async fn get_settings(State(state): State<Arc<AppState>>) -> ApiResult<Value> {
    settings_view(&cfg(&state)).map(Json).map_err(bad_request)
}

async fn patch_settings_api(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Map<String, Value>>,
) -> ApiResult<Value> {
    let paths = cfg(&state);
    patch_settings(&paths, &body).map_err(bad_request)?;
    settings_view(&paths).map(Json).map_err(bad_request)
}

async fn get_settings_raw(State(state): State<Arc<AppState>>) -> ApiResult<Value> {
    let content = read_settings_raw(&cfg(&state)).map_err(bad_request)?;
    Ok(Json(json!({ "content": content })))
}

async fn put_settings_raw(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ContentBody>,
) -> ApiResult<Value> {
    let paths = cfg(&state);
    write_settings_raw(&paths, &body.content).map_err(bad_request)?;
    let content = read_settings_raw(&paths).map_err(bad_request)?;
    Ok(Json(json!({ "content": content })))
}

async fn get_env(State(state): State<Arc<AppState>>) -> ApiResult<Vec<EnvVarView>> {
    env_view(&cfg(&state)).map(Json).map_err(bad_request)
}

async fn put_env(
    State(state): State<Arc<AppState>>,
    Json(body): Json<BTreeMap<String, Option<String>>>,
) -> ApiResult<Vec<EnvVarView>> {
    let paths = cfg(&state);
    patch_env(&paths, &body).map_err(bad_request)?;
    if body.contains_key(COMPACT_ENV_VAR) {
        mark_manual_override(&paths).map_err(bad_request)?;
    }
    env_view(&paths).map(Json).map_err(bad_request)
}

async fn get_compact_analysis(State(state): State<Arc<AppState>>) -> ApiResult<CompactAnalysis> {
    let db_path = state.paths.stats_db.clone();
    let paths = cfg(&state);
    tokio::task::spawn_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        analyze_compact(&conn, &paths)
    })
    .await
    .map_err(|e| bad_request(anyhow::anyhow!("compact analysis task failed: {e}")))?
    .map(Json)
    .map_err(bad_request)
}

#[derive(Deserialize)]
struct CompactApplyBody {
    strategy: String,
}

async fn post_compact_apply(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CompactApplyBody>,
) -> ApiResult<CompactAnalysis> {
    let db_path = state.paths.stats_db.clone();
    let paths = cfg(&state);
    let strategy = body.strategy;
    tokio::task::spawn_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        apply_strategy(&conn, &paths, &strategy)
    })
    .await
    .map_err(|e| bad_request(anyhow::anyhow!("compact apply task failed: {e}")))?
    .map(Json)
    .map_err(bad_request)
}

#[derive(Deserialize)]
struct CompactAutoTuneBody {
    enabled: bool,
    #[serde(default)]
    strategy: Option<String>,
}

async fn put_compact_autotune(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CompactAutoTuneBody>,
) -> ApiResult<CompactAnalysis> {
    let db_path = state.paths.stats_db.clone();
    let paths = cfg(&state);
    let enabled = body.enabled;
    let strategy = body.strategy;
    tokio::task::spawn_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        update_auto_tune(&conn, &paths, enabled, strategy.as_deref())
    })
    .await
    .map_err(|e| bad_request(anyhow::anyhow!("compact autotune task failed: {e}")))?
    .map(Json)
    .map_err(bad_request)
}

async fn get_shell(State(state): State<Arc<AppState>>) -> Json<Vec<ShellHookStatus>> {
    Json(shell_hook_status(&cfg(&state)))
}

#[derive(Deserialize)]
struct ShellBody {
    install: bool,
}

async fn post_shell(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ShellBody>,
) -> ApiResult<Vec<ShellHookStatus>> {
    let paths = cfg(&state);
    set_shell_hook(&paths, body.install).map_err(bad_request)?;
    Ok(Json(shell_hook_status(&paths)))
}

#[derive(Deserialize)]
struct ContentBody {
    content: String,
}

async fn get_rules(State(state): State<Arc<AppState>>) -> ApiResult<RulesView> {
    read_rules(&cfg(&state)).map(Json).map_err(bad_request)
}

async fn put_rules(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ContentBody>,
) -> ApiResult<RulesView> {
    let paths = cfg(&state);
    write_rules(&paths, &body.content).map_err(bad_request)?;
    read_rules(&paths).map(Json).map_err(bad_request)
}

async fn get_mcp(State(state): State<Arc<AppState>>) -> ApiResult<Vec<McpServerView>> {
    list_mcp(&cfg(&state)).map(Json).map_err(bad_request)
}

async fn put_mcp(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<McpUpsert>,
) -> ApiResult<Vec<McpServerView>> {
    let paths = cfg(&state);
    upsert_mcp(&paths, &name, &body).map_err(bad_request)?;
    list_mcp(&paths).map(Json).map_err(bad_request)
}

async fn delete_mcp_api(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> ApiResult<Vec<McpServerView>> {
    let paths = cfg(&state);
    delete_mcp(&paths, &name).map_err(bad_request)?;
    list_mcp(&paths).map(Json).map_err(bad_request)
}

#[derive(Deserialize)]
struct EnabledBody {
    enabled: bool,
}

async fn put_mcp_enabled(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<EnabledBody>,
) -> ApiResult<Vec<McpServerView>> {
    let paths = cfg(&state);
    set_mcp_enabled(&paths, &name, body.enabled).map_err(bad_request)?;
    list_mcp(&paths).map(Json).map_err(bad_request)
}

async fn get_skills(State(state): State<Arc<AppState>>) -> Json<Vec<SkillInfo>> {
    Json(list_skills(&cfg(&state)))
}

#[derive(Deserialize)]
struct PathQuery {
    path: String,
}

async fn get_skill(
    State(state): State<Arc<AppState>>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Value> {
    let content = read_skill(&cfg(&state), &q.path).map_err(bad_request)?;
    Ok(Json(json!({ "content": content })))
}

async fn put_skill(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<ContentBody>,
) -> Result<Json<Vec<SkillInfo>>, (StatusCode, Json<Value>)> {
    let paths = cfg(&state);
    write_skill(&paths, &name, &body.content).map_err(bad_request)?;
    Ok(Json(list_skills(&paths)))
}

async fn delete_skill_api(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<Vec<SkillInfo>>, (StatusCode, Json<Value>)> {
    let paths = cfg(&state);
    delete_skill(&paths, &name).map_err(bad_request)?;
    Ok(Json(list_skills(&paths)))
}

async fn get_plugins(State(state): State<Arc<AppState>>) -> Json<Vec<PluginInfo>> {
    Json(list_plugins(&cfg(&state)))
}

#[derive(Deserialize)]
struct KindQuery {
    kind: BackupKind,
}

async fn get_backups(
    State(state): State<Arc<AppState>>,
    Query(q): Query<KindQuery>,
) -> ApiResult<Vec<BackupEntry>> {
    list_backups(&cfg(&state), q.kind).map(Json).map_err(bad_request)
}

#[derive(Deserialize)]
struct RestoreBody {
    kind: BackupKind,
    file: String,
}

async fn post_restore(
    State(state): State<Arc<AppState>>,
    Json(body): Json<RestoreBody>,
) -> ApiResult<Value> {
    restore_backup(&cfg(&state), body.kind, &body.file).map_err(bad_request)?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_peer_classification() {
        for ok in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.10",
            "169.254.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.5",
        ] {
            assert!(is_private_peer(ok.parse().unwrap()), "{ok} should be private");
        }
        for bad in [
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "100.63.255.255",
            "11.0.0.1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_private_peer(bad.parse().unwrap()), "{bad} should be public");
        }
    }

    #[test]
    fn origin_matching_rules() {
        assert!(origin_allowed("http://192.168.1.10:3845", "192.168.1.10:3845"));
        assert!(origin_allowed("http://127.0.0.1:3845", "127.0.0.1:3845"));
        assert!(origin_allowed("http://[::1]:3845", "[::1]:3845"));
        assert!(!origin_allowed("http://localhost:5173", "127.0.0.1:3845"));
        assert!(!origin_allowed("http://[::1]evil.com:3845", "[::1]:3845"));
        assert!(!origin_allowed("http://localhost:3845@evil.com", "localhost:3845"));
        assert!(!origin_allowed("http://evil.example", "192.168.1.10:3845"));
        assert!(!origin_allowed("http://192.168.1.10:9999", "192.168.1.10:3845"));
        assert!(!origin_allowed("http://localhost:5173", "192.168.1.10:3845"));
        assert!(!origin_allowed("null", "192.168.1.10:3845"));
        assert!(!origin_allowed("", "192.168.1.10:3845"));
    }

    #[test]
    fn host_header_defeats_dns_rebinding_and_malformed_authority() {
        assert!(host_allowed("127.0.0.1:3845", "127.0.0.1", 3845));
        assert!(host_allowed("localhost:3845", "127.0.0.1", 3845));
        assert!(host_allowed("[::1]:3845", "::1", 3845));
        assert!(!host_allowed("evil.example:3845", "127.0.0.1", 3845));
        assert!(!host_allowed("127.0.0.1:9999", "127.0.0.1", 3845));
        assert!(!host_allowed("[::1]evil.com:3845", "::1", 3845));
        assert!(!host_allowed("127.0.0.1:3845@evil.com", "127.0.0.1", 3845));
    }
}
