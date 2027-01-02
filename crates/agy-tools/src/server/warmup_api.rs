use super::{broadcast_accounts, AppState};
use crate::warmup::build_warmup_plan;
use crate::warmup::config::{save_warmup_config, WarmupConfig};
use crate::warmup::schedule::WarmupPlan;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Arc;

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<Value>)>;

#[derive(Debug, Serialize)]
pub struct WarmupConfigResponse {
    pub config: WarmupConfig,
    pub plan: WarmupPlan,
}

fn bad_request(message: String) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message })))
}

fn internal_err(err: anyhow::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("{err:#}") })),
    )
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/api/vault/warmup/config",
        get(get_warmup_config).put(put_warmup_config),
    )
}

async fn get_warmup_config(
    State(state): State<Arc<AppState>>,
) -> ApiResult<WarmupConfigResponse> {
    let paths = state.paths.clone();
    let (config, plan) = tokio::task::spawn_blocking(move || build_warmup_plan(&paths))
        .await
        .map_err(|e| internal_err(anyhow::anyhow!("task join failed: {e}")))?
        .map_err(internal_err)?;
    Ok(Json(WarmupConfigResponse { config, plan }))
}

async fn put_warmup_config(
    State(state): State<Arc<AppState>>,
    Json(body): Json<WarmupConfig>,
) -> ApiResult<WarmupConfigResponse> {
    if let Err(msg) = body.validate() {
        return Err(bad_request(msg));
    }
    let paths = state.paths.clone();
    let to_save = body;
    let (config, plan) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        save_warmup_config(&paths, &to_save)?;
        build_warmup_plan(&paths)
    })
    .await
    .map_err(|e| internal_err(anyhow::anyhow!("task join failed: {e}")))?
    .map_err(|e| bad_request(format!("{e:#}")))?;

    broadcast_accounts(&state, "warmup_config");
    Ok(Json(WarmupConfigResponse { config, plan }))
}
