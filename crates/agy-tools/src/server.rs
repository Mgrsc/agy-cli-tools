use crate::accounts::{
    cleanup_stale_refresh_dirs, delete_account, import_current_agy_account, list_public_accounts,
    load_vault, read_current_agy_identity, read_last_agy_session_email, switch_account,
    update_account_settings, upsert_oauth_account, AccountPublicView,
};
use crate::advisor::{
    build_advisor_digest, detect_agy_binary, get_cached_report, now_epoch_secs, report_cache_path,
    run_agy_one_shot, save_cached_report, validate_effort, validate_model, AdvisorAnalyzeRequest,
    AdvisorDigest, AdvisorDigestRequest, AdvisorReport, AdvisorRuntime, AdvisorRuntimeStatus,
};
use crate::agyconfig::ConfigPaths;
use crate::compact_tune::run_scheduled_auto_tune;
use crate::db::open_stats_db;
use crate::indexer::{sync_all, SyncReport};
use crate::live_quota::{refresh_all_accounts, refresh_single_account};
use crate::oauth::{
    build_http_client, complete_oauth_code, has_oauth_login_credentials, PendingOAuthListener,
};
use crate::paths::AppPaths;
use crate::pricing::{ModelPrice, PricingEngine};
use crate::query::{
    get_accounts, get_filter_options, get_models, get_pricing_overview, get_projects,
    get_quota_overview, get_requests, get_session_detail, get_sessions, get_summary,
    get_timeseries, get_tool_calls, get_tools, QueryFilter,
};
use crate::service::{restart_service_no_block, service_is_running_self};
use crate::statusline::{
    get_statusline_config, render_statusline_preview, reset_statusline_config,
    save_statusline_config, PreviewRequest, PreviewResponse, StatuslineConfigResponse,
    UpdateStatuslinePayload,
};
use crate::update::{apply_update, check_update, UpdateInfo};
use crate::warmup::run_auto_warmup_with_options;
use anyhow::Result;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::middleware;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use reqwest::Client;
use rust_embed::Embed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::convert::Infallible;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc, watch, Semaphore};
use tokio_stream::wrappers::ReceiverStream;

mod config_api;
mod warmup_api;

#[derive(Embed)]
#[folder = "../../web/dist"]
struct WebAssets;

#[derive(Clone)]
struct SseMessage {
    event: String,
    data: String,
}

const MAX_SSE_CONNECTIONS: usize = 64;
const MAX_PENDING_OAUTH: usize = 8;

struct PendingOAuthEntry {
    redirect_uri: String,
    alias: Option<String>,
    created_at: i64,
    cancel_tx: watch::Sender<bool>,
}

struct AppState {
    paths: AppPaths,
    http: Client,
    pricing: RwLock<Arc<PricingEngine>>,
    sync_lock: Mutex<()>,
    pending_oauth: Mutex<HashMap<String, PendingOAuthEntry>>,
    advisor: AdvisorRuntime,
    events_tx: broadcast::Sender<SseMessage>,
    shutdown_tx: watch::Sender<bool>,
    sse_permits: Arc<Semaphore>,
    bound_host: String,
    bound_port: u16,
}

impl AppState {
    fn pricing_snapshot(&self) -> Arc<PricingEngine> {
        Arc::clone(&self.pricing.read().unwrap_or_else(|e| e.into_inner()))
    }
}

async fn run_blocking<T, F>(f: F) -> Result<T, (StatusCode, Json<serde_json::Value>)>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| api_err(e.into()))?
        .map_err(api_err)
}

#[derive(Deserialize, Default)]
struct CommonQuery {
    range: Option<String>,
    from_ts: Option<i64>,
    to_ts: Option<i64>,
    project: Option<String>,
    model: Option<String>,
    account: Option<String>,
    conversation_id: Option<String>,
    granularity: Option<String>,
    limit: Option<usize>,
    page: Option<usize>,
    page_size: Option<usize>,
    search: Option<String>,
    status: Option<String>,
    sort: Option<String>,
    include_subagents: Option<bool>,
    hours: Option<i64>,
    tool: Option<String>,
    only_errors: Option<bool>,
}

impl From<&CommonQuery> for QueryFilter {
    fn from(q: &CommonQuery) -> Self {
        Self {
            range: q.range.clone(),
            from_ts: q.from_ts,
            to_ts: q.to_ts,
            project: q.project.clone(),
            model: q.model.clone(),
            account: q.account.clone(),
            conversation_id: q.conversation_id.clone(),
        }
    }
}

#[derive(Deserialize)]
struct SetPricePayload {
    model: String,
    price: ModelPrice,
}

#[derive(Deserialize, Default)]
struct ImportAccountPayload {
    alias: Option<String>,
}

#[derive(Deserialize, Default)]
struct StartOAuthPayload {
    alias: Option<String>,
}

#[derive(Deserialize)]
struct CompleteOAuthPayload {
    callback_url: String,
    #[serde(default)]
    alias: Option<String>,
}

#[derive(Deserialize)]
struct SwitchAccountPayload {
    account: String,
}

#[derive(Deserialize, Default)]
struct RefreshQuotaPayload {
    account: Option<String>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

#[derive(Deserialize, Default)]
struct PatchAccountPayload {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    alias: Option<Option<String>>,
    #[serde(default)]
    auto_warmup: Option<bool>,
}

#[derive(Serialize)]
struct VaultQuotaSummary {
    total_accounts: usize,
    active_email: Option<String>,
    active_alias: Option<String>,
    avg_gemini_pro_pct: Option<f64>,
    avg_gemini_flash_pct: Option<f64>,
    avg_claude_pct: Option<f64>,
    avg_image_pct: Option<f64>,
    recommended_id: Option<String>,
    recommended_email: Option<String>,
    recommended_alias: Option<String>,
    auto_warmup_count: usize,
}

#[derive(Serialize)]
struct VaultOverviewResponse {
    active_email: Option<String>,
    last_session_email: Option<String>,
    oauth_configured: bool,
    accounts: Vec<AccountPublicView>,
    summary: VaultQuotaSummary,
}

#[derive(Serialize, Deserialize)]
struct RuntimeServerState {
    pid: u32,
    host: String,
    port: u16,
    url: String,
    started_at: u64,
}

struct ServerStateGuard {
    path: PathBuf,
    pid: u32,
}

impl ServerStateGuard {
    fn create(path: &Path, host: &str, port: u16) -> Option<Self> {
        let pid = std::process::id();
        let url_host = match host {
            "0.0.0.0" => "127.0.0.1".to_string(),
            "::" | "[::]" => "[::1]".to_string(),
            other => match other.parse::<IpAddr>() {
                Ok(IpAddr::V6(_)) => format!("[{other}]"),
                _ => other.to_string(),
            },
        };
        let started_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let payload = RuntimeServerState {
            pid,
            host: host.to_string(),
            port,
            url: format!("http://{url_host}:{port}"),
            started_at,
        };
        let bytes = serde_json::to_vec_pretty(&payload).ok()?;
        crate::fs_atomic::write_atomic_private(path, &bytes).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            pid,
        })
    }
}

impl Drop for ServerStateGuard {
    fn drop(&mut self) {
        let matches_self = fs::read_to_string(&self.path)
            .ok()
            .and_then(|raw| serde_json::from_str::<RuntimeServerState>(&raw).ok())
            .map(|st| st.pid == self.pid)
            .unwrap_or(false);
        if matches_self {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub async fn run_server(paths: AppPaths, host: String, port: u16) -> Result<()> {
    cleanup_stale_refresh_dirs();
    let server_state_path = paths.server_state.clone();
    {
        let mut conn = open_stats_db(&paths.stats_db)?;
        let report = sync_all(&mut conn, &paths)?;
        println!(
            "Initial sync complete: {} files scanned ({} updated, {} requests) in {}ms",
            report.scanned_files, report.updated_files, report.new_requests, report.duration_ms
        );
    }

    let bind_ip: IpAddr = host
        .trim_matches(|c| c == '[' || c == ']')
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid bind host `{host}`: {e}"))?;
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(bind_ip, port)).await?;
    let actual_addr = listener.local_addr()?;
    let actual_port = actual_addr.port();

    let (events_tx, _) = broadcast::channel::<SseMessage>(64);
    let (shutdown_tx, _) = watch::channel(false);
    let http = build_http_client()?;
    let state = Arc::new(AppState {
        pricing: RwLock::new(Arc::new(PricingEngine::load(&paths))),
        paths,
        http,
        sync_lock: Mutex::new(()),
        pending_oauth: Mutex::new(HashMap::new()),
        advisor: AdvisorRuntime::default(),
        events_tx,
        shutdown_tx: shutdown_tx.clone(),
        sse_permits: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
        bound_host: host.clone(),
        bound_port: actual_port,
    });

    let bg_state = Arc::clone(&state);
    let mut bg_shutdown = shutdown_tx.subscribe();
    let sync_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = bg_shutdown.changed() => break,
                _ = interval.tick() => {}
            }
            if *bg_shutdown.borrow() {
                break;
            }
            let st = Arc::clone(&bg_state);
            let res = tokio::task::spawn_blocking(move || run_sync_locked(&st)).await;
            if let Ok(Ok(report)) = res {
                if report.new_requests > 0 || report.quota_rows_added > 0 {
                    if let Ok(msg) = serde_json::to_string(&report) {
                        let _ = bg_state.events_tx.send(SseMessage {
                            event: "sync".to_string(),
                            data: msg,
                        });
                    }
                }
            }
        }
    });

    let quota_bg = Arc::clone(&state);
    let mut quota_shutdown = shutdown_tx.subscribe();
    let quota_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(300));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = quota_shutdown.changed() => break,
                _ = interval.tick() => {}
            }
            if *quota_shutdown.borrow() {
                break;
            }
            let has_accounts = load_vault(&quota_bg.paths)
                .map(|v| !v.accounts.is_empty())
                .unwrap_or(false);
            if has_accounts {
                if let Ok(outcomes) = refresh_all_accounts(&quota_bg.http, &quota_bg.paths).await {
                    if !outcomes.is_empty() {
                        let _ = quota_bg.events_tx.send(SseMessage {
                            event: "accounts".to_string(),
                            data: json!({ "kind": "quota_refresh", "count": outcomes.len() })
                                .to_string(),
                        });
                    }
                }
            }
        }
    });

    let warmup_bg = Arc::clone(&state);
    let mut warmup_shutdown = shutdown_tx.subscribe();
    let warmup_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(300));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = warmup_shutdown.changed() => break,
                _ = interval.tick() => {}
            }
            if *warmup_shutdown.borrow() {
                break;
            }
            if let Ok(events) =
                run_auto_warmup_with_options(&warmup_bg.http, &warmup_bg.paths, true).await
            {
                if !events.is_empty() {
                    for ev in &events {
                        let status = if ev.triggered { "triggered" } else { "failed" };
                        eprintln!(
                            "auto-warmup {status}: {} ({}) - {}",
                            ev.email, ev.model, ev.message
                        );
                    }
                    let _ = warmup_bg.events_tx.send(SseMessage {
                        event: "accounts".to_string(),
                        data: json!({ "kind": "warmup", "count": events.len() }).to_string(),
                    });
                }
            }
        }
    });

    let compact_bg = Arc::clone(&state);
    let mut compact_shutdown = shutdown_tx.subscribe();
    let compact_tune_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(120),
            Duration::from_secs(21_600),
        );
        loop {
            tokio::select! {
                _ = compact_shutdown.changed() => break,
                _ = interval.tick() => {}
            }
            if *compact_shutdown.borrow() {
                break;
            }
            let paths = compact_bg.paths.clone();
            if let Ok(Ok(Some(applied))) =
                tokio::task::spawn_blocking(move || run_scheduled_auto_tune(&paths)).await
            {
                let _ = compact_bg.events_tx.send(SseMessage {
                    event: "compact_autotune".to_string(),
                    data: json!({ "value": applied }).to_string(),
                });
            }
        }
    });

    let app = Router::new()
        .route("/api/health", get(api_health))
        .route("/api/update/check", get(api_update_check))
        .route("/api/update/apply", post(api_update_apply))
        .route("/api/sync", post(api_sync))
        .route("/api/events", get(api_events))
        .route("/api/filters", get(api_filters))
        .route("/api/summary", get(api_summary))
        .route("/api/timeseries", get(api_timeseries))
        .route("/api/models", get(api_models))
        .route("/api/projects", get(api_projects))
        .route("/api/accounts", get(api_accounts))
        .route("/api/sessions", get(api_sessions))
        .route("/api/sessions/{id}", get(api_session_detail))
        .route("/api/requests", get(api_requests))
        .route("/api/tools", get(api_tools))
        .route("/api/tools/calls", get(api_tool_calls))
        .route("/api/quota", get(api_quota))
        .route("/api/advisor/digest", get(api_advisor_digest))
        .route("/api/advisor/status", get(api_advisor_status))
        .route("/api/advisor/reports/{id}", get(api_advisor_report_get))
        .route("/api/advisor/analyze", post(api_advisor_analyze))
        .route("/api/advisor/cancel", post(api_advisor_cancel))
        .route("/api/pricing", get(api_pricing_list))
        .route("/api/pricing/sync", post(api_pricing_sync))
        .route("/api/pricing/custom", post(api_pricing_set))
        .route("/api/pricing/custom/{model}", delete(api_pricing_delete))
        .route("/api/vault/accounts", get(api_vault_list))
        .route("/api/vault/import", post(api_vault_import))
        .route("/api/vault/oauth/start", post(api_vault_oauth_start))
        .route("/api/vault/oauth/callback", post(api_vault_oauth_callback))
        .route("/api/vault/switch", post(api_vault_switch))
        .route("/api/vault/refresh", post(api_vault_refresh))
        .route("/api/vault/warmup", post(api_vault_warmup))
        .route("/api/vault/accounts/{id}", patch(api_vault_patch))
        .route("/api/vault/accounts/{id}", delete(api_vault_delete))
        .route("/api/statusline/config", get(api_statusline_get))
        .route("/api/statusline/config", put(api_statusline_put))
        .route("/api/statusline/reset", post(api_statusline_reset))
        .route("/api/statusline/preview", post(api_statusline_preview))
        .merge(config_api::routes())
        .merge(warmup_api::routes())
        .fallback(serve_spa)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            config_api::security_guard,
        ))
        .with_state(state);

    let _server_state_guard = ServerStateGuard::create(&server_state_path, &host, actual_port);
    println!("agy-tools dashboard listening on http://{actual_addr}");
    let signal_shutdown_tx = shutdown_tx.clone();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
        .with_graceful_shutdown(async move {
            wait_for_shutdown_signal().await;
            let _ = signal_shutdown_tx.send(true);
        })
        .await?;

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        let _ = tokio::join!(sync_handle, quota_handle, warmup_handle, compact_tune_handle);
    })
    .await;
    println!("agy-tools server stopped cleanly");
    Ok(())
}

async fn wait_for_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

fn run_sync_locked(state: &AppState) -> Result<SyncReport> {
    let _guard = state.sync_lock.lock().unwrap();
    let mut conn = open_stats_db(&state.paths.stats_db)?;
    sync_all(&mut conn, &state.paths)
}

fn api_err(e: anyhow::Error) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

fn broadcast_accounts(state: &AppState, kind: &str) {
    let _ = state.events_tx.send(SseMessage {
        event: "accounts".to_string(),
        data: json!({ "kind": kind }).to_string(),
    });
}

fn avg_opt(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        None
    } else {
        Some(vals.iter().sum::<f64>() / vals.len() as f64)
    }
}

fn build_vault_summary(
    accounts: &[AccountPublicView],
    active_email: Option<String>,
) -> VaultQuotaSummary {
    let mut pro_vals = Vec::new();
    let mut flash_vals = Vec::new();
    let mut claude_vals = Vec::new();
    let mut image_vals = Vec::new();

    let mut best_score = -1.0_f64;
    let mut best_acc: Option<&AccountPublicView> = None;

    for acc in accounts {
        let Some(ref q) = acc.quota else {
            continue;
        };
        if q.last_error.is_some() {
            continue;
        }

        let cat_avg = |cat: &str| -> Option<f64> {
            let items: Vec<f64> = q
                .models
                .iter()
                .filter(|m| m.category == cat)
                .map(|m| m.remaining_fraction * 100.0)
                .collect();
            avg_opt(&items)
        };

        let pro = cat_avg("gemini-pro");
        let flash = cat_avg("gemini-flash");
        let claude = cat_avg("claude");
        let img = avg_opt(
            &q.image_models
                .iter()
                .map(|m| m.remaining_fraction * 100.0)
                .collect::<Vec<_>>(),
        );

        if let Some(v) = pro {
            pro_vals.push(v);
        }
        if let Some(v) = flash {
            flash_vals.push(v);
        }
        if let Some(v) = claude {
            claude_vals.push(v);
        }
        if let Some(v) = img {
            image_vals.push(v);
        }

        let mut parts = Vec::new();
        if let Some(v) = pro {
            parts.push(v);
        }
        if let Some(v) = claude {
            parts.push(v);
        }
        if let Some(v) = img {
            parts.push(v * 0.5);
        }
        if let Some(score) = avg_opt(&parts) {
            let tier_bonus = match q.subscription_tier.as_str() {
                "ULTRA" => 15.0,
                "PRO" => 8.0,
                _ => 0.0,
            };
            let total_score = score + tier_bonus;
            if total_score > best_score {
                best_score = total_score;
                best_acc = Some(acc);
            }
        }
    }

    let active_alias = active_email.as_deref().and_then(|ae| {
        accounts
            .iter()
            .find(|a| a.email.eq_ignore_ascii_case(ae))
            .and_then(|a| a.alias.clone())
    });

    VaultQuotaSummary {
        total_accounts: accounts.len(),
        active_email,
        active_alias,
        avg_gemini_pro_pct: avg_opt(&pro_vals),
        avg_gemini_flash_pct: avg_opt(&flash_vals),
        avg_claude_pct: avg_opt(&claude_vals),
        avg_image_pct: avg_opt(&image_vals),
        recommended_id: best_acc.map(|a| a.id.clone()),
        recommended_email: best_acc.map(|a| a.email.clone()),
        recommended_alias: best_acc.and_then(|a| a.alias.clone()),
        auto_warmup_count: accounts.iter().filter(|a| a.auto_warmup).count(),
    }
}

async fn api_health() -> impl IntoResponse {
    Json(json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }))
}

const UPDATE_RESTART_DELAY: Duration = Duration::from_millis(800);

async fn api_update_check(
    State(state): State<Arc<AppState>>,
) -> Result<Json<UpdateInfo>, (StatusCode, Json<serde_json::Value>)> {
    let paths = state.paths.clone();
    let (info, _) = tokio::task::spawn_blocking(move || check_update(&paths, None))
        .await
        .map_err(|e| api_err(e.into()))?
        .map_err(api_err)?;
    Ok(Json(info))
}

async fn api_update_apply(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let _update_guard = crate::fs_atomic::update_lock().try_lock().map_err(|_| {
        (
            StatusCode::CONFLICT,
            Json(json!({ "error": "an update is already in progress" })),
        )
    })?;
    let paths = state.paths.clone();
    let (report, restarting) = tokio::task::spawn_blocking(move || -> Result<_> {
        let (info, release) = check_update(&paths, None)?;
        if !info.update_available {
            anyhow::bail!("already up to date ({})", info.current_version);
        }
        let report = apply_update(&paths, &release)?;
        Ok((report, service_is_running_self()))
    })
    .await
    .map_err(|e| api_err(e.into()))?
    .map_err(api_err)?;

    if restarting {
        std::thread::spawn(|| {
            std::thread::sleep(UPDATE_RESTART_DELAY);
            let _ = restart_service_no_block();
        });
    }
    Ok(Json(json!({
        "tag": report.tag,
        "updated": report.updated,
        "restarting": restarting,
    })))
}

async fn api_sync(
    State(state): State<Arc<AppState>>,
) -> Result<Json<SyncReport>, (StatusCode, Json<serde_json::Value>)> {
    let st = Arc::clone(&state);
    let report = tokio::task::spawn_blocking(move || run_sync_locked(&st))
        .await
        .map_err(|e| api_err(e.into()))?
        .map_err(api_err)?;
    if let Ok(msg) = serde_json::to_string(&report) {
        let _ = state.events_tx.send(SseMessage {
            event: "sync".to_string(),
            data: msg,
        });
    }
    Ok(Json(report))
}

async fn api_events(State(state): State<Arc<AppState>>) -> Response {
    let Ok(permit) = Arc::clone(&state.sse_permits).try_acquire_owned() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "too many concurrent event streams" })),
        )
            .into_response();
    };
    let mut rx = state.events_tx.subscribe();
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let (tx, stream_rx) = mpsc::channel::<Result<Event, Infallible>>(32);

    tokio::spawn(async move {
        let _permit = permit;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = tx.closed() => break,
                item = rx.recv() => match item {
                    Ok(msg) => {
                        let event = Event::default().event(msg.event).data(msg.data);
                        let sent = tokio::select! {
                            _ = shutdown_rx.changed() => false,
                            res = tx.send(Ok(event)) => res.is_ok(),
                        };
                        if !sent {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    });

    Sse::new(ReceiverStream::new(stream_rx))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

async fn api_vault_list(
    State(state): State<Arc<AppState>>,
) -> Result<Json<VaultOverviewResponse>, (StatusCode, Json<serde_json::Value>)> {
    let accounts = list_public_accounts(&state.paths).map_err(api_err)?;
    let active_email = read_current_agy_identity(&state.paths).map(|i| i.email);
    let summary = build_vault_summary(&accounts, active_email.clone());
    Ok(Json(VaultOverviewResponse {
        active_email,
        last_session_email: read_last_agy_session_email(&state.paths),
        oauth_configured: has_oauth_login_credentials(),
        accounts,
        summary,
    }))
}

async fn api_vault_import(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ImportAccountPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let imported = import_current_agy_account(&state.paths, body.alias).map_err(api_err)?;
    let _ = refresh_single_account(&state.http, &state.paths, &imported.id).await;
    broadcast_accounts(&state, "import");
    Ok(Json(json!({
        "ok": true,
        "id": imported.id,
        "email": imported.email,
        "alias": imported.alias
    })))
}

async fn api_vault_oauth_start(
    State(state): State<Arc<AppState>>,
    Json(body): Json<StartOAuthPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    if !has_oauth_login_credentials() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "OAuth client secret is not configured; run `agy login` in terminal and import the account, or configure ~/.gemini/antigravity-cli/agy-tools-oauth.json"
            })),
        ));
    }
    let now = chrono::Utc::now().timestamp();
    {
        let mut map = state.pending_oauth.lock().unwrap();
        map.retain(|_, v| now - v.created_at < 300);
        if map.len() >= MAX_PENDING_OAUTH {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "too many pending OAuth login sessions" })),
            ));
        }
    }

    let listener = PendingOAuthListener::bind().await.map_err(api_err)?;
    let auth_url = listener.auth_url.clone();
    let oauth_state = listener.state.clone();
    let redirect_uri = listener.redirect_uri.clone();
    let alias = body.alias;
    let (cancel_tx, cancel_rx) = watch::channel(false);

    {
        let mut map = state.pending_oauth.lock().unwrap();
        map.insert(
            oauth_state.clone(),
            PendingOAuthEntry {
                redirect_uri,
                alias: alias.clone(),
                created_at: now,
                cancel_tx,
            },
        );
    }

    let st = Arc::clone(&state);
    let state_key = oauth_state.clone();
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    tokio::spawn(async move {
        let code_res = tokio::select! {
            _ = shutdown_rx.changed() => Err(anyhow::anyhow!("server shutting down")),
            res = listener.wait_for_code_cancellable(Duration::from_secs(300), cancel_rx) => res,
        };
        let entry = st.pending_oauth.lock().unwrap().remove(&state_key);
        if let (Ok((code, redirect_uri)), Some(_)) = (code_res, entry) {
            if let Ok(login) = complete_oauth_code(&st.http, &code, &redirect_uri).await {
                if let Ok(acc) = upsert_oauth_account(&st.paths, login, alias) {
                    let _ = refresh_single_account(&st.http, &st.paths, &acc.id).await;
                    broadcast_accounts(&st, "oauth_complete");
                }
            }
        }
    });

    Ok(Json(json!({
        "ok": true,
        "auth_url": auth_url,
        "state": oauth_state
    })))
}

async fn api_vault_oauth_callback(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CompleteOAuthPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let raw = body.callback_url.trim();
    if raw.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "callback_url is required" })),
        ));
    }

    let parsed = reqwest::Url::parse(raw)
        .or_else(|_| reqwest::Url::parse(&format!("http://127.0.0.1/oauth-callback?{raw}")))
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("invalid callback URL: {e}") })),
            )
        })?;

    let params: HashMap<String, String> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    if let Some(err) = params.get("error") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("OAuth error: {err}") })),
        ));
    }

    let code = params
        .get("code")
        .filter(|c| !c.trim().is_empty())
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "missing `code` parameter in callback URL" })),
            )
        })?;

    let state_param = params
        .get("state")
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "missing `state` parameter in callback URL" })),
            )
        })?;
    let pending = {
        let mut map = state.pending_oauth.lock().unwrap();
        map.remove(&state_param)
    }
    .ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid or expired OAuth state; please restart OAuth login" })),
        )
    })?;
    let _ = pending.cancel_tx.send(true);
    let redirect_uri = pending.redirect_uri;

    let alias = body
        .alias
        .filter(|s| !s.trim().is_empty())
        .or(pending.alias);

    let login = complete_oauth_code(&state.http, &code, &redirect_uri)
        .await
        .map_err(api_err)?;
    let acc = upsert_oauth_account(&state.paths, login, alias).map_err(api_err)?;
    let _ = refresh_single_account(&state.http, &state.paths, &acc.id).await;
    broadcast_accounts(&state, "oauth_complete");

    Ok(Json(json!({
        "ok": true,
        "id": acc.id,
        "email": acc.email,
        "alias": acc.alias
    })))
}

async fn api_vault_switch(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SwitchAccountPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let switched = switch_account(&state.http, &state.paths, &body.account)
        .await
        .map_err(api_err)?;
    broadcast_accounts(&state, "switch");
    Ok(Json(json!({
        "ok": true,
        "id": switched.id,
        "email": switched.email,
        "alias": switched.alias
    })))
}

async fn api_vault_refresh(
    State(state): State<Arc<AppState>>,
    Json(body): Json<RefreshQuotaPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let outcomes = match body.account.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(q) => vec![refresh_single_account(&state.http, &state.paths, q)
            .await
            .map_err(api_err)?],
        None => refresh_all_accounts(&state.http, &state.paths)
            .await
            .map_err(api_err)?,
    };
    broadcast_accounts(&state, "quota_refresh");
    Ok(Json(json!({
        "ok": true,
        "outcomes": outcomes
    })))
}

#[derive(Debug, Deserialize, Default)]
struct WarmupTriggerPayload {
    #[serde(default)]
    respect_schedule: bool,
}

async fn api_vault_warmup(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let respect_schedule = if body.is_empty() {
        false
    } else {
        serde_json::from_slice::<WarmupTriggerPayload>(&body)
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("invalid warmup request body: {e}") })),
                )
            })?
            .respect_schedule
    };
    let events = run_auto_warmup_with_options(&state.http, &state.paths, respect_schedule)
        .await
        .map_err(api_err)?;
    if !events.is_empty() {
        broadcast_accounts(&state, "warmup");
    }
    Ok(Json(json!({
        "ok": true,
        "events": events
    })))
}

async fn api_vault_patch(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<PatchAccountPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let updated = update_account_settings(&state.paths, &id, body.alias, body.auto_warmup)
        .map_err(api_err)?;
    broadcast_accounts(&state, "update");
    Ok(Json(json!({
        "ok": true,
        "id": updated.id,
        "email": updated.email,
        "alias": updated.alias,
        "auto_warmup": updated.auto_warmup
    })))
}

async fn api_vault_delete(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let removed = delete_account(&state.paths, &id).map_err(api_err)?;
    broadcast_accounts(&state, "delete");
    Ok(Json(json!({
        "ok": true,
        "id": removed.id,
        "email": removed.email
    })))
}

async fn api_filters(
    State(state): State<Arc<AppState>>,
) -> Result<Json<crate::query::FilterOptions>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let opts = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_filter_options(&conn)
    })
    .await?;
    Ok(Json(opts))
}

async fn api_summary(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<crate::query::SummaryStats>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_summary(&conn, &filter, &pricing)
    })
    .await?;
    Ok(Json(data))
}

async fn api_timeseries(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::TimeSeriesPoint>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let gran = q.granularity.unwrap_or_else(|| "day".to_string());
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_timeseries(&conn, &filter, &pricing, &gran)
    })
    .await?;
    Ok(Json(data))
}

async fn api_models(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::ModelRow>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_models(&conn, &filter, &pricing)
    })
    .await?;
    Ok(Json(data))
}

async fn api_projects(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::ProjectRow>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_projects(&conn, &filter, &pricing)
    })
    .await?;
    Ok(Json(data))
}

async fn api_accounts(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::AccountRow>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_accounts(&conn, &filter, &pricing)
    })
    .await?;
    Ok(Json(data))
}

async fn api_sessions(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::SessionRow>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let limit = q.limit.unwrap_or(100);
    let include_subagents = q.include_subagents.unwrap_or(true);
    let sort = q.sort.unwrap_or_else(|| "recent".to_string());
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_sessions(&conn, &filter, &pricing, limit, include_subagents, &sort)
    })
    .await?;
    Ok(Json(data))
}

async fn api_session_detail(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let detail = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_session_detail(&conn, &id, &pricing)
    })
    .await?;
    match detail {
        Some(detail) => Ok(Json(detail).into_response()),
        None => Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "session not found" })),
        )
            .into_response()),
    }
}

async fn api_advisor_digest(
    State(state): State<Arc<AppState>>,
    Query(req): Query<AdvisorDigestRequest>,
) -> Result<Json<AdvisorDigest>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let cfg = ConfigPaths::from_app(&state.paths);
    let digest = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        build_advisor_digest(&conn, &cfg, &req)
    })
    .await?;
    Ok(Json(digest))
}

async fn api_advisor_status(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AdvisorRuntimeStatus>, (StatusCode, Json<serde_json::Value>)> {
    let advisor = state.advisor.clone();
    let cache_path = report_cache_path(&state.paths.cli_dir);
    let status = run_blocking(move || Ok(advisor.status(&cache_path))).await?;
    Ok(Json(status))
}

async fn api_advisor_report_get(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    let cache_path = report_cache_path(&state.paths.cli_dir);
    let found = run_blocking(move || Ok(get_cached_report(&cache_path, &id))).await?;
    match found {
        Some(rep) => Ok(Json(rep).into_response()),
        None => Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "advisor report not found" })),
        )
            .into_response()),
    }
}

async fn api_advisor_analyze(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AdvisorAnalyzeRequest>,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    if !req.authorized {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "explicit user authorization is required" })),
        )
            .into_response());
    }

    let effort = match validate_effort(req.effort.as_deref()) {
        Ok(e) => e,
        Err(err) => {
            return Ok((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response())
        }
    };
    let model = match validate_model(req.model.as_deref()) {
        Ok(m) => m,
        Err(err) => {
            return Ok((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response())
        }
    };

    let Some(agy_bin) = detect_agy_binary() else {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "agy CLI binary not found in PATH or ~/.local/bin" })),
        )
            .into_response());
    };

    let scope_label = match req
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(cid) => format!("session:{}", cid.chars().take(8).collect::<String>()),
        None => format!("global:{}d", req.days.unwrap_or(14)),
    };

    let (guard, cancel_rx) = match state.advisor.try_start(scope_label.clone()) {
        Ok(pair) => pair,
        Err(err) => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response())
        }
    };

    let _ = state.events_tx.send(SseMessage {
        event: "advisor".to_string(),
        data: json!({ "state": "running", "scope": scope_label }).to_string(),
    });

    let bg_state = Arc::clone(&state);
    let digest_req = AdvisorDigestRequest {
        conversation_id: req.conversation_id.clone(),
        days: req.days,
    };
    let scope_for_task = scope_label.clone();

    tokio::spawn(async move {
        let db_path = bg_state.paths.stats_db.clone();
        let cfg = ConfigPaths::from_app(&bg_state.paths);
        let cache_path = report_cache_path(&bg_state.paths.cli_dir);

        let digest_res = tokio::task::spawn_blocking(move || {
            let conn = open_stats_db(&db_path)?;
            build_advisor_digest(&conn, &cfg, &digest_req)
        })
        .await;

        let digest = match digest_res {
            Ok(Ok(d)) => d,
            Ok(Err(e)) => {
                let msg = format!("failed building digest: {e:#}");
                guard.mark_done(Some(msg.clone()));
                let _ = bg_state.events_tx.send(SseMessage {
                    event: "advisor".to_string(),
                    data: json!({ "state": "error", "error": msg }).to_string(),
                });
                return;
            }
            Err(e) => {
                let msg = format!("digest task panicked: {e}");
                guard.mark_done(Some(msg.clone()));
                let _ = bg_state.events_tx.send(SseMessage {
                    event: "advisor".to_string(),
                    data: json!({ "state": "error", "error": msg }).to_string(),
                });
                return;
            }
        };

        match run_agy_one_shot(&agy_bin, &digest, &effort, model.as_deref(), cancel_rx).await {
            Ok((ai_result, duration_ms)) => {
                let created_at = now_epoch_secs();
                let report_id = format!("{created_at}-{}", scope_for_task.replace(':', "-"));
                let report = AdvisorReport {
                    id: report_id.clone(),
                    created_at,
                    duration_ms,
                    effort,
                    model,
                    digest_bytes: digest.budget.serialized_bytes,
                    digest_est_tokens: digest.budget.est_tokens,
                    scope: digest.scope.clone(),
                    result: ai_result,
                };
                let save_err = tokio::task::spawn_blocking(move || {
                    save_cached_report(&cache_path, report).map(|_| ())
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()))
                .err();

                guard.mark_done(save_err.clone());
                let _ = bg_state.events_tx.send(SseMessage {
                    event: "advisor".to_string(),
                    data: json!({
                        "state": if save_err.is_some() { "error" } else { "done" },
                        "report_id": report_id,
                        "error": save_err,
                    })
                    .to_string(),
                });
            }
            Err(err) => {
                let msg = format!("{err:#}");
                guard.mark_done(Some(msg.clone()));
                let _ = bg_state.events_tx.send(SseMessage {
                    event: "advisor".to_string(),
                    data: json!({ "state": "error", "error": msg }).to_string(),
                });
            }
        }
    });

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "started": true, "scope": scope_label })),
    )
        .into_response())
}

async fn api_advisor_cancel(
    State(state): State<Arc<AppState>>,
) -> Json<serde_json::Value> {
    let cancelled = state.advisor.cancel();
    if cancelled {
        let _ = state.events_tx.send(SseMessage {
            event: "advisor".to_string(),
            data: json!({ "state": "cancelled" }).to_string(),
        });
    }
    Json(json!({ "cancelled": cancelled }))
}

async fn api_requests(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<crate::query::RequestsPage>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let filter = QueryFilter::from(&q);
    let page = q.page.unwrap_or(1);
    let page_size = q.page_size.unwrap_or(50);
    let search = q.search;
    let status = q.status;
    let sort = q.sort.unwrap_or_else(|| "recent".to_string());
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_requests(
            &conn,
            &filter,
            &pricing,
            page,
            page_size,
            search.as_deref(),
            status.as_deref(),
            &sort,
        )
    })
    .await?;
    Ok(Json(data))
}

async fn api_tools(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::ToolRow>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let filter = QueryFilter::from(&q);
    let limit = q.limit.unwrap_or(30);
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_tools(&conn, &filter, limit)
    })
    .await?;
    Ok(Json(data))
}

async fn api_tool_calls(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<Vec<crate::query::ToolCallItem>>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let filter = QueryFilter::from(&q);
    let tool = q.tool.unwrap_or_default();
    let only_errors = q.only_errors.unwrap_or(false);
    let limit = q.limit.unwrap_or(40);
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_tool_calls(&conn, &filter, &tool, only_errors, limit)
    })
    .await?;
    Ok(Json(data))
}

async fn api_quota(
    State(state): State<Arc<AppState>>,
    Query(q): Query<CommonQuery>,
) -> Result<Json<crate::query::QuotaOverview>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let hours = q.hours.unwrap_or(168);
    let account = q.account;
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_quota_overview(&conn, hours, account.as_deref())
    })
    .await?;
    Ok(Json(data))
}

async fn api_pricing_list(
    State(state): State<Arc<AppState>>,
) -> Result<Json<crate::query::PricingOverview>, (StatusCode, Json<serde_json::Value>)> {
    let db_path = state.paths.stats_db.clone();
    let pricing = state.pricing_snapshot();
    let data = run_blocking(move || {
        let conn = open_stats_db(&db_path)?;
        get_pricing_overview(&conn, &pricing)
    })
    .await?;
    Ok(Json(data))
}

async fn api_pricing_sync(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let paths = state.paths.clone();
    let cached = tokio::task::spawn_blocking(move || PricingEngine::sync_from_online(&paths))
        .await
        .map_err(|e| api_err(e.into()))?
        .map_err(api_err)?;
    {
        let mut guard = state.pricing.write().unwrap_or_else(|e| e.into_inner());
        let mut updated = (**guard).clone();
        updated.cached = cached.clone();
        *guard = Arc::new(updated);
    }
    Ok(Json(json!({
        "synced_at": cached.synced_at,
        "source_url": cached.source_url,
        "model_count": cached.models.len()
    })))
}

async fn api_pricing_set(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SetPricePayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let st = Arc::clone(&state);
    run_blocking(move || {
        let mut guard = st.pricing.write().unwrap_or_else(|e| e.into_inner());
        let mut updated = (**guard).clone();
        updated.set_custom_price(&st.paths, &body.model, body.price)?;
        *guard = Arc::new(updated);
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn api_pricing_delete(
    State(state): State<Arc<AppState>>,
    AxumPath(model): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let st = Arc::clone(&state);
    let removed = run_blocking(move || {
        let mut guard = st.pricing.write().unwrap_or_else(|e| e.into_inner());
        let mut updated = (**guard).clone();
        let removed = updated.remove_custom_price(&st.paths, &model)?;
        *guard = Arc::new(updated);
        Ok(removed)
    })
    .await?;
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

async fn api_statusline_get(
    State(state): State<Arc<AppState>>,
) -> Result<Json<StatuslineConfigResponse>, (StatusCode, Json<serde_json::Value>)> {
    let paths = state.paths.clone();
    let data = run_blocking(move || get_statusline_config(&paths)).await?;
    Ok(Json(data))
}

async fn api_statusline_put(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdateStatuslinePayload>,
) -> Result<Json<StatuslineConfigResponse>, (StatusCode, Json<serde_json::Value>)> {
    let paths = state.paths.clone();
    let data = run_blocking(move || save_statusline_config(&paths, body)).await?;
    Ok(Json(data))
}

async fn api_statusline_reset(
    State(state): State<Arc<AppState>>,
) -> Result<Json<StatuslineConfigResponse>, (StatusCode, Json<serde_json::Value>)> {
    let paths = state.paths.clone();
    let data = run_blocking(move || reset_statusline_config(&paths)).await?;
    Ok(Json(data))
}

async fn api_statusline_preview(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PreviewRequest>,
) -> Result<Json<PreviewResponse>, (StatusCode, Json<serde_json::Value>)> {
    let paths = state.paths.clone();
    let data = run_blocking(move || render_statusline_preview(&paths, body)).await?;
    Ok(Json(data))
}

async fn serve_spa(method: axum::http::Method, headers: axum::http::HeaderMap, uri: Uri) -> Response {
    if !matches!(method, axum::http::Method::GET | axum::http::Method::HEAD) {
        return (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response();
    }
    let raw_path = uri.path();
    if raw_path.starts_with("/api/") || raw_path == "/api" {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "API endpoint not found" })),
        )
            .into_response();
    }
    let path = raw_path.trim_start_matches('/');
    let target = if path.is_empty() { "index.html" } else { path };

    if let Some(file) = WebAssets::get(target) {
        let etag = format!("\"{}\"", hex_etag(&file.metadata.sha256_hash()));
        if headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(|v| v == etag)
            .unwrap_or(false)
        {
            return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
        }
        let mime = mime_guess::from_path(target).first_or_octet_stream();
        let cache = if target.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref().to_string()),
                (header::CACHE_CONTROL, cache.to_string()),
                (header::ETAG, etag),
            ],
            file.data,
        )
            .into_response();
    }

    if path.starts_with("assets/") {
        return (StatusCode::NOT_FOUND, "Asset not found").into_response();
    }

    if let Some(index) = WebAssets::get("index.html") {
        let etag = format!("\"{}\"", hex_etag(&index.metadata.sha256_hash()));
        if headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(|v| v == etag)
            .unwrap_or(false)
        {
            return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
        }
        return (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::CACHE_CONTROL, "no-cache".to_string()),
                (header::ETAG, etag),
            ],
            index.data,
        )
            .into_response();
    }
    (StatusCode::NOT_FOUND, "Frontend assets not built").into_response()
}

fn hex_etag(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(16);
    for b in &bytes[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
