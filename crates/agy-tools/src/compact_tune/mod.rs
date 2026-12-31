mod quota;
mod simulate;

use crate::agyconfig::{get_env_value, patch_env, ConfigPaths};
use crate::db::open_stats_db;
use crate::paths::AppPaths;
use crate::statusline::atomic_write_preserving_perms;
use anyhow::{bail, Context, Result};
use quota::{
    aggregate_bucket_quotas, detect_quota_knee, extract_lower_envelope_intervals,
    fit_quota_cost_model, quota_pool_for_model, recency_weight, weighted_median, PoolRequest,
    TelemetryQuotaRow,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use simulate::{
    analyze_window_profile, build_window_warning, select_pareto_strategies, SessionTrajectory,
    SimulationContext, TrajectoryStep,
};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

pub const COMPACT_ENV_VAR: &str = "AGY_CLI_AUTO_COMPACT_OVERRIDE";

const ANALYSIS_WINDOW_DAYS: i64 = 30;
const RECENCY_HALF_LIFE_DAYS: f64 = 14.0;
const AUTO_TUNE_INTERVAL_SECS: i64 = 86_400;
const MAX_RECOMMENDED_TOKENS: u64 = 350_000;
const DEFAULT_RECOMMENDED_TOKENS: u64 = 250_000;
const TOKEN_STEP: u64 = 25_000;

const MIN_SESSIONS_MEDIUM: u64 = 15;
const MIN_SESSIONS_HIGH: u64 = 30;
const MIN_QUOTA_SAMPLES_HIGH: u64 = 50;

const MIN_BUCKET_REQS_FOR_QUALITY: u64 = 30;
const MIN_HOT_REQS_FOR_QUALITY: u64 = 30;
const ACTIVE_TURN_MAX_GAP_SECS: i64 = 300;
const COLD_MISS_MIN_CTX_TOKENS: u64 = 20_000;
const COMPACTION_MIN_PREV_CTX: u64 = 80_000;
const COMPACTION_DROP_RATIO: f64 = 0.65;
const COMPACTION_MIN_DROP_TOKENS: u64 = 40_000;
const COMPACTION_REBOUND_RATIO: f64 = 0.85;

const HOT_UNCACHED_KNEE_MULTIPLIER: f64 = 1.50;
const HOT_UNCACHED_MIN_DELTA_TOKENS: f64 = 1_500.0;
const COLD_MISS_MIN_RATE_PCT: f64 = 5.0;
const COLD_MISS_MIN_DELTA_PP: f64 = 3.0;
const MIN_COLD_MISSES_FOR_KNEE: u64 = 5;
const HOT_CACHE_PEAK_MIN_PCT: f64 = 85.0;
const HOT_CACHE_DROP_PP_THRESHOLD: f64 = 2.0;
const MIN_TOOL_CALLS_FOR_KNEE: u64 = 50;
const MIN_TOOL_ERRORS_FOR_KNEE: u64 = 5;
const TOOL_ERR_DELTA_PP_THRESHOLD: f64 = 2.5;
const TOOL_ERR_MULTIPLIER_THRESHOLD: f64 = 1.40;
const TOOL_ERR_Z_THRESHOLD: f64 = 1.96;
const REQ_ERR_MIN_RATE_PCT: f64 = 5.0;
const REQ_ERR_MULTIPLIER_THRESHOLD: f64 = 3.0;
const MIN_REQ_ERRORS_FOR_KNEE: u64 = 3;

const STRATEGY_QUOTA_SAVER: &str = "quota_saver";
const STRATEGY_BALANCED: &str = "balanced";
const STRATEGY_CONTINUITY: &str = "continuity";

pub(crate) struct BucketSpec {
    pub label: &'static str,
    pub lower: u64,
    pub upper: Option<u64>,
}

pub(crate) const BUCKET_SPECS: &[BucketSpec] = &[
    BucketSpec {
        label: "0-100K",
        lower: 0,
        upper: Some(100_000),
    },
    BucketSpec {
        label: "100-150K",
        lower: 100_000,
        upper: Some(150_000),
    },
    BucketSpec {
        label: "150-200K",
        lower: 150_000,
        upper: Some(200_000),
    },
    BucketSpec {
        label: "200-250K",
        lower: 200_000,
        upper: Some(250_000),
    },
    BucketSpec {
        label: "250-300K",
        lower: 250_000,
        upper: Some(300_000),
    },
    BucketSpec {
        label: "300-350K",
        lower: 300_000,
        upper: Some(350_000),
    },
    BucketSpec {
        label: "350K+",
        lower: 350_000,
        upper: None,
    },
];

#[derive(Clone, Debug, Serialize)]
pub struct ContextBucketStat {
    pub label: String,
    pub lower_tokens: u64,
    pub upper_tokens: Option<u64>,
    pub requests: u64,
    pub cache_hit_pct: f64,
    pub avg_uncached_tokens: f64,
    pub avg_output_tokens: f64,
    pub req_error_pct: f64,
    pub tool_error_pct: f64,
    pub quota_windows: u64,
    pub quota_reqs: u64,
    pub quota_pct_per_req: Option<f64>,
    pub hot_requests: u64,
    pub hot_cache_hit_pct: f64,
    pub median_hot_uncached_tokens: f64,
    pub unexpected_cold_miss_pct: f64,
    pub tool_calls: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompactStrategyOption {
    pub id: String,
    pub value: String,
    pub tokens: u64,
    pub est_quota_delta_pct: Option<f64>,
    pub est_compactions_30d: Option<u64>,
    pub est_affected_sessions_pct: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompactWindowWarning {
    pub min_window_tokens: u64,
    pub max_window_tokens: u64,
    pub small_window_share_pct: f64,
    pub small_window_models: Vec<String>,
    pub suggested_percent: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct CompactAutoTuneConfig {
    pub enabled: bool,
    pub strategy: String,
    pub last_run_ts: Option<i64>,
    pub last_applied_value: Option<String>,
    pub last_applied_ts: Option<i64>,
    pub last_reason: Option<String>,
}

impl Default for CompactAutoTuneConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            strategy: STRATEGY_BALANCED.to_string(),
            last_run_ts: None,
            last_applied_value: None,
            last_applied_ts: None,
            last_reason: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CompactAnalysis {
    pub window_days: i64,
    pub current_override: Option<String>,
    pub primary_model: Option<String>,
    pub quota_pool: Option<String>,
    pub total_sessions: u64,
    pub subagent_sessions_excluded: u64,
    pub detected_compactions: u64,
    pub total_requests: u64,
    pub quota_samples: u64,
    pub peak_p50: u64,
    pub peak_p75: u64,
    pub peak_p80: u64,
    pub peak_p90: u64,
    pub peak_p95: u64,
    pub peak_max: u64,
    pub quota_knee_tokens: Option<u64>,
    pub quality_knee_tokens: Option<u64>,
    pub quality_knee_reason: Option<String>,
    pub hysteresis_tokens: u64,
    pub effective_window_tokens: u64,
    pub window_warning: Option<CompactWindowWarning>,
    pub confidence: String,
    pub recommended_value: String,
    pub recommended_tokens: u64,
    pub strategies: Vec<CompactStrategyOption>,
    pub buckets: Vec<ContextBucketStat>,
    pub auto_tune: CompactAutoTuneConfig,
}

#[derive(Default)]
struct BucketAccum {
    requests: u64,
    sum_ctx: u128,
    sum_cache_read: u128,
    sum_uncached: u128,
    sum_output: u128,
    req_errors: u64,
    tool_calls: u64,
    tool_errors: u64,
    hot_requests: u64,
    hot_sum_ctx: u128,
    hot_sum_cache_read: u128,
    unexpected_cold_misses: u64,
    hot_uncached_samples: Vec<(f64, f64)>,
}

struct RootReqRow {
    step_index: i64,
    created_ts: i64,
    model: String,
    input_tokens: u64,
    cache_read_tokens: u64,
    output_tokens: u64,
    is_error: bool,
}

struct RawReqRow {
    conv_id: String,
    step_index: i64,
    created_ts: i64,
    model: String,
    input_tokens: u64,
    cache_read_tokens: u64,
    output_tokens: u64,
    is_error: bool,
    account_email: String,
    is_subagent: bool,
    root_conv_id: String,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub(crate) fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

pub(crate) fn bucket_index(ctx_tokens: u64) -> usize {
    for (idx, spec) in BUCKET_SPECS.iter().enumerate() {
        match spec.upper {
            Some(upper) if ctx_tokens < upper => return idx,
            None => return idx,
            _ => {}
        }
    }
    BUCKET_SPECS.len() - 1
}

pub(crate) fn format_compact_k(tokens: u64) -> String {
    format!("{}K", (tokens as f64 / 1_000.0).round() as u64)
}

pub fn parse_absolute_compact_tokens(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.ends_with('%') {
        return None;
    }
    let last = trimmed.chars().last()?;
    let tokens = match last {
        'k' | 'K' => {
            let v: f64 = trimmed[..trimmed.len() - 1].trim().parse().ok()?;
            if !v.is_finite() || v <= 0.0 {
                return None;
            }
            (v * 1_000.0).round() as u64
        }
        'm' | 'M' => {
            let v: f64 = trimmed[..trimmed.len() - 1].trim().parse().ok()?;
            if !v.is_finite() || v <= 0.0 {
                return None;
            }
            (v * 1_000_000.0).round() as u64
        }
        _ => trimmed.parse::<u64>().ok()?,
    };
    (tokens > 0).then_some(tokens)
}

pub(crate) fn floor_to_step(tokens: u64, step: u64) -> u64 {
    if step == 0 {
        return tokens;
    }
    (tokens / step) * step
}

fn weighted_percentile_u64(sorted: &[(u64, f64)], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let total_w: f64 = sorted
        .iter()
        .map(|(_, w)| if w.is_finite() && *w > 0.0 { *w } else { 0.0 })
        .sum();
    if total_w <= 0.0 {
        let idx = (((sorted.len() - 1) as f64) * pct.clamp(0.0, 1.0)).round() as usize;
        return sorted[idx.min(sorted.len() - 1)].0;
    }
    let target = total_w * pct.clamp(0.0, 1.0);
    let mut acc = 0.0;
    for &(val, w) in sorted {
        if w.is_finite() && w > 0.0 {
            acc += w;
            if acc >= target {
                return val;
            }
        }
    }
    sorted.last().map(|(v, _)| *v).unwrap_or(0)
}

fn is_compaction_step(seq: &[RootReqRow], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let prev_ctx = seq[idx - 1]
        .input_tokens
        .saturating_add(seq[idx - 1].cache_read_tokens);
    let cur_ctx = seq[idx]
        .input_tokens
        .saturating_add(seq[idx].cache_read_tokens);
    if prev_ctx < COMPACTION_MIN_PREV_CTX {
        return false;
    }
    let drop = prev_ctx.saturating_sub(cur_ctx);
    if drop < COMPACTION_MIN_DROP_TOKENS || (cur_ctx as f64) >= (prev_ctx as f64) * COMPACTION_DROP_RATIO
    {
        return false;
    }
    if idx + 1 < seq.len() {
        let next_ctx = seq[idx + 1]
            .input_tokens
            .saturating_add(seq[idx + 1].cache_read_tokens);
        if (next_ctx as f64) >= (prev_ctx as f64) * COMPACTION_REBOUND_RATIO {
            return false;
        }
    }
    true
}

fn two_proportion_z(err_base: u64, n_base: u64, err_cur: u64, n_cur: u64) -> f64 {
    if n_base == 0 || n_cur == 0 {
        return 0.0;
    }
    let nb = n_base as f64;
    let nc = n_cur as f64;
    let pb = err_base as f64 / nb;
    let pc = err_cur as f64 / nc;
    let p_pool = (err_base + err_cur) as f64 / (nb + nc);
    let se = (p_pool * (1.0 - p_pool) * (1.0 / nb + 1.0 / nc)).sqrt();
    if se <= 1e-12 {
        0.0
    } else {
        (pc - pb) / se
    }
}

fn detect_quality_knee(
    buckets: &[ContextBucketStat],
    accums: &[BucketAccum],
) -> Option<(u64, &'static str)> {
    let mut base_hot_uncached_samples: Vec<(f64, f64)> = Vec::new();
    let mut base_hot_reqs = 0u64;
    let mut base_cold_misses = 0u64;
    let mut base_hot_cache_peak = 0.0_f64;
    let mut base_tool_calls = 0u64;
    let mut base_tool_errors = 0u64;
    let mut base_reqs = 0u64;
    let mut base_req_errors = 0u64;

    let collect_base = |indices: &[usize],
                        hot_unc: &mut Vec<(f64, f64)>,
                        h_reqs: &mut u64,
                        c_miss: &mut u64,
                        h_peak: &mut f64,
                        t_calls: &mut u64,
                        t_errs: &mut u64,
                        reqs: &mut u64,
                        r_errs: &mut u64| {
        for &idx in indices {
            let b = &buckets[idx];
            let acc = &accums[idx];
            hot_unc.extend_from_slice(&acc.hot_uncached_samples);
            *h_reqs += acc.hot_requests;
            *c_miss += acc.unexpected_cold_misses;
            if acc.hot_requests >= MIN_HOT_REQS_FOR_QUALITY {
                *h_peak = (*h_peak).max(b.hot_cache_hit_pct);
            }
            *t_calls += acc.tool_calls;
            *t_errs += acc.tool_errors;
            *reqs += acc.requests;
            *r_errs += acc.req_errors;
        }
    };

    let mid_indices: Vec<usize> = BUCKET_SPECS
        .iter()
        .enumerate()
        .filter(|(_, s)| s.lower >= 100_000 && s.lower < 200_000)
        .map(|(i, _)| i)
        .collect();
    collect_base(
        &mid_indices,
        &mut base_hot_uncached_samples,
        &mut base_hot_reqs,
        &mut base_cold_misses,
        &mut base_hot_cache_peak,
        &mut base_tool_calls,
        &mut base_tool_errors,
        &mut base_reqs,
        &mut base_req_errors,
    );

    if base_hot_reqs < MIN_HOT_REQS_FOR_QUALITY || base_reqs < MIN_BUCKET_REQS_FOR_QUALITY {
        let low_indices: Vec<usize> = BUCKET_SPECS
            .iter()
            .enumerate()
            .filter(|(_, s)| s.lower < 100_000)
            .map(|(i, _)| i)
            .collect();
        collect_base(
            &low_indices,
            &mut base_hot_uncached_samples,
            &mut base_hot_reqs,
            &mut base_cold_misses,
            &mut base_hot_cache_peak,
            &mut base_tool_calls,
            &mut base_tool_errors,
            &mut base_reqs,
            &mut base_req_errors,
        );
    }

    let base_med_hot_uncached = if base_hot_reqs >= MIN_HOT_REQS_FOR_QUALITY {
        weighted_median(&mut base_hot_uncached_samples).filter(|&v| v > 0.0)
    } else {
        None
    };
    let base_cold_miss_pct = if base_hot_reqs >= MIN_HOT_REQS_FOR_QUALITY {
        (base_cold_misses as f64 / base_hot_reqs as f64) * 100.0
    } else {
        0.0
    };
    let base_tool_err_pct = if base_tool_calls >= MIN_TOOL_CALLS_FOR_KNEE {
        Some((base_tool_errors as f64 / base_tool_calls as f64) * 100.0)
    } else {
        None
    };
    let base_req_err_pct = if base_reqs >= MIN_BUCKET_REQS_FOR_QUALITY {
        (base_req_errors as f64 / base_reqs as f64) * 100.0
    } else {
        0.0
    };

    let mut running_peak_hot_cache = base_hot_cache_peak;

    for (idx, b) in buckets.iter().enumerate() {
        if b.lower_tokens < 200_000 || b.requests < MIN_BUCKET_REQS_FOR_QUALITY {
            continue;
        }
        let acc = &accums[idx];

        if acc.hot_requests >= MIN_HOT_REQS_FOR_QUALITY {
            if let Some(base_med) = base_med_hot_uncached {
                if b.median_hot_uncached_tokens >= base_med * HOT_UNCACHED_KNEE_MULTIPLIER
                    && (b.median_hot_uncached_tokens - base_med) >= HOT_UNCACHED_MIN_DELTA_TOKENS
                {
                    return Some((b.lower_tokens, "hot_uncached_spike"));
                }
            }

            if acc.unexpected_cold_misses >= MIN_COLD_MISSES_FOR_KNEE
                && b.unexpected_cold_miss_pct >= COLD_MISS_MIN_RATE_PCT
                && (b.unexpected_cold_miss_pct - base_cold_miss_pct) >= COLD_MISS_MIN_DELTA_PP
            {
                return Some((b.lower_tokens, "cold_miss_spike"));
            }

            if running_peak_hot_cache >= HOT_CACHE_PEAK_MIN_PCT
                && (running_peak_hot_cache - b.hot_cache_hit_pct) >= HOT_CACHE_DROP_PP_THRESHOLD
            {
                return Some((b.lower_tokens, "hot_cache_drop"));
            }
            running_peak_hot_cache = running_peak_hot_cache.max(b.hot_cache_hit_pct);
        }

        if let Some(base_tool) = base_tool_err_pct {
            if acc.tool_calls >= MIN_TOOL_CALLS_FOR_KNEE
                && acc.tool_errors >= MIN_TOOL_ERRORS_FOR_KNEE
                && (b.tool_error_pct - base_tool) >= TOOL_ERR_DELTA_PP_THRESHOLD
                && b.tool_error_pct >= base_tool * TOOL_ERR_MULTIPLIER_THRESHOLD
                && two_proportion_z(
                    base_tool_errors,
                    base_tool_calls,
                    acc.tool_errors,
                    acc.tool_calls,
                ) >= TOOL_ERR_Z_THRESHOLD
            {
                return Some((b.lower_tokens, "tool_error_spike"));
            }
        }

        if acc.req_errors >= MIN_REQ_ERRORS_FOR_KNEE
            && b.req_error_pct >= (base_req_err_pct * REQ_ERR_MULTIPLIER_THRESHOLD).max(REQ_ERR_MIN_RATE_PCT)
        {
            return Some((b.lower_tokens, "req_error_spike"));
        }
    }

    None
}

fn validate_strategy(strategy: &str) -> Result<String> {
    match strategy {
        STRATEGY_QUOTA_SAVER | STRATEGY_BALANCED | STRATEGY_CONTINUITY => Ok(strategy.to_string()),
        _ => bail!("unsupported strategy: {strategy}"),
    }
}

pub fn load_auto_tune_config(cfg: &ConfigPaths) -> CompactAutoTuneConfig {
    let Ok(raw) = fs::read_to_string(&cfg.compact_tune) else {
        return CompactAutoTuneConfig::default();
    };
    let mut parsed: CompactAutoTuneConfig = serde_json::from_str(&raw).unwrap_or_default();
    if validate_strategy(&parsed.strategy).is_err() {
        parsed.strategy = STRATEGY_BALANCED.to_string();
    }
    parsed
}

pub fn save_auto_tune_config(cfg: &ConfigPaths, state: &CompactAutoTuneConfig) -> Result<()> {
    let encoded =
        serde_json::to_string_pretty(state).context("failed to serialize compact auto-tune config")?;
    atomic_write_preserving_perms(&cfg.compact_tune, &format!("{encoded}\n"))
}

pub fn mark_manual_override(cfg: &ConfigPaths) -> Result<()> {
    let mut state = load_auto_tune_config(cfg);
    if !state.enabled {
        return Ok(());
    }
    state.enabled = false;
    state.last_reason = Some("manual_override".to_string());
    save_auto_tune_config(cfg, &state)
}

fn select_strategy_tokens(strategies: &[CompactStrategyOption], strategy: &str) -> (String, u64) {
    strategies
        .iter()
        .find(|s| s.id == strategy)
        .or_else(|| strategies.iter().find(|s| s.id == STRATEGY_BALANCED))
        .map(|s| (s.value.clone(), s.tokens))
        .unwrap_or_else(|| {
            (
                format_compact_k(DEFAULT_RECOMMENDED_TOKENS),
                DEFAULT_RECOMMENDED_TOKENS,
            )
        })
}

fn load_conv_account_map(conn: &Connection, since_ts: i64) -> Result<HashMap<String, String>> {
    let mut map: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT conversation_id, account_email
             FROM account_events
             WHERE ts >= ?1 AND conversation_id != '' AND account_email != ''
             ORDER BY ts DESC",
        )?;
        let rows = stmt.query_map(params![since_ts], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows.flatten() {
            map.entry(row.0).or_insert(row.1);
        }
    }
    {
        let mut stmt = conn.prepare(
            "SELECT conversation_id, account_email
             FROM quota_snapshots
             WHERE ts >= ?1 AND conversation_id != '' AND account_email != '' AND model != 'live-poll'
             ORDER BY ts DESC",
        )?;
        let rows = stmt.query_map(params![since_ts], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows.flatten() {
            map.entry(row.0).or_insert(row.1);
        }
    }
    Ok(map)
}

pub fn analyze_compact(conn: &Connection, cfg: &ConfigPaths) -> Result<CompactAnalysis> {
    let now_ts = now_unix_secs();
    let since_ts = now_ts - ANALYSIS_WINDOW_DAYS * 86_400;

    let mut tool_map: HashMap<(String, i64), (u64, u64)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT conversation_id, step_index, COUNT(*), SUM(is_error)
             FROM request_tools
             WHERE created_ts >= ?1
             GROUP BY conversation_id, step_index",
        )?;
        let rows = stmt.query_map(params![since_ts], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?.max(0) as u64,
                r.get::<_, Option<i64>>(3)?.unwrap_or(0).max(0) as u64,
            ))
        })?;
        for row in rows.flatten() {
            tool_map.insert((row.0, row.1), (row.2, row.3));
        }
    }

    let conv_account_map = load_conv_account_map(conn, since_ts)?;

    let mut raw_rows: Vec<RawReqRow> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT r.conversation_id, r.step_index, r.created_ts, r.model,
                    r.input_tokens, r.cache_read_tokens, r.output_tokens,
                    CASE WHEN r.error_text != '' THEN 1 ELSE 0 END,
                    r.account_email,
                    CASE WHEN COALESCE(s.parent_conversation_id, '') != '' OR COALESCE(s.nesting_depth, 0) > 0 THEN 1 ELSE 0 END,
                    COALESCE(s.root_conversation_id, '')
             FROM requests r
             LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
             WHERE r.has_tokens = 1
               AND (r.input_tokens + r.cache_read_tokens) > 0
               AND r.created_ts >= ?1
             ORDER BY r.conversation_id, r.created_ts, r.step_index",
        )?;
        let rows = stmt.query_map(params![since_ts], |r| {
            Ok(RawReqRow {
                conv_id: r.get::<_, String>(0)?,
                step_index: r.get::<_, i64>(1)?,
                created_ts: r.get::<_, i64>(2)?,
                model: r.get::<_, String>(3)?,
                input_tokens: r.get::<_, i64>(4)?.max(0) as u64,
                cache_read_tokens: r.get::<_, i64>(5)?.max(0) as u64,
                output_tokens: r.get::<_, i64>(6)?.max(0) as u64,
                is_error: r.get::<_, i64>(7)? != 0,
                account_email: r.get::<_, String>(8)?,
                is_subagent: r.get::<_, i64>(9)? != 0,
                root_conv_id: r.get::<_, String>(10)?,
            })
        })?;
        for row in rows.flatten() {
            raw_rows.push(row);
        }
    }

    let mut root_by_conv: HashMap<String, Vec<RootReqRow>> = HashMap::new();
    let mut subagent_convs: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut model_weights: HashMap<String, f64> = HashMap::new();
    let mut model_max_ctx: HashMap<String, u64> = HashMap::new();
    let mut total_requests = 0u64;

    for row in &raw_rows {
        let ctx_tok = row.input_tokens.saturating_add(row.cache_read_tokens);
        if row.is_subagent {
            subagent_convs.insert(row.conv_id.clone());
            continue;
        }
        total_requests += 1;
        let trimmed_model = row.model.trim();
        if !trimmed_model.is_empty() {
            let w = recency_weight(now_ts, row.created_ts, RECENCY_HALF_LIFE_DAYS);
            *model_weights.entry(trimmed_model.to_string()).or_insert(0.0) += w;
            model_max_ctx
                .entry(trimmed_model.to_string())
                .and_modify(|m| *m = (*m).max(ctx_tok))
                .or_insert(ctx_tok);
        }
        root_by_conv
            .entry(row.conv_id.clone())
            .or_default()
            .push(RootReqRow {
                step_index: row.step_index,
                created_ts: row.created_ts,
                model: row.model.clone(),
                input_tokens: row.input_tokens,
                cache_read_tokens: row.cache_read_tokens,
                output_tokens: row.output_tokens,
                is_error: row.is_error,
            });
    }

    let subagent_sessions_excluded = subagent_convs.len() as u64;
    let primary_model = model_weights
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(m, _)| m.clone());
    let quota_pool = primary_model
        .as_deref()
        .map(|m| quota_pool_for_model(m).to_string());

    let window_profile = analyze_window_profile(&model_weights, &model_max_ctx);

    let mut accums: Vec<BucketAccum> = (0..BUCKET_SPECS.len())
        .map(|_| BucketAccum::default())
        .collect();
    let mut detected_compactions = 0u64;
    let mut post_compact_floors: Vec<u64> = Vec::new();
    let mut post_compact_uncached: Vec<u64> = Vec::new();
    let mut normal_hot_uncached: Vec<u64> = Vec::new();
    let mut normal_deltas: Vec<i64> = Vec::new();
    let mut weighted_peaks: Vec<(u64, f64)> = Vec::with_capacity(root_by_conv.len());

    for (conv_id, seq) in &root_by_conv {
        let mut uncensored_offset = 0u64;
        let mut uncensored_peak = 0u64;
        let mut post_compact_countdown = 0u8;
        let last_ts = seq.last().map(|r| r.created_ts).unwrap_or(now_ts);
        let sess_weight = recency_weight(now_ts, last_ts, RECENCY_HALF_LIFE_DAYS);

        for (i, r) in seq.iter().enumerate() {
            let ctx_tok = r.input_tokens.saturating_add(r.cache_read_tokens);
            let idx = bucket_index(ctx_tok);
            let b = &mut accums[idx];
            b.requests += 1;
            b.sum_ctx += ctx_tok as u128;
            b.sum_cache_read += r.cache_read_tokens as u128;
            b.sum_uncached += r.input_tokens as u128;
            b.sum_output += r.output_tokens as u128;
            if r.is_error {
                b.req_errors += 1;
            }
            if let Some(&(calls, errs)) = tool_map.get(&(conv_id.clone(), r.step_index)) {
                b.tool_calls += calls;
                b.tool_errors += errs;
            }

            let is_comp = is_compaction_step(seq, i);
            if is_comp {
                let prev_ctx = seq[i - 1]
                    .input_tokens
                    .saturating_add(seq[i - 1].cache_read_tokens);
                uncensored_offset = uncensored_offset.saturating_add(prev_ctx.saturating_sub(ctx_tok));
                detected_compactions += 1;
                post_compact_floors.push(ctx_tok);
                post_compact_countdown = 3;
            } else if i > 0 {
                let prev = &seq[i - 1];
                let prev_ctx = prev.input_tokens.saturating_add(prev.cache_read_tokens);
                let delta = (ctx_tok as i64).saturating_sub(prev_ctx as i64);
                if delta > 0 {
                    normal_deltas.push(delta);
                }

                let gap = r.created_ts - prev.created_ts;
                let same_model = r.model.trim() == prev.model.trim();
                let active_turn = same_model && (0..=ACTIVE_TURN_MAX_GAP_SECS).contains(&gap);

                if post_compact_countdown > 0 {
                    post_compact_uncached.push(r.input_tokens);
                    post_compact_countdown -= 1;
                } else if active_turn && r.cache_read_tokens > 0 {
                    normal_hot_uncached.push(r.input_tokens);
                }

                if active_turn {
                    b.hot_requests += 1;
                    b.hot_sum_ctx += ctx_tok as u128;
                    b.hot_sum_cache_read += r.cache_read_tokens as u128;
                    if r.cache_read_tokens == 0 && ctx_tok >= COLD_MISS_MIN_CTX_TOKENS {
                        b.unexpected_cold_misses += 1;
                    } else {
                        let req_w = recency_weight(now_ts, r.created_ts, RECENCY_HALF_LIFE_DAYS);
                        b.hot_uncached_samples.push((r.input_tokens as f64, req_w));
                    }
                }
            }

            let virtual_ctx = ctx_tok.saturating_add(uncensored_offset);
            if virtual_ctx > uncensored_peak {
                uncensored_peak = virtual_ctx;
            }
        }

        weighted_peaks.push((uncensored_peak, sess_weight));
    }

    let sim_ctx = SimulationContext::from_observations(
        post_compact_floors,
        post_compact_uncached,
        normal_hot_uncached,
        normal_deltas,
        window_profile.min_candidate_tokens,
    );

    let mut trajectories: Vec<SessionTrajectory> = Vec::with_capacity(root_by_conv.len());
    for seq in root_by_conv.values() {
        let last_ts = seq.last().map(|r| r.created_ts).unwrap_or(now_ts);
        let sess_weight = recency_weight(now_ts, last_ts, RECENCY_HALF_LIFE_DAYS);
        let mut steps = Vec::with_capacity(seq.len());

        for (i, r) in seq.iter().enumerate() {
            let ctx_tok = r.input_tokens.saturating_add(r.cache_read_tokens);
            if i == 0 {
                steps.push(TrajectoryStep {
                    is_init: true,
                    delta_or_init_ctx: ctx_tok as i64,
                    turn_input: r.input_tokens,
                    turn_output: r.output_tokens,
                    natural_cold: true,
                });
            } else if is_compaction_step(seq, i) {
                steps.push(TrajectoryStep {
                    is_init: false,
                    delta_or_init_ctx: sim_ctx.normal_step_delta,
                    turn_input: sim_ctx.normal_step_delta.max(0) as u64,
                    turn_output: r.output_tokens,
                    natural_cold: false,
                });
            } else {
                let prev_ctx = seq[i - 1]
                    .input_tokens
                    .saturating_add(seq[i - 1].cache_read_tokens);
                let delta = (ctx_tok as i64).saturating_sub(prev_ctx as i64);
                let natural_cold = r.cache_read_tokens == 0 && ctx_tok >= COLD_MISS_MIN_CTX_TOKENS;
                let eff_input = if natural_cold {
                    sim_ctx.normal_step_delta.max(0) as u64
                } else {
                    r.input_tokens
                };
                steps.push(TrajectoryStep {
                    is_init: false,
                    delta_or_init_ctx: delta,
                    turn_input: eff_input,
                    turn_output: r.output_tokens,
                    natural_cold,
                });
            }
        }
        trajectories.push(SessionTrajectory {
            recency_weight: sess_weight,
            steps,
        });
    }

    let drain_intervals = if let Some(ref pool) = quota_pool {
        let mut pool_reqs_by_account: HashMap<String, Vec<PoolRequest>> = HashMap::new();
        let mut unattributed_ts: Vec<i64> = Vec::new();
        for row in &raw_rows {
            if quota_pool_for_model(row.model.trim()) != pool.as_str() {
                continue;
            }
            let effective_email = if !row.account_email.trim().is_empty() {
                Some(row.account_email.trim().to_string())
            } else if let Some(e) = conv_account_map.get(&row.conv_id) {
                Some(e.clone())
            } else if !row.root_conv_id.is_empty() {
                conv_account_map.get(&row.root_conv_id).cloned()
            } else {
                None
            };
            if let Some(email) = effective_email {
                pool_reqs_by_account
                    .entry(email)
                    .or_default()
                    .push(PoolRequest {
                        created_ts: row.created_ts,
                        input_tokens: row.input_tokens,
                        cache_read_tokens: row.cache_read_tokens,
                        output_tokens: row.output_tokens,
                    });
            } else {
                unattributed_ts.push(row.created_ts);
            }
        }
        for reqs in pool_reqs_by_account.values_mut() {
            reqs.sort_by_key(|r| r.created_ts);
        }
        unattributed_ts.sort_unstable();

        let mut snapshots = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT account_email, ts, remaining_fraction, reset_time
             FROM quota_snapshots
             WHERE pool = ?1 AND ts >= ?2
               AND conversation_id != '' AND model != 'live-poll'
               AND account_email != ''
             ORDER BY account_email, ts",
        )?;
        let rows = stmt.query_map(params![pool, since_ts], |r| {
            Ok(TelemetryQuotaRow {
                account_email: r.get::<_, String>(0)?,
                ts: r.get::<_, i64>(1)?,
                remaining_fraction: r.get::<_, f64>(2)?,
                reset_time: r.get::<_, String>(3)?,
            })
        })?;
        for row in rows.flatten() {
            snapshots.push(row);
        }

        extract_lower_envelope_intervals(
            &snapshots,
            &pool_reqs_by_account,
            &unattributed_ts,
            now_ts,
            RECENCY_HALF_LIFE_DAYS,
        )
    } else {
        Vec::new()
    };

    let quota_samples = drain_intervals.len() as u64;
    let bucket_quotas = aggregate_bucket_quotas(&drain_intervals);
    let cost_model = fit_quota_cost_model(&drain_intervals);

    let buckets: Vec<ContextBucketStat> = BUCKET_SPECS
        .iter()
        .enumerate()
        .map(|(idx, spec)| {
            let acc = &accums[idx];
            let qagg = &bucket_quotas[idx];
            let cache_hit_pct = if acc.sum_ctx > 0 {
                round1((acc.sum_cache_read as f64 / acc.sum_ctx as f64) * 100.0)
            } else {
                0.0
            };
            let avg_uncached_tokens = if acc.requests > 0 {
                (acc.sum_uncached as f64 / acc.requests as f64).round()
            } else {
                0.0
            };
            let avg_output_tokens = if acc.requests > 0 {
                (acc.sum_output as f64 / acc.requests as f64).round()
            } else {
                0.0
            };
            let req_error_pct = if acc.requests > 0 {
                round2((acc.req_errors as f64 / acc.requests as f64) * 100.0)
            } else {
                0.0
            };
            let tool_error_pct = if acc.tool_calls > 0 {
                round2((acc.tool_errors as f64 / acc.tool_calls as f64) * 100.0)
            } else {
                0.0
            };
            let hot_cache_hit_pct = if acc.hot_sum_ctx > 0 {
                round1((acc.hot_sum_cache_read as f64 / acc.hot_sum_ctx as f64) * 100.0)
            } else {
                0.0
            };
            let mut hot_samples = acc.hot_uncached_samples.clone();
            let median_hot_uncached_tokens = weighted_median(&mut hot_samples)
                .map(|v| v.round())
                .unwrap_or(0.0);
            let unexpected_cold_miss_pct = if acc.hot_requests > 0 {
                round2((acc.unexpected_cold_misses as f64 / acc.hot_requests as f64) * 100.0)
            } else {
                0.0
            };

            ContextBucketStat {
                label: spec.label.to_string(),
                lower_tokens: spec.lower,
                upper_tokens: spec.upper,
                requests: acc.requests,
                cache_hit_pct,
                avg_uncached_tokens,
                avg_output_tokens,
                req_error_pct,
                tool_error_pct,
                quota_windows: qagg.windows,
                quota_reqs: qagg.reqs,
                quota_pct_per_req: qagg.robust_pct_per_req,
                hot_requests: acc.hot_requests,
                hot_cache_hit_pct,
                median_hot_uncached_tokens,
                unexpected_cold_miss_pct,
                tool_calls: acc.tool_calls,
            }
        })
        .collect();

    weighted_peaks.sort_by_key(|(v, _)| *v);
    let total_sessions = weighted_peaks.len() as u64;
    let peak_p50 = weighted_percentile_u64(&weighted_peaks, 0.50);
    let peak_p75 = weighted_percentile_u64(&weighted_peaks, 0.75);
    let peak_p80 = weighted_percentile_u64(&weighted_peaks, 0.80);
    let peak_p90 = weighted_percentile_u64(&weighted_peaks, 0.90);
    let peak_p95 = weighted_percentile_u64(&weighted_peaks, 0.95);
    let peak_max = weighted_peaks.last().map(|(v, _)| *v).unwrap_or(0);

    let quota_knee_tokens = detect_quota_knee(&buckets);
    let (quality_knee_tokens, quality_knee_reason) = match detect_quality_knee(&buckets, &accums) {
        Some((tok, reason)) => (Some(tok), Some(reason.to_string())),
        None => (None, None),
    };

    let confidence = if total_sessions >= MIN_SESSIONS_HIGH
        && quota_samples >= MIN_QUOTA_SAMPLES_HIGH
        && cost_model.calibrated_from_telemetry
    {
        "high"
    } else if total_sessions >= MIN_SESSIONS_MEDIUM {
        "medium"
    } else {
        "low"
    }
    .to_string();

    let auto_tune = load_auto_tune_config(cfg);
    let strategies = select_pareto_strategies(
        &trajectories,
        &cost_model,
        &sim_ctx,
        &window_profile,
        quality_knee_tokens,
        &confidence,
    );
    let (recommended_value, recommended_tokens) =
        select_strategy_tokens(&strategies, &auto_tune.strategy);
    let window_warning = build_window_warning(&window_profile, recommended_tokens);

    Ok(CompactAnalysis {
        window_days: ANALYSIS_WINDOW_DAYS,
        current_override: get_env_value(cfg, COMPACT_ENV_VAR),
        primary_model,
        quota_pool,
        total_sessions,
        subagent_sessions_excluded,
        detected_compactions,
        total_requests,
        quota_samples,
        peak_p50,
        peak_p75,
        peak_p80,
        peak_p90,
        peak_p95,
        peak_max,
        quota_knee_tokens,
        quality_knee_tokens,
        quality_knee_reason,
        hysteresis_tokens: window_profile.hysteresis_tokens,
        effective_window_tokens: window_profile.effective_window_tokens,
        window_warning,
        confidence,
        recommended_value,
        recommended_tokens,
        strategies,
        buckets,
        auto_tune,
    })
}

pub fn apply_strategy(
    conn: &Connection,
    cfg: &ConfigPaths,
    strategy: &str,
) -> Result<CompactAnalysis> {
    let valid_strategy = validate_strategy(strategy)?;
    let analysis = analyze_compact(conn, cfg)?;
    let (value, _) = select_strategy_tokens(&analysis.strategies, &valid_strategy);

    let mut patch = BTreeMap::new();
    patch.insert(COMPACT_ENV_VAR.to_string(), Some(value.clone()));
    patch_env(cfg, &patch)?;

    let mut state = load_auto_tune_config(cfg);
    let now = now_unix_secs();
    state.strategy = valid_strategy.clone();
    state.last_run_ts = Some(now);
    state.last_applied_value = Some(value.clone());
    state.last_applied_ts = Some(now);
    state.last_reason = Some(format!("applied:{valid_strategy}:{value}"));
    save_auto_tune_config(cfg, &state)?;

    analyze_compact(conn, cfg)
}

pub fn update_auto_tune(
    conn: &Connection,
    cfg: &ConfigPaths,
    enabled: bool,
    strategy: Option<&str>,
) -> Result<CompactAnalysis> {
    let mut state = load_auto_tune_config(cfg);
    if let Some(s) = strategy {
        state.strategy = validate_strategy(s)?;
    }
    state.enabled = enabled;
    if !enabled {
        state.last_reason = Some("disabled".to_string());
    }
    save_auto_tune_config(cfg, &state)?;

    if enabled {
        let _ = evaluate_auto_tune_once(conn, cfg, true)?;
    }
    analyze_compact(conn, cfg)
}

fn evaluate_auto_tune_once(
    conn: &Connection,
    cfg: &ConfigPaths,
    force_run: bool,
) -> Result<Option<String>> {
    let state = load_auto_tune_config(cfg);
    if !state.enabled {
        return Ok(None);
    }
    let now = now_unix_secs();
    if !force_run {
        if let Some(last) = state.last_run_ts {
            if now - last < AUTO_TUNE_INTERVAL_SECS {
                return Ok(None);
            }
        }
    }

    let analysis = analyze_compact(conn, cfg)?;
    let _cfg_guard = crate::fs_atomic::config_mutex()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut state = load_auto_tune_config(cfg);
    if !state.enabled {
        return Ok(None);
    }
    state.last_run_ts = Some(now);

    if analysis.confidence == "low" {
        state.last_reason = Some("low_confidence".to_string());
        save_auto_tune_config(cfg, &state)?;
        return Ok(None);
    }

    let (target_value, target_tokens) =
        select_strategy_tokens(&analysis.strategies, &state.strategy);

    let current_tokens = analysis
        .current_override
        .as_deref()
        .and_then(parse_absolute_compact_tokens);
    let needs_update = match current_tokens {
        Some(cur) => cur.abs_diff(target_tokens) >= analysis.hysteresis_tokens,
        None => analysis.current_override.as_deref() != Some(target_value.as_str()),
    };

    if !needs_update {
        state.last_reason = Some("within_hysteresis".to_string());
        save_auto_tune_config(cfg, &state)?;
        return Ok(None);
    }

    let mut patch = BTreeMap::new();
    patch.insert(COMPACT_ENV_VAR.to_string(), Some(target_value.clone()));
    patch_env(cfg, &patch)?;

    state.last_applied_value = Some(target_value.clone());
    state.last_applied_ts = Some(now);
    state.last_reason = Some(format!("auto_applied:{}:{target_value}", state.strategy));
    save_auto_tune_config(cfg, &state)?;
    Ok(Some(target_value))
}

pub fn run_scheduled_auto_tune(paths: &AppPaths) -> Result<Option<String>> {
    let cfg = ConfigPaths::from_app(paths);
    let state = load_auto_tune_config(&cfg);
    if !state.enabled {
        return Ok(None);
    }
    let conn = open_stats_db(&paths.stats_db)?;
    evaluate_auto_tune_once(&conn, &cfg, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_stats_db;
    use quota::QuotaCostModel;
    use std::path::PathBuf;

    fn temp_sandbox(name: &str) -> (ConfigPaths, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "agy-compact-tune-{name}-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        (ConfigPaths::under(&root), root)
    }

    struct TestReq<'a> {
        conv: &'a str,
        step: i64,
        ts: i64,
        model: &'a str,
        input: u64,
        cache_read: u64,
        output: u64,
        email: &'a str,
    }

    fn insert_req(conn: &Connection, req: &TestReq<'_>) {
        let total = req.input + req.cache_read + req.output;
        conn.execute(
            "INSERT INTO requests (
                conversation_id, step_index, created_ts, model,
                input_tokens, cache_read_tokens, output_tokens, total_tokens,
                has_tokens, error_text, account_email
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, '', ?9)",
            params![
                req.conv,
                req.step,
                req.ts,
                req.model,
                req.input as i64,
                req.cache_read as i64,
                req.output as i64,
                total as i64,
                req.email,
            ],
        )
        .unwrap();
    }

    fn insert_session(conn: &Connection, conv: &str, parent: &str, root: &str, depth: i64) {
        conn.execute(
            "INSERT INTO sessions (conversation_id, parent_conversation_id, root_conversation_id, nesting_depth)
             VALUES (?1, ?2, ?3, ?4)",
            params![conv, parent, root, depth],
        )
        .unwrap();
    }

    struct TestQuota<'a> {
        ts: i64,
        conv: &'a str,
        email: &'a str,
        model: &'a str,
        pool: &'a str,
        frac: f64,
        reset_time: &'a str,
    }

    fn insert_quota(conn: &Connection, q: &TestQuota<'_>) {
        conn.execute(
            "INSERT OR IGNORE INTO quota_snapshots (
                ts, conversation_id, account_email, model, pool, remaining_fraction, reset_time
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![q.ts, q.conv, q.email, q.model, q.pool, q.frac, q.reset_time],
        )
        .unwrap();
    }

    #[test]
    fn pareto_respects_window_caps_quality_knee_and_low_confidence_defaults() {
        let mut mw_200k = HashMap::new();
        mw_200k.insert("claude-sonnet-4-5".to_string(), 100.0);
        let max_200k = HashMap::new();
        let prof_200k = analyze_window_profile(&mw_200k, &max_200k);
        assert_eq!(prof_200k.effective_window_tokens, 200_000);
        assert_eq!(prof_200k.max_safe_tokens, 150_000);
        assert_eq!(prof_200k.hysteresis_tokens, 25_000);

        let low_200k = select_pareto_strategies(
            &[],
            &QuotaCostModel::fallback_physics(),
            &SimulationContext::from_observations(vec![], vec![], vec![], vec![], 75_000),
            &prof_200k,
            None,
            "low",
        );
        assert_eq!(select_strategy_tokens(&low_200k, STRATEGY_QUOTA_SAVER).1, 100_000);
        assert_eq!(select_strategy_tokens(&low_200k, STRATEGY_BALANCED).1, 125_000);
        assert_eq!(select_strategy_tokens(&low_200k, STRATEGY_CONTINUITY).1, 150_000);

        let mut mw_1m = HashMap::new();
        mw_1m.insert("gemini-4-neon-medium".to_string(), 100.0);
        let prof_1m = analyze_window_profile(&mw_1m, &HashMap::new());
        let mut trajs = Vec::new();
        for i in 0..40u64 {
            let peak = 180_000 + (i % 10) * 35_000;
            let mut steps = vec![TrajectoryStep {
                is_init: true,
                delta_or_init_ctx: 25_000,
                turn_input: 25_000,
                turn_output: 800,
                natural_cold: true,
            }];
            let mut cur = 25_000;
            while cur < peak {
                steps.push(TrajectoryStep {
                    is_init: false,
                    delta_or_init_ctx: 5_000,
                    turn_input: 3_000,
                    turn_output: 800,
                    natural_cold: false,
                });
                cur += 5_000;
            }
            trajs.push(SessionTrajectory {
                recency_weight: 1.0,
                steps,
            });
        }
        let sim_ctx = SimulationContext::from_observations(vec![], vec![], vec![], vec![], 150_000);
        let capped = select_pareto_strategies(
            &trajs,
            &QuotaCostModel::fallback_physics(),
            &sim_ctx,
            &prof_1m,
            Some(225_000),
            "high",
        );
        let (_, qs) = select_strategy_tokens(&capped, STRATEGY_QUOTA_SAVER);
        let (_, bal) = select_strategy_tokens(&capped, STRATEGY_BALANCED);
        let (_, cont) = select_strategy_tokens(&capped, STRATEGY_CONTINUITY);
        assert!(qs <= bal && bal <= cont);
        assert!(cont <= 225_000);
    }

    #[test]
    fn lower_envelope_filters_ping_pong_live_poll_and_unattributed_overlap() {
        let now = 1_800_000_000i64;
        let rt = "2027-01-15T15:00:00Z".to_string();
        let snapshots = vec![
            TelemetryQuotaRow {
                account_email: "a@b.com".into(),
                ts: now - 100,
                remaining_fraction: 0.90,
                reset_time: rt.clone(),
            },
            TelemetryQuotaRow {
                account_email: "a@b.com".into(),
                ts: now - 80,
                remaining_fraction: 0.88,
                reset_time: rt.clone(),
            },
            TelemetryQuotaRow {
                account_email: "a@b.com".into(),
                ts: now - 78,
                remaining_fraction: 0.90,
                reset_time: rt.clone(),
            },
            TelemetryQuotaRow {
                account_email: "a@b.com".into(),
                ts: now - 76,
                remaining_fraction: 0.88,
                reset_time: rt.clone(),
            },
            TelemetryQuotaRow {
                account_email: "a@b.com".into(),
                ts: now - 60,
                remaining_fraction: 0.86,
                reset_time: rt,
            },
        ];

        let mut reqs = HashMap::new();
        reqs.insert(
            "a@b.com".to_string(),
            vec![
                PoolRequest {
                    created_ts: now - 90,
                    input_tokens: 4_000,
                    cache_read_tokens: 116_000,
                    output_tokens: 1_000,
                },
                PoolRequest {
                    created_ts: now - 70,
                    input_tokens: 4_000,
                    cache_read_tokens: 116_000,
                    output_tokens: 1_000,
                },
            ],
        );

        let clean = extract_lower_envelope_intervals(&snapshots, &reqs, &[], now, 14.0);
        assert_eq!(clean.len(), 2);
        assert!((clean[0].drop_pct - 2.0).abs() < 1e-6);
        assert!((clean[1].drop_pct - 2.0).abs() < 1e-6);

        let contaminated =
            extract_lower_envelope_intervals(&snapshots, &reqs, &[now - 70], now, 14.0);
        assert_eq!(contaminated.len(), 1);
    }

    #[test]
    fn ratchet_resistance_recovers_threshold_from_175k_censored_sessions() {
        let (cfg, root) = temp_sandbox("ratchet");
        let conn = open_stats_db(&root.join("stats.db")).unwrap();
        let now = now_unix_secs();

        let mut max_observed_ctx = 0u64;
        for s in 0..40i64 {
            let conv = format!("censored-{s}");
            insert_session(&conn, &conv, "", &conv, 0);
            let base_ts = now - 3600 * (s + 1);
            let target_uncensored = 140_000u64 + ((s as u64) % 10) * 32_000;
            let mut step = 0i64;
            let mut total_added = 25_000u64;
            let mut cur_ctx = 25_000u64;

            while total_added <= target_uncensored {
                let is_cold = step == 0 || cur_ctx == 24_000;
                let cr = if is_cold { 0 } else { cur_ctx.saturating_sub(5_000) };
                let inp = cur_ctx - cr;
                max_observed_ctx = max_observed_ctx.max(cur_ctx);
                insert_req(
                    &conn,
                    &TestReq {
                        conv: &conv,
                        step,
                        ts: base_ts + step * 20,
                        model: "gemini-4-neon-medium",
                        input: inp,
                        cache_read: cr,
                        output: 800,
                        email: "a@b.com",
                    },
                );
                step += 1;
                total_added += 5_000;
                cur_ctx += 5_000;
                if cur_ctx >= 175_000 {
                    cur_ctx = 24_000;
                }
            }
        }

        assert!(max_observed_ctx < 175_000);
        let report = analyze_compact(&conn, &cfg).unwrap();
        assert_eq!(report.total_sessions, 40);
        assert!(report.detected_compactions >= 20);
        assert!(
            report.peak_p80 > 260_000,
            "uncensored peak_p80 should exceed 260K, got {}",
            report.peak_p80
        );
        let (_, bal) = select_strategy_tokens(&report.strategies, STRATEGY_BALANCED);
        let (_, cont) = select_strategy_tokens(&report.strategies, STRATEGY_CONTINUITY);
        assert!(
            bal >= 200_000,
            "balanced should escape 175K ceiling, got {bal}"
        );
        assert!(
            cont >= 250_000,
            "continuity should escape 175K ceiling, got {cont}"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn majority_200k_window_caps_recommendations_and_quality_signals_trigger() {
        let (cfg, root) = temp_sandbox("cap_200k_and_quality");
        let conn = open_stats_db(&root.join("stats.db")).unwrap();
        let now = now_unix_secs();

        for s in 0..20i64 {
            let conv = format!("c200-{s}");
            insert_session(&conn, &conv, "", &conv, 0);
            let base_ts = now - 3600 * (s + 1);
            let mut ctx = 30_000u64;
            for step in 0..16i64 {
                let cr = if step == 0 { 0 } else { ctx - 3_000 };
                insert_req(
                    &conn,
                    &TestReq {
                        conv: &conv,
                        step,
                        ts: base_ts + step * 20,
                        model: "claude-sonnet-4-5",
                        input: ctx - cr,
                        cache_read: cr,
                        output: 800,
                        email: "a@b.com",
                    },
                );
                ctx = (ctx + 10_000).min(190_000);
            }
        }

        let rep = analyze_compact(&conn, &cfg).unwrap();
        assert_eq!(rep.effective_window_tokens, 200_000);
        assert_eq!(rep.hysteresis_tokens, 25_000);
        assert!(rep.window_warning.is_none());
        for opt in &rep.strategies {
            assert!(
                opt.tokens <= 150_000,
                "200K model recommendation must stay <= 150K, got {}",
                opt.tokens
            );
        }

        let _ = fs::remove_dir_all(root);

        let (cfg2, root2) = temp_sandbox("cold_miss_quality");
        let conn2 = open_stats_db(&root2.join("stats.db")).unwrap();
        for s in 0..20i64 {
            let conv = format!("cm-{s}");
            insert_session(&conn2, &conv, "", &conv, 0);
            let base_ts = now - 3600 * (s + 1);
            for step in 0..6i64 {
                let (ctx, is_cold_bug) = match step {
                    0..=2 => (120_000 + step as u64 * 4_000, false),
                    _ => (260_000 + (step - 3) as u64 * 4_000, step == 4),
                };
                let (inp, cr) = if step == 0 || is_cold_bug {
                    (ctx, 0)
                } else {
                    (3_000, ctx - 3_000)
                };
                insert_req(
                    &conn2,
                    &TestReq {
                        conv: &conv,
                        step,
                        ts: base_ts + step * 20,
                        model: "gemini-4-neon-medium",
                        input: inp,
                        cache_read: cr,
                        output: 800,
                        email: "a@b.com",
                    },
                );
            }
        }
        let rep2 = analyze_compact(&conn2, &cfg2).unwrap();
        assert_eq!(rep2.quality_knee_tokens, Some(250_000));
        assert_eq!(
            rep2.quality_knee_reason.as_deref(),
            Some("cold_miss_spike")
        );
        let _ = fs::remove_dir_all(root2);
    }

    #[test]
    fn deconfounded_quality_ignores_model_switch_and_catches_tool_error_spike() {
        let (cfg, root) = temp_sandbox("quality");
        let conn = open_stats_db(&root.join("stats.db")).unwrap();
        let now = now_unix_secs();

        for s in 0..20i64 {
            let conv = format!("q-{s}");
            insert_session(&conn, &conv, "", &conv, 0);
            let base_ts = now - 3600 * (s + 1);
            for step in 0..8i64 {
                let (ctx, model, is_switch_or_idle, ts_offset) = match step {
                    0 => (120_000, "gemini-4-neon-medium", false, 0),
                    1 => (125_000, "gemini-4-neon-medium", false, 20),
                    2 => (130_000, "gemini-4-neon-medium", false, 40),
                    3 => (135_000, "gemini-4-neon-medium", false, 60),
                    4 => (310_000, "gemini-4-neon-xhigh", true, 80),
                    5 => (315_000, "gemini-4-neon-xhigh", false, 100),
                    6 => (320_000, "gemini-4-neon-xhigh", false, 120),
                    _ => (325_000, "gemini-4-neon-xhigh", true, 600),
                };
                let (inp, cr) = if is_switch_or_idle {
                    (ctx, 0)
                } else {
                    (3_000, ctx - 3_000)
                };
                insert_req(
                    &conn,
                    &TestReq {
                        conv: &conv,
                        step,
                        ts: base_ts + ts_offset,
                        model,
                        input: inp,
                        cache_read: cr,
                        output: 800,
                        email: "a@b.com",
                    },
                );
            }
        }

        let clean_report = analyze_compact(&conn, &cfg).unwrap();
        assert_eq!(
            clean_report.quality_knee_tokens, None,
            "model switch and idle TTL cold misses should not trigger false quality knee"
        );

        for s in 0..20i64 {
            let conv = format!("q-{s}");
            let base_ts = now - 3600 * (s + 1);
            for step in 1..=3i64 {
                for t in 0..3i64 {
                    conn.execute(
                        "INSERT INTO request_tools (conversation_id, step_index, tool_idx, created_ts, tool_name, is_error)
                         VALUES (?1, ?2, ?3, ?4, 'bash', ?5)",
                        params![conv, step, t, base_ts + step * 20, if s == 0 && step == 1 && t == 0 { 1 } else { 0 }],
                    )
                    .unwrap();
                }
            }
            for step in 5..=6i64 {
                for t in 0..3i64 {
                    conn.execute(
                        "INSERT INTO request_tools (conversation_id, step_index, tool_idx, created_ts, tool_name, is_error)
                         VALUES (?1, ?2, ?3, ?4, 'bash', ?5)",
                        params![conv, step, t, base_ts + step * 20, if t == 0 { 1 } else { 0 }],
                    )
                    .unwrap();
                }
            }
        }

        let degraded = analyze_compact(&conn, &cfg).unwrap();
        assert_eq!(degraded.quality_knee_tokens, Some(300_000));
        assert_eq!(degraded.quality_knee_reason.as_deref(), Some("tool_error_spike"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn subagent_exclusion_and_mixed_window_warning() {
        let (cfg, root) = temp_sandbox("subagent_mixed");
        let conn = open_stats_db(&root.join("stats.db")).unwrap();
        let now = now_unix_secs();

        for s in 0..20i64 {
            let conv = format!("root-{s}");
            insert_session(&conn, &conv, "", &conv, 0);
            let base_ts = now - 3600 * (s + 1);
            let model = if s < 17 {
                "gemini-4-neon-medium"
            } else {
                "claude-sonnet-4-5"
            };
            let peak = if s < 17 { 280_000u64 } else { 150_000u64 };
            let mut ctx = 40_000u64;
            for step in 0..10i64 {
                let cr = if step == 0 { 0 } else { ctx - 3_000 };
                insert_req(
                    &conn,
                    &TestReq {
                        conv: &conv,
                        step,
                        ts: base_ts + step * 20,
                        model,
                        input: ctx - cr,
                        cache_read: cr,
                        output: 800,
                        email: "a@b.com",
                    },
                );
                ctx = (ctx + (peak - 40_000) / 9).min(peak);
            }
        }

        for s in 0..20i64 {
            let sub = format!("sub-{s}");
            insert_session(&conn, &sub, "root-0", "root-0", 1);
            insert_req(
                &conn,
                &TestReq {
                    conv: &sub,
                    step: 0,
                    ts: now - 300 - s * 10,
                    model: "gemini-4-neon-medium",
                    input: 50_000,
                    cache_read: 0,
                    output: 500,
                    email: "a@b.com",
                },
            );
        }

        let report = analyze_compact(&conn, &cfg).unwrap();
        assert_eq!(report.total_sessions, 20);
        assert_eq!(report.subagent_sessions_excluded, 20);
        assert!(report.peak_p50 >= 250_000);
        let warn = report
            .window_warning
            .as_ref()
            .expect("mixed 200K + 1M usage should emit window_warning");
        assert_eq!(warn.min_window_tokens, 200_000);
        assert_eq!(warn.max_window_tokens, 1_048_576);
        assert!(warn.small_window_models.iter().any(|m| m == "claude-sonnet-4-5"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn analyze_detects_quota_knee_and_autotune_respects_hysteresis_and_manual_override() {
        let (cfg, root) = temp_sandbox("knee");
        let db_path = root.join("stats.db");
        let conn = open_stats_db(&db_path).unwrap();
        let now = now_unix_secs();

        for s in 0..35i64 {
            let conv = format!("conv-{s}");
            let base_ts = now - 3600 * (s + 2);
            let ctx = if s < 20 {
                120_000u64
            } else if s < 28 {
                230_000u64
            } else {
                270_000u64
            };
            let model = if s >= 28 {
                "gemini-4-neon-xhigh"
            } else {
                "gemini-4-neon-medium"
            };
            for step in 0..3i64 {
                let ts = base_ts + step * 30;
                insert_req(
                    &conn,
                    &TestReq {
                        conv: &conv,
                        step,
                        ts,
                        model,
                        input: 5_000,
                        cache_read: ctx - 5_000,
                        output: 1_000,
                        email: "",
                    },
                );
            }
            let drop_frac = if ctx >= 250_000 { 0.018 } else { 0.009 };
            insert_quota(
                &conn,
                &TestQuota {
                    ts: base_ts - 10,
                    conv: &conv,
                    email: "a@b.com",
                    model,
                    pool: "gemini-5h",
                    frac: 0.90,
                    reset_time: "",
                },
            );
            insert_quota(
                &conn,
                &TestQuota {
                    ts: base_ts + 70,
                    conv: &conv,
                    email: "a@b.com",
                    model,
                    pool: "gemini-5h",
                    frac: 0.90 - drop_frac,
                    reset_time: "",
                },
            );
            insert_quota(
                &conn,
                &TestQuota {
                    ts: base_ts + 160,
                    conv: &conv,
                    email: "a@b.com",
                    model,
                    pool: "gemini-5h",
                    frac: 0.90 - drop_frac * 2.0,
                    reset_time: "",
                },
            );
            insert_quota(
                &conn,
                &TestQuota {
                    ts: base_ts + 165,
                    conv: "",
                    email: "a@b.com",
                    model: "live-poll",
                    pool: "gemini-5h",
                    frac: 0.50,
                    reset_time: "",
                },
            );
        }

        let report = analyze_compact(&conn, &cfg).unwrap();
        assert_eq!(report.total_sessions, 35);
        assert_eq!(report.primary_model.as_deref(), Some("gemini-4-neon-medium"));
        assert_eq!(report.quota_pool.as_deref(), Some("gemini-5h"));
        assert_eq!(report.quota_knee_tokens, Some(250_000));
        assert_eq!(report.hysteresis_tokens, 50_000);

        let enabled = update_auto_tune(&conn, &cfg, true, Some(STRATEGY_BALANCED)).unwrap();
        assert!(enabled.auto_tune.enabled);
        assert_eq!(
            enabled.current_override.as_deref(),
            Some(enabled.recommended_value.as_str())
        );

        assert_eq!(evaluate_auto_tune_once(&conn, &cfg, true).unwrap(), None);
        assert_eq!(
            load_auto_tune_config(&cfg).last_reason.as_deref(),
            Some("within_hysteresis")
        );

        mark_manual_override(&cfg).unwrap();
        let after_manual = load_auto_tune_config(&cfg);
        assert!(!after_manual.enabled);
        assert_eq!(after_manual.last_reason.as_deref(), Some("manual_override"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn low_confidence_does_not_overwrite_env() {
        let (cfg, root) = temp_sandbox("low");
        let db_path = root.join("stats.db");
        let conn = open_stats_db(&db_path).unwrap();

        let mut patch = BTreeMap::new();
        patch.insert(COMPACT_ENV_VAR.to_string(), Some("150K".to_string()));
        patch_env(&cfg, &patch).unwrap();

        let report = update_auto_tune(&conn, &cfg, true, Some(STRATEGY_BALANCED)).unwrap();
        assert_eq!(report.confidence, "low");
        assert_eq!(report.current_override.as_deref(), Some("150K"));
        assert_eq!(report.auto_tune.last_reason.as_deref(), Some("low_confidence"));

        let _ = fs::remove_dir_all(root);
    }
}
