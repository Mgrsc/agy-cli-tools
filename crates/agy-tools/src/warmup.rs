use crate::accounts::{
    ensure_fresh_token, load_vault, ModelQuotaSnapshot, QuotaGroupSnapshot,
    StoredAccount,
};
use crate::live_quota::refresh_single_account;
use crate::paths::AppPaths;
use anyhow::Result;
use chrono::Utc;
use reqwest::Client;
use serde::Serialize;
use serde_json::json;
use std::collections::HashSet;
use std::time::Duration;

const WARMUP_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:generateContent",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:generateContent",
];

const QUOTA_STALE_BEFORE_WARMUP_SECS: i64 = 600;
const FULL_REMAINING_THRESHOLD: f64 = 0.999;
const EXHAUSTED_THRESHOLD: f64 = 0.001;

#[derive(Debug, Clone, Serialize)]
pub struct WarmupEvent {
    pub account_id: String,
    pub email: String,
    pub model: String,
    pub triggered: bool,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PoolKind {
    Gemini,
    Claude,
}

fn classify_group_pool(group: &QuotaGroupSnapshot) -> Option<PoolKind> {
    let lower = group.display_name.trim().to_lowercase();
    if lower.contains("claude") || lower.contains("gpt") || lower.contains("3p") {
        Some(PoolKind::Claude)
    } else if lower.contains("gemini") || lower == "all models" {
        Some(PoolKind::Gemini)
    } else {
        None
    }
}

fn classify_model_pool(model: &ModelQuotaSnapshot) -> Option<PoolKind> {
    if model.is_image {
        return None;
    }
    match model.category.as_str() {
        "gemini-flash" | "gemini-pro" => Some(PoolKind::Gemini),
        "claude" => Some(PoolKind::Claude),
        _ => None,
    }
}

fn group_needs_5h_warmup(group: &QuotaGroupSnapshot) -> bool {
    let mut has_unstarted_5h = false;
    let mut weekly_exhausted = false;
    for b in &group.buckets {
        let w = b.window.to_lowercase();
        if w == "5h" && b.remaining_fraction >= FULL_REMAINING_THRESHOLD && b.reset_time.trim().is_empty()
        {
            has_unstarted_5h = true;
        }
        if w == "7d" && b.remaining_fraction <= EXHAUSTED_THRESHOLD {
            weekly_exhausted = true;
        }
    }
    has_unstarted_5h && !weekly_exhausted
}

fn lightness_rank(pool: PoolKind, name: &str) -> (u8, usize, String) {
    let lower = name.trim().to_lowercase();
    let tier = match pool {
        PoolKind::Gemini => {
            if lower.contains("flash-lite") {
                0
            } else if lower.contains("flash") {
                1
            } else if lower.contains("helium") && lower.contains("low") {
                2
            } else if lower.contains("hydrogen") && lower.contains("low") {
                3
            } else if lower.contains("low") && !lower.contains("carbon") && !lower.contains("neon")
            {
                4
            } else if lower.contains("low") {
                5
            } else if lower.contains("medium") && !lower.contains("high") {
                6
            } else if lower.contains("xhigh") {
                9
            } else if lower.contains("high") {
                8
            } else {
                7
            }
        }
        PoolKind::Claude => {
            if lower.contains("haiku") {
                0
            } else if lower.contains("sonnet") && lower.contains("low") {
                1
            } else if lower.contains("sonnet") && lower.contains("medium") {
                2
            } else if lower.contains("sonnet") && !lower.contains("high") {
                3
            } else if lower.contains("low") {
                4
            } else if lower.contains("medium") {
                5
            } else if lower.contains("sonnet") {
                6
            } else if lower.contains("opus") && lower.contains("high") {
                9
            } else {
                7
            }
        }
    };
    (tier, lower.len(), lower)
}

fn pick_lightest_model(models: &[ModelQuotaSnapshot], pool: PoolKind) -> Option<String> {
    models
        .iter()
        .filter(|m| classify_model_pool(m) == Some(pool))
        .min_by_key(|m| lightness_rank(pool, &m.name))
        .map(|m| m.name.clone())
}

fn select_warmup_models(account: &StoredAccount) -> Vec<String> {
    let Some(ref quota) = account.quota else {
        return Vec::new();
    };
    if quota.last_error.is_some() {
        return Vec::new();
    }

    let mut target_pools = Vec::new();
    let mut seen_pools = HashSet::new();

    if !quota.groups.is_empty() {
        for group in &quota.groups {
            if let Some(pool) = classify_group_pool(group) {
                if group_needs_5h_warmup(group) && seen_pools.insert(pool) {
                    target_pools.push(pool);
                }
            }
        }
    } else {
        for m in &quota.models {
            let is_full_unstarted =
                m.remaining_fraction >= FULL_REMAINING_THRESHOLD && m.reset_time.trim().is_empty();
            if !is_full_unstarted {
                continue;
            }
            if let Some(pool) = classify_model_pool(m) {
                if seen_pools.insert(pool) {
                    target_pools.push(pool);
                }
            }
        }
    }

    let mut targets = Vec::new();
    for pool in target_pools {
        if let Some(model) = pick_lightest_model(&quota.models, pool) {
            targets.push(model);
        }
    }
    targets
}

fn build_warmup_body(model: &str, project_id: Option<&str>, disable_thinking: bool) -> serde_json::Value {
    let mut gen_cfg = json!({
        "maxOutputTokens": 1
    });
    if disable_thinking {
        gen_cfg["thinkingConfig"] = json!({
            "thinkingBudget": 0
        });
    }
    let mut body = json!({
        "model": model,
        "request": {
            "contents": [
                {
                    "role": "user",
                    "parts": [{ "text": "." }]
                }
            ],
            "generationConfig": gen_cfg
        }
    });
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        body["project"] = json!(pid);
    }
    body
}

async fn send_minimal_warmup(
    client: &Client,
    access_token: &str,
    project_id: Option<&str>,
    model: &str,
) -> Result<(), String> {
    let bodies = [
        build_warmup_body(model, project_id, true),
        build_warmup_body(model, project_id, false),
    ];

    let mut last_err = "warmup request failed".to_string();
    for (attempt_idx, body) in bodies.iter().enumerate() {
        let mut saw_bad_request = false;
        for url in WARMUP_ENDPOINTS {
            let resp = match client
                .post(url)
                .timeout(Duration::from_secs(20))
                .bearer_auth(access_token)
                .header("X-Aicode-Account-Track", "consumer")
                .json(body)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    last_err = e.to_string();
                    continue;
                }
            };
            if resp.status().is_success() {
                return Ok(());
            }
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            last_err = format!(
                "HTTP {status}: {}",
                text.chars().take(160).collect::<String>()
            );
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(last_err);
            }
            if status.as_u16() == 400 {
                saw_bad_request = true;
                break;
            }
        }
        if attempt_idx == 0 && !saw_bad_request {
            break;
        }
    }
    Err(last_err)
}

pub async fn run_auto_warmup(client: &Client, paths: &AppPaths) -> Result<Vec<WarmupEvent>> {
    let mut vault = load_vault(paths)?;
    let now = Utc::now().timestamp();
    let eligible_ids: Vec<String> = vault
        .accounts
        .iter()
        .filter(|a| a.auto_warmup)
        .map(|a| a.id.clone())
        .collect();

    if eligible_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut events = Vec::new();
    for account_id in eligible_ids {
        let needs_quota = vault
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .and_then(|a| a.quota.as_ref())
            .map(|q| now - q.fetched_at > QUOTA_STALE_BEFORE_WARMUP_SECS)
            .unwrap_or(true);

        if needs_quota {
            let _ = refresh_single_account(client, paths, &account_id).await;
            vault = load_vault(paths)?;
        }

        let Some(idx) = vault.accounts.iter().position(|a| a.id == account_id) else {
            continue;
        };

        let models = select_warmup_models(&vault.accounts[idx]);
        if models.is_empty() {
            continue;
        }

        let email = vault.accounts[idx].email.clone();
        let project_id = vault.accounts[idx]
            .quota
            .as_ref()
            .and_then(|q| q.project_id.clone());

        let access_token = match ensure_fresh_token(client, paths, idx, &mut vault).await {
            Ok(t) => t,
            Err(e) => {
                events.push(WarmupEvent {
                    account_id,
                    email,
                    model: models[0].clone(),
                    triggered: false,
                    message: format!("token refresh failed: {e}"),
                });
                continue;
            }
        };

        let mut any_triggered = false;
        for model in models {
            match send_minimal_warmup(client, &access_token, project_id.as_deref(), &model).await {
                Ok(()) => {
                    any_triggered = true;
                    events.push(WarmupEvent {
                        account_id: account_id.clone(),
                        email: email.clone(),
                        model,
                        triggered: true,
                        message: "5h timer triggered".to_string(),
                    });
                }
                Err(err) => {
                    events.push(WarmupEvent {
                        account_id: account_id.clone(),
                        email: email.clone(),
                        model,
                        triggered: false,
                        message: err,
                    });
                }
            }
        }

        if any_triggered {
            let _ = refresh_single_account(client, paths, &account_id).await;
            vault = load_vault(paths)?;
        }
    }

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{AccountToken, LiveQuotaSnapshot, QuotaBucketSnapshot};

    fn model(name: &str, category: &str, remaining: f64, reset_time: &str) -> ModelQuotaSnapshot {
        ModelQuotaSnapshot {
            name: name.to_string(),
            display_name: name.to_string(),
            category: category.to_string(),
            is_image: category == "image",
            remaining_fraction: remaining,
            reset_time: reset_time.to_string(),
            supports_images: false,
        }
    }

    fn account_with_quota(quota: LiveQuotaSnapshot) -> StoredAccount {
        StoredAccount {
            id: "acc-1".to_string(),
            email: "user@example.com".to_string(),
            name: None,
            alias: None,
            auto_warmup: true,
            created_at: 0,
            last_used_at: None,
            token: AccountToken {
                access_token: "tok".to_string(),
                refresh_token: "ref".to_string(),
                expiry_ts: 9_999_999_999,
                id_token: None,
                token_type: "Bearer".to_string(),
            },
            quota: Some(quota),
        }
    }

    #[test]
    fn picks_single_lightest_model_per_independent_5h_pool() {
        let acc = account_with_quota(LiveQuotaSnapshot {
            fetched_at: 100,
            subscription_tier: "PRO".to_string(),
            raw_tier: "PRO".to_string(),
            project_id: None,
            groups: vec![
                QuotaGroupSnapshot {
                    display_name: "Gemini Models".to_string(),
                    buckets: vec![
                        QuotaBucketSnapshot {
                            bucket_id: "gemini-5h".to_string(),
                            display_name: "5h".to_string(),
                            window: "5h".to_string(),
                            remaining_fraction: 1.0,
                            reset_time: String::new(),
                        },
                        QuotaBucketSnapshot {
                            bucket_id: "gemini-weekly".to_string(),
                            display_name: "7d".to_string(),
                            window: "7d".to_string(),
                            remaining_fraction: 0.9,
                            reset_time: "2027-01-01T00:00:00Z".to_string(),
                        },
                    ],
                },
                QuotaGroupSnapshot {
                    display_name: "Claude and GPT models".to_string(),
                    buckets: vec![
                        QuotaBucketSnapshot {
                            bucket_id: "3p-5h".to_string(),
                            display_name: "5h".to_string(),
                            window: "5h".to_string(),
                            remaining_fraction: 1.0,
                            reset_time: String::new(),
                        },
                        QuotaBucketSnapshot {
                            bucket_id: "3p-weekly".to_string(),
                            display_name: "7d".to_string(),
                            window: "7d".to_string(),
                            remaining_fraction: 0.5,
                            reset_time: "2027-01-01T00:00:00Z".to_string(),
                        },
                    ],
                },
            ],
            models: vec![
                model("claude-opus-5-5-high", "claude", 1.0, ""),
                model("claude-sonnet-5-5-high", "claude", 1.0, ""),
                model("claude-sonnet-5-5-low", "claude", 1.0, ""),
                model("gemini-4-carbon-high", "gemini-pro", 1.0, ""),
                model("gemini-3.5-flash-lite", "gemini-flash", 1.0, ""),
                model("gemini-3.8-flash-tiered", "gemini-flash", 1.0, ""),
            ],
            image_models: Vec::new(),
            last_error: None,
            http_status: Some(200),
        });

        let selected = select_warmup_models(&acc);
        assert_eq!(
            selected,
            vec![
                "gemini-3.5-flash-lite".to_string(),
                "claude-sonnet-5-5-low".to_string()
            ]
        );
    }

    #[test]
    fn skips_pools_already_running_or_weekly_exhausted() {
        let acc = account_with_quota(LiveQuotaSnapshot {
            fetched_at: 100,
            subscription_tier: "PRO".to_string(),
            raw_tier: "PRO".to_string(),
            project_id: None,
            groups: vec![
                QuotaGroupSnapshot {
                    display_name: "Gemini Models".to_string(),
                    buckets: vec![
                        QuotaBucketSnapshot {
                            bucket_id: "gemini-5h".to_string(),
                            display_name: "5h".to_string(),
                            window: "5h".to_string(),
                            remaining_fraction: 1.0,
                            reset_time: "2026-12-30T15:00:00Z".to_string(),
                        },
                    ],
                },
                QuotaGroupSnapshot {
                    display_name: "Claude and GPT models".to_string(),
                    buckets: vec![
                        QuotaBucketSnapshot {
                            bucket_id: "3p-5h".to_string(),
                            display_name: "5h".to_string(),
                            window: "5h".to_string(),
                            remaining_fraction: 1.0,
                            reset_time: String::new(),
                        },
                        QuotaBucketSnapshot {
                            bucket_id: "3p-weekly".to_string(),
                            display_name: "7d".to_string(),
                            window: "7d".to_string(),
                            remaining_fraction: 0.0,
                            reset_time: "2027-01-01T00:00:00Z".to_string(),
                        },
                    ],
                },
            ],
            models: vec![
                model("claude-sonnet-5-5-low", "claude", 1.0, ""),
                model("gemini-3.5-flash-lite", "gemini-flash", 1.0, ""),
            ],
            image_models: Vec::new(),
            last_error: None,
            http_status: Some(200),
        });

        assert!(select_warmup_models(&acc).is_empty());
    }
}
