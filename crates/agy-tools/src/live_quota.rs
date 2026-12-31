use crate::accounts::{
    ensure_fresh_token, load_vault, resolve_account_index, sync_active_cache,
    LiveQuotaSnapshot, ModelQuotaSnapshot, QuotaBucketSnapshot, QuotaGroupSnapshot, StoredAccount,
};
use crate::db::open_stats_db;
use crate::paths::AppPaths;
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const LOAD_CODE_ASSIST_ENDPOINTS: [&str; 3] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:loadCodeAssist",
    "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
];

const FETCH_MODELS_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:fetchAvailableModels",
];

const QUOTA_SUMMARY_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:retrieveUserQuotaSummary",
];

const ACCOUNT_TRACK_HEADER: &str = "X-Aicode-Account-Track";
const CONSUMER_ACCOUNT_TRACK: &str = "consumer";

#[derive(Debug, Deserialize)]
struct LoadCodeAssistResponse {
    #[serde(rename = "cloudaicompanionProject")]
    project_id: Option<String>,
    #[serde(rename = "currentTier")]
    current_tier: Option<TierInfo>,
    #[serde(rename = "paidTier")]
    paid_tier: Option<TierInfo>,
    #[serde(rename = "allowedTiers")]
    allowed_tiers: Option<Vec<TierInfo>>,
}

#[derive(Debug, Deserialize)]
struct TierInfo {
    #[serde(rename = "isDefault")]
    is_default: Option<bool>,
    id: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FetchModelsResponse {
    #[serde(default)]
    models: HashMap<String, UpstreamModelInfo>,
    #[serde(rename = "agentModelSorts", default)]
    agent_model_sorts: Vec<AgentModelSort>,
    #[serde(rename = "imageGenerationModelIds", default)]
    image_generation_model_ids: Vec<String>,
    #[serde(rename = "tieredModelIds", default)]
    tiered_model_ids: Option<HashMap<String, Vec<String>>>,
}

#[derive(Debug, Deserialize)]
struct AgentModelSort {
    #[serde(default)]
    groups: Vec<AgentModelSortGroup>,
}

#[derive(Debug, Deserialize)]
struct AgentModelSortGroup {
    #[serde(rename = "modelIds", default)]
    model_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct UpstreamModelInfo {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "quotaInfo")]
    quota_info: Option<UpstreamQuotaInfo>,
    #[serde(rename = "supportsImages")]
    supports_images: Option<bool>,
    #[serde(default)]
    disabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct UpstreamQuotaInfo {
    #[serde(rename = "remainingFraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    reset_time: Option<String>,
}

#[derive(Debug, Deserialize)]
struct QuotaSummaryResponse {
    #[serde(default)]
    groups: Vec<QuotaSummaryGroup>,
}

#[derive(Debug, Deserialize)]
struct QuotaSummaryGroup {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    buckets: Vec<QuotaSummaryBucket>,
}

#[derive(Debug, Deserialize)]
struct QuotaSummaryBucket {
    #[serde(rename = "bucketId")]
    bucket_id: Option<String>,
    window: Option<String>,
    #[serde(rename = "remainingFraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    reset_time: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefreshOutcome {
    pub account_id: String,
    pub email: String,
    pub ok: bool,
    pub error: Option<String>,
    pub quota: Option<LiveQuotaSnapshot>,
}

pub fn normalize_subscription_tier(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    if lower.contains("ultra") {
        "ULTRA".to_string()
    } else if lower.contains("pro") || lower.contains("plus") {
        "PRO".to_string()
    } else if lower.contains("enterprise") {
        "ENTERPRISE".to_string()
    } else {
        "FREE".to_string()
    }
}

pub fn normalize_window_label(window: Option<&str>, bucket_id: &str) -> String {
    let w = window.unwrap_or_default().to_lowercase();
    let b = bucket_id.to_lowercase();
    if w.contains("5h") || b.contains("5h") || w.contains("hour") || b.contains("hour") {
        "5h".to_string()
    } else if w.contains("week") || b.contains("week") || w.contains("7d") || b.contains("7d") {
        "7d".to_string()
    } else if !w.is_empty() {
        w
    } else {
        "pool".to_string()
    }
}

pub fn classify_model_category(name: &str, is_image: bool) -> String {
    if is_image {
        return "image".to_string();
    }
    let lower = name.to_lowercase();
    if lower.contains("claude") || lower.contains("gpt") || lower.contains("3p") {
        "claude".to_string()
    } else if lower.contains("flash") || lower.contains("lite") {
        "gemini-flash".to_string()
    } else if lower.contains("gemini") || lower.contains("orchestrator") {
        "gemini-pro".to_string()
    } else {
        "other".to_string()
    }
}

fn is_image_model_name(name: &str, explicit_image_ids: &HashSet<String>) -> bool {
    let lower = name.trim().to_lowercase();
    explicit_image_ids.contains(&lower) || lower.contains("image") || lower.contains("imagen")
}

fn parse_bucket_remaining(
    remaining_fraction: Option<f64>,
    reset_time: Option<&str>,
) -> Option<f64> {
    match remaining_fraction {
        Some(f) if f.is_finite() => Some(f.clamp(0.0, 1.0)),
        None => {
            if reset_time.map(|s| !s.trim().is_empty()).unwrap_or(false) {
                Some(0.0)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn match_group_for_model<'a>(
    groups: &'a [QuotaGroupSnapshot],
    model_name: &str,
) -> Option<&'a QuotaGroupSnapshot> {
    let lower = model_name.to_lowercase();
    let is_3p = lower.contains("claude") || lower.contains("gpt") || lower.contains("oss");
    if is_3p {
        return groups.iter().find(|g| {
            let gn = g.display_name.to_lowercase();
            gn.contains("claude")
                || gn.contains("3p")
                || gn.contains("gpt")
                || g.buckets.iter().any(|b| {
                    let bid = b.bucket_id.to_lowercase();
                    bid.contains("3p") || bid.contains("claude")
                })
        });
    }

    for codename in ["argon", "carbon", "neon", "helium", "hydrogen"] {
        if lower.contains(codename) {
            if let Some(g) = groups.iter().find(|g| {
                g.display_name.to_lowercase().contains(codename)
                    || g.buckets
                        .iter()
                        .any(|b| b.bucket_id.to_lowercase().contains(codename))
            }) {
                return Some(g);
            }
        }
    }

    groups.iter().find(|g| {
        let gn = g.display_name.to_lowercase();
        let not_3p = !gn.contains("claude") && !gn.contains("3p") && !gn.contains("gpt");
        let not_dedicated = !["argon", "carbon", "neon", "helium", "hydrogen"]
            .iter()
            .any(|c| gn.contains(c));
        not_3p && not_dedicated
    })
}

fn pick_strictest_bucket(group: &QuotaGroupSnapshot) -> Option<&QuotaBucketSnapshot> {
    group.buckets.iter().min_by(|a, b| {
        a.remaining_fraction
            .total_cmp(&b.remaining_fraction)
            .then_with(|| b.window.cmp(&a.window))
    })
}

async fn fetch_project_and_tier(
    client: &Client,
    access_token: &str,
) -> (Option<String>, String, String) {
    let payload = json!({ "metadata": { "ideType": "ANTIGRAVITY" } });
    for url in LOAD_CODE_ASSIST_ENDPOINTS {
        let resp = match client
            .post(url)
            .timeout(Duration::from_secs(12))
            .bearer_auth(access_token)
            .header(ACCOUNT_TRACK_HEADER, CONSUMER_ACCOUNT_TRACK)
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => continue,
        };
        if !resp.status().is_success() {
            continue;
        }
        if let Ok(data) = resp.json::<LoadCodeAssistResponse>().await {
            let raw_tier = data
                .paid_tier
                .as_ref()
                .and_then(|t| t.id.clone().or_else(|| t.name.clone()))
                .or_else(|| {
                    data.current_tier
                        .as_ref()
                        .and_then(|t| t.id.clone().or_else(|| t.name.clone()))
                })
                .or_else(|| {
                    data.allowed_tiers.as_ref().and_then(|tiers| {
                        tiers
                            .iter()
                            .find(|t| {
                                t.id.as_deref() == Some("free-tier") || t.is_default == Some(true)
                            })
                            .and_then(|t| t.id.clone().or_else(|| t.name.clone()))
                    })
                })
                .unwrap_or_else(|| "free-tier".to_string());
            let tier = normalize_subscription_tier(&raw_tier);
            return (data.project_id, tier, raw_tier);
        }
    }
    (None, "FREE".to_string(), String::new())
}

async fn fetch_quota_summary(
    client: &Client,
    access_token: &str,
    project_id: Option<&str>,
) -> Result<Vec<QuotaGroupSnapshot>, (Option<u16>, String)> {
    let payload = match project_id {
        Some(pid) if !pid.trim().is_empty() => json!({ "project": pid }),
        _ => json!({}),
    };

    let mut last_err = (None, "quota summary unavailable".to_string());
    for url in QUOTA_SUMMARY_ENDPOINTS {
        let resp = match client
            .post(url)
            .timeout(Duration::from_secs(15))
            .bearer_auth(access_token)
            .header(ACCOUNT_TRACK_HEADER, CONSUMER_ACCOUNT_TRACK)
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = (None, e.to_string());
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            last_err = (Some(status.as_u16()), truncate_err(&body));
            if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
                return Err(last_err);
            }
            continue;
        }
        if let Ok(parsed) = resp.json::<QuotaSummaryResponse>().await {
            let groups = parsed
                .groups
                .into_iter()
                .map(|g| {
                    let group_name = g.display_name.unwrap_or_else(|| "General".to_string());
                    let buckets = g
                        .buckets
                        .into_iter()
                        .filter_map(|b| {
                            let bid = b.bucket_id.unwrap_or_default();
                            let reset = b.reset_time.unwrap_or_default();
                            let frac =
                                parse_bucket_remaining(b.remaining_fraction, Some(reset.as_str()))?;
                            let window = normalize_window_label(b.window.as_deref(), &bid);
                            let label = b
                                .display_name
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| {
                                    if bid.is_empty() {
                                        window.clone()
                                    } else {
                                        bid.clone()
                                    }
                                });
                            Some(QuotaBucketSnapshot {
                                bucket_id: bid,
                                display_name: label,
                                window,
                                remaining_fraction: frac,
                                reset_time: reset,
                            })
                        })
                        .collect();
                    QuotaGroupSnapshot {
                        display_name: group_name,
                        buckets,
                    }
                })
                .filter(|g: &QuotaGroupSnapshot| !g.buckets.is_empty())
                .collect();
            return Ok(compact_flat_model_groups(groups));
        }
    }

    Err(last_err)
}

fn compact_flat_model_groups(groups: Vec<QuotaGroupSnapshot>) -> Vec<QuotaGroupSnapshot> {
    let mut result = Vec::new();
    for group in groups {
        let has_time_window = group
            .buckets
            .iter()
            .any(|b| b.window == "5h" || b.window == "7d");
        if has_time_window || group.buckets.len() <= 6 {
            result.push(group);
            continue;
        }

        let mut by_family: Vec<(&str, &str, Option<QuotaBucketSnapshot>)> = vec![
            ("gemini-pro", "Gemini Pro / G4", None),
            ("gemini-flash", "Gemini Flash", None),
            ("claude", "Claude / 3P", None),
        ];

        for b in group.buckets {
            let lower = b.bucket_id.to_lowercase();
            if lower.contains("image") || lower.contains("imagen") {
                continue;
            }
            let cat = classify_model_category(&b.bucket_id, false);
            if let Some((_, _, slot)) = by_family.iter_mut().find(|(k, _, _)| *k == cat) {
                let replace = match slot {
                    None => true,
                    Some(prev) => {
                        b.remaining_fraction < prev.remaining_fraction
                            || ((b.remaining_fraction - prev.remaining_fraction).abs() < 0.0001
                                && prev.reset_time.is_empty()
                                && !b.reset_time.is_empty())
                    }
                };
                if replace {
                    *slot = Some(QuotaBucketSnapshot {
                        bucket_id: format!("{cat}-pool"),
                        display_name: b.display_name,
                        window: "pool".to_string(),
                        remaining_fraction: b.remaining_fraction,
                        reset_time: b.reset_time,
                    });
                }
            }
        }

        for (_, label, slot) in by_family {
            if let Some(bucket) = slot {
                result.push(QuotaGroupSnapshot {
                    display_name: label.to_string(),
                    buckets: vec![bucket],
                });
            }
        }
    }
    result
}

async fn fetch_available_models(
    client: &Client,
    access_token: &str,
    project_id: Option<&str>,
) -> Result<FetchModelsResponse, (Option<u16>, String)> {
    let payload = match project_id {
        Some(pid) if !pid.trim().is_empty() => json!({ "project": pid }),
        _ => json!({}),
    };

    let mut last_err = (None, "fetchAvailableModels failed".to_string());
    for url in FETCH_MODELS_ENDPOINTS {
        let resp = match client
            .post(url)
            .timeout(Duration::from_secs(15))
            .bearer_auth(access_token)
            .header(ACCOUNT_TRACK_HEADER, CONSUMER_ACCOUNT_TRACK)
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = (None, e.to_string());
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            last_err = (Some(status.as_u16()), truncate_err(&body));
            if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
                return Err(last_err);
            }
            continue;
        }
        match resp.json::<FetchModelsResponse>().await {
            Ok(parsed) => return Ok(parsed),
            Err(e) => {
                last_err = (Some(status.as_u16()), format!("JSON parse error: {e}"));
                continue;
            }
        }
    }
    Err(last_err)
}

fn truncate_err(raw: &str) -> String {
    let clean = raw.trim().replace('\n', " ");
    if clean.chars().count() > 240 {
        let end = clean
            .char_indices()
            .nth(240)
            .map(|(i, _)| i)
            .unwrap_or(clean.len());
        format!("{}...", &clean[..end])
    } else {
        clean
    }
}

pub async fn fetch_live_quota(client: &Client, access_token: &str) -> LiveQuotaSnapshot {
    let now = Utc::now().timestamp();
    let (project_id, tier, raw_tier) = fetch_project_and_tier(client, access_token).await;

    let (models_res, summary_res) = tokio::join!(
        fetch_available_models(client, access_token, project_id.as_deref()),
        fetch_quota_summary(client, access_token, project_id.as_deref())
    );

    let (groups, summary_err) = match summary_res {
        Ok(g) => (g, None),
        Err(e) => (Vec::new(), Some(e)),
    };

    let models_resp = match models_res {
        Ok(r) => r,
        Err((status, msg)) => {
            return LiveQuotaSnapshot {
                fetched_at: now,
                subscription_tier: tier,
                raw_tier,
                project_id,
                groups,
                models: Vec::new(),
                image_models: Vec::new(),
                last_error: Some(msg),
                http_status: status,
            };
        }
    };

    let mut supported_ids = HashSet::new();
    for sort in &models_resp.agent_model_sorts {
        for group in &sort.groups {
            for id in &group.model_ids {
                supported_ids.insert(id.trim().to_lowercase());
            }
        }
    }
    let mut explicit_image_ids = HashSet::new();
    for id in &models_resp.image_generation_model_ids {
        let lower = id.trim().to_lowercase();
        explicit_image_ids.insert(lower.clone());
        supported_ids.insert(lower);
    }
    if let Some(ref tiered) = models_resp.tiered_model_ids {
        for ids in tiered.values() {
            for id in ids {
                supported_ids.insert(id.trim().to_lowercase());
            }
        }
    }

    let mut models = Vec::new();
    let mut image_models = Vec::new();

    for (name, info) in models_resp.models {
        let lower = name.trim().to_lowercase();
        if info.disabled == Some(true)
            || lower.contains("-disabled")
            || lower.ends_with("_disabled")
            || lower == "gemini-flash-worker-agy"
        {
            continue;
        }

        let is_img = is_image_model_name(&name, &explicit_image_ids);
        if !supported_ids.is_empty() && !supported_ids.contains(&lower) && !is_img {
            continue;
        }

        let model_reset = info
            .quota_info
            .as_ref()
            .and_then(|q| q.reset_time.clone())
            .filter(|s| !s.trim().is_empty());
        let model_frac = info
            .quota_info
            .as_ref()
            .and_then(|q| parse_bucket_remaining(q.remaining_fraction, model_reset.as_deref()));

        let (group_frac, group_reset) = if !is_img {
            match_group_for_model(&groups, &lower)
                .and_then(pick_strictest_bucket)
                .map(|b| {
                    (
                        Some(b.remaining_fraction),
                        (!b.reset_time.is_empty()).then(|| b.reset_time.clone()),
                    )
                })
                .unwrap_or((None, None))
        } else {
            (None, None)
        };

        let (final_frac, final_reset) = match (model_frac, group_frac) {
            (Some(mf), Some(gf)) => {
                if mf <= 0.0001 {
                    (0.0, model_reset.or(group_reset).unwrap_or_default())
                } else if gf < mf {
                    (gf, group_reset.or(model_reset).unwrap_or_default())
                } else {
                    (mf, model_reset.or(group_reset).unwrap_or_default())
                }
            }
            (Some(mf), None) => (mf, model_reset.unwrap_or_default()),
            (None, Some(gf)) => (gf, group_reset.unwrap_or_default()),
            (None, None) => continue,
        };

        let snap = ModelQuotaSnapshot {
            name: name.clone(),
            display_name: info
                .display_name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| name.clone()),
            category: classify_model_category(&name, is_img),
            is_image: is_img,
            remaining_fraction: final_frac.clamp(0.0, 1.0),
            reset_time: final_reset,
            supports_images: info.supports_images.unwrap_or(is_img),
        };

        if is_img {
            image_models.push(snap.clone());
        }
        models.push(snap);
    }

    models.sort_by(|a, b| a.name.cmp(&b.name));
    image_models.sort_by(|a, b| a.name.cmp(&b.name));

    let (last_error, http_status) = match summary_err {
        Some((Some(code @ (401 | 403)), msg)) => (Some(msg), Some(code)),
        _ => (None, Some(200)),
    };

    LiveQuotaSnapshot {
        fetched_at: now,
        subscription_tier: tier,
        raw_tier,
        project_id,
        groups,
        models,
        image_models,
        last_error,
        http_status,
    }
}

fn compute_reset_in_seconds(reset_time: &str, now: i64) -> i64 {
    DateTime::parse_from_rfc3339(reset_time)
        .map(|dt| (dt.timestamp() - now).max(0))
        .unwrap_or(0)
}

pub fn record_quota_snapshots_to_db(paths: &AppPaths, account: &StoredAccount) {
    let Some(ref quota) = account.quota else {
        return;
    };
    if quota.last_error.is_some() && quota.groups.is_empty() && quota.image_models.is_empty() {
        return;
    }

    let mut entries: Vec<(String, f64, String)> = Vec::new();
    for g in &quota.groups {
        for b in &g.buckets {
            let pool = if !b.bucket_id.is_empty() {
                b.bucket_id.clone()
            } else {
                format!("{} ({})", g.display_name, b.window)
            };
            entries.push((pool, b.remaining_fraction, b.reset_time.clone()));
        }
    }
    for img in &quota.image_models {
        entries.push((
            format!("image:{}", img.name),
            img.remaining_fraction,
            img.reset_time.clone(),
        ));
    }

    let now = quota.fetched_at;
    let Ok(mut conn) = open_stats_db(&paths.stats_db) else {
        return;
    };
    let Ok(tx) = conn.transaction() else {
        return;
    };
    for (pool, frac, reset_time) in entries {
        let should_skip = tx
            .query_row(
                "SELECT ts, remaining_fraction, reset_time
                 FROM quota_snapshots
                 WHERE account_email = ?1 AND pool = ?2
                 ORDER BY ts DESC
                 LIMIT 1",
                params![&account.email, &pool],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, f64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .ok()
            .map(|(last_ts, last_frac, last_reset)| {
                (now - last_ts).abs() < 60
                    && (last_frac - frac).abs() < 0.0005
                    && last_reset == reset_time
            })
            .unwrap_or(false);

        if should_skip {
            continue;
        }

        let reset_in = compute_reset_in_seconds(&reset_time, now);
        let _ = tx.execute(
            "INSERT OR IGNORE INTO quota_snapshots
             (ts, conversation_id, account_email, model, plan_tier, cache_creation_input_tokens, pool, remaining_fraction, reset_time, reset_in_seconds)
             VALUES (?1, '', ?2, 'live-poll', ?3, 0, ?4, ?5, ?6, ?7)",
            params![
                now,
                &account.email,
                &quota.subscription_tier,
                &pool,
                frac,
                &reset_time,
                reset_in,
            ],
        );
    }
    let cutoff = now.saturating_sub(90 * 86_400);
    let _ = tx.execute("DELETE FROM quota_snapshots WHERE ts < ?1", params![cutoff]);
    let _ = tx.commit();
}

pub async fn refresh_single_account(
    client: &Client,
    paths: &AppPaths,
    query: &str,
) -> Result<RefreshOutcome> {
    let mut vault = load_vault(paths)?;
    let idx = resolve_account_index(&vault, query)?;
    let account_id = vault.accounts[idx].id.clone();
    let email = vault.accounts[idx].email.clone();

    let access_token = match ensure_fresh_token(client, paths, idx, &mut vault).await {
        Ok(tok) => tok,
        Err(e) => {
            return Ok(RefreshOutcome {
                account_id,
                email,
                ok: false,
                error: Some(e.to_string()),
                quota: vault.accounts[idx].quota.clone(),
            });
        }
    };

    let snapshot = fetch_live_quota(client, &access_token).await;
    let ok = snapshot.last_error.is_none();
    let error = snapshot.last_error.clone();
    let (updated_account, latest_vault) = crate::accounts::update_vault(paths, |latest| {
        let Some(pos) = latest.accounts.iter().position(|a| a.id == account_id) else {
            return Ok((None, latest.clone()));
        };
        latest.accounts[pos].quota = Some(snapshot.clone());
        Ok((Some(latest.accounts[pos].clone()), latest.clone()))
    })?;
    if let Some(acc) = updated_account {
        record_quota_snapshots_to_db(paths, &acc);
    }
    sync_active_cache(paths, &latest_vault);

    Ok(RefreshOutcome {
        account_id,
        email,
        ok,
        error,
        quota: Some(snapshot),
    })
}

pub async fn refresh_all_accounts(
    client: &Client,
    paths: &AppPaths,
) -> Result<Vec<RefreshOutcome>> {
    let mut vault = load_vault(paths)?;
    if vault.accounts.is_empty() {
        return Ok(Vec::new());
    }

    let mut prepared: Vec<(usize, String, String, Result<String, String>)> = Vec::new();
    for idx in 0..vault.accounts.len() {
        let id = vault.accounts[idx].id.clone();
        let email = vault.accounts[idx].email.clone();
        let tok_res = ensure_fresh_token(client, paths, idx, &mut vault)
            .await
            .map_err(|e| e.to_string());
        prepared.push((idx, id, email, tok_res));
    }

    let mut join_set = tokio::task::JoinSet::new();
    for (idx, id, email, tok_res) in prepared {
        let http = client.clone();
        join_set.spawn(async move {
            match tok_res {
                Ok(token) => {
                    let snap = fetch_live_quota(&http, &token).await;
                    (idx, id, email, Ok(snap))
                }
                Err(err) => (idx, id, email, Err(err)),
            }
        });
    }

    let mut updates: Vec<(String, crate::accounts::LiveQuotaSnapshot)> = Vec::new();
    let mut outcomes = Vec::with_capacity(vault.accounts.len());
    while let Some(res) = join_set.join_next().await {
        let (idx, id, email, snap_res) =
            res.map_err(|e| anyhow!("quota refresh task panicked: {e}"))?;
        match snap_res {
            Ok(snap) => {
                let ok = snap.last_error.is_none();
                let err = snap.last_error.clone();
                updates.push((id.clone(), snap.clone()));
                outcomes.push((
                    idx,
                    RefreshOutcome {
                        account_id: id,
                        email,
                        ok,
                        error: err,
                        quota: Some(snap),
                    },
                ));
            }
            Err(err) => {
                outcomes.push((
                    idx,
                    RefreshOutcome {
                        account_id: id,
                        email,
                        ok: false,
                        error: Some(err),
                        quota: vault.accounts[idx].quota.clone(),
                    },
                ));
            }
        }
    }

    let (updated_accounts, latest_vault) = crate::accounts::update_vault(paths, |latest| {
        let mut recorded = Vec::with_capacity(updates.len());
        for (id, snap) in updates {
            if let Some(acc) = latest.accounts.iter_mut().find(|a| a.id == id) {
                acc.quota = Some(snap);
                recorded.push(acc.clone());
            }
        }
        Ok((recorded, latest.clone()))
    })?;
    for acc in &updated_accounts {
        record_quota_snapshots_to_db(paths, acc);
    }
    sync_active_cache(paths, &latest_vault);
    outcomes.sort_by_key(|(idx, _)| *idx);
    Ok(outcomes.into_iter().map(|(_, o)| o).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bucket_handles_proto3_omitted_zero() {
        assert_eq!(
            parse_bucket_remaining(None, Some("2026-12-19T15:00:00Z")),
            Some(0.0)
        );
        assert_eq!(parse_bucket_remaining(None, None), None);
        assert_eq!(parse_bucket_remaining(Some(0.75), None), Some(0.75));
    }

    #[test]
    fn normalize_tier_maps_expected_values() {
        assert_eq!(normalize_subscription_tier("g1-ultra-tier"), "ULTRA");
        assert_eq!(normalize_subscription_tier("g1-pro-tier"), "PRO");
        assert_eq!(normalize_subscription_tier("free-tier"), "FREE");
    }

    #[test]
    fn image_model_detection_covers_explicit_and_name() {
        let mut set = HashSet::new();
        set.insert("custom-draw-v1".to_string());
        assert!(is_image_model_name("custom-draw-v1", &set));
        assert!(is_image_model_name("gemini-3.1-flash-image", &set));
        assert!(!is_image_model_name("gemini-4-neon-high", &set));
    }

    #[test]
    fn flat_all_models_group_compacts_into_model_families() {
        let raw = vec![QuotaGroupSnapshot {
            display_name: "All Models".to_string(),
            buckets: vec![
                QuotaBucketSnapshot {
                    bucket_id: "gemini-4-neon-high".to_string(),
                    display_name: "Gemini 4 Neon".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 0.8,
                    reset_time: String::new(),
                },
                QuotaBucketSnapshot {
                    bucket_id: "gemini-4-carbon-high".to_string(),
                    display_name: "Gemini 4 Carbon".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 0.6,
                    reset_time: "2026-12-19T18:00:00Z".to_string(),
                },
                QuotaBucketSnapshot {
                    bucket_id: "gemini-3.8-flash-high".to_string(),
                    display_name: "Gemini 3.8 Flash".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 0.9,
                    reset_time: String::new(),
                },
                QuotaBucketSnapshot {
                    bucket_id: "gemini-3.5-flash-lite".to_string(),
                    display_name: "Flash Lite".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 1.0,
                    reset_time: String::new(),
                },
                QuotaBucketSnapshot {
                    bucket_id: "claude-opus-5-5-high".to_string(),
                    display_name: "Claude Opus".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 0.5,
                    reset_time: String::new(),
                },
                QuotaBucketSnapshot {
                    bucket_id: "claude-sonnet-5-5-high".to_string(),
                    display_name: "Claude Sonnet".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 0.7,
                    reset_time: String::new(),
                },
                QuotaBucketSnapshot {
                    bucket_id: "gemini-3-pro-image".to_string(),
                    display_name: "Gemini 3 Pro Image".to_string(),
                    window: "pool".to_string(),
                    remaining_fraction: 0.4,
                    reset_time: String::new(),
                },
            ],
        }];

        let compacted = compact_flat_model_groups(raw);
        assert_eq!(compacted.len(), 3);
        assert_eq!(compacted[0].display_name, "Gemini Pro / G4");
        assert!((compacted[0].buckets[0].remaining_fraction - 0.6).abs() < 1e-6);
        assert_eq!(compacted[1].display_name, "Gemini Flash");
        assert!((compacted[1].buckets[0].remaining_fraction - 0.9).abs() < 1e-6);
        assert_eq!(compacted[2].display_name, "Claude / 3P");
        assert!((compacted[2].buckets[0].remaining_fraction - 0.5).abs() < 1e-6);
    }
}
