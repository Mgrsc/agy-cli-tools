use crate::pricing::{ModelPrice, PricingEngine};
use anyhow::Result;
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone};
use rusqlite::{params_from_iter, types::Value as SqlValue, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QueryFilter {
    pub range: Option<String>,
    pub from_ts: Option<i64>,
    pub to_ts: Option<i64>,
    pub project: Option<String>,
    pub model: Option<String>,
    pub account: Option<String>,
    pub conversation_id: Option<String>,
}

impl QueryFilter {
    pub fn resolve_bounds(&self) -> (Option<i64>, Option<i64>) {
        if self.from_ts.is_some() || self.to_ts.is_some() {
            return (self.from_ts, self.to_ts);
        }
        let Some(raw) = self.range.as_deref().map(str::trim) else {
            return (None, None);
        };
        if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
            return (None, None);
        }

        let now = Local::now();
        let today_start = now
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|dt| Local.from_local_datetime(&dt).single())
            .map(|dt| dt.timestamp())
            .unwrap_or_else(|| now.timestamp() - 86_400);

        match raw.to_lowercase().as_str() {
            "today" | "1d" => (Some(today_start), None),
            "yesterday" => (Some(today_start - 86_400), Some(today_start)),
            "24h" => (Some(now.timestamp() - 86_400), None),
            "7d" => (Some(today_start - 6 * 86_400), None),
            "14d" => (Some(today_start - 13 * 86_400), None),
            "30d" => (Some(today_start - 29 * 86_400), None),
            "90d" => (Some(today_start - 89 * 86_400), None),
            "month" => {
                let first =
                    NaiveDate::from_ymd_opt(now.date_naive().year(), now.date_naive().month(), 1)
                        .and_then(|d| d.and_hms_opt(0, 0, 0))
                        .and_then(|dt| Local.from_local_datetime(&dt).single())
                        .map(|dt| dt.timestamp());
                (first, None)
            }
            other => {
                if let Some((a, b)) = other.split_once("..") {
                    let from = parse_day_bound(a.trim(), false);
                    let to = parse_day_bound(b.trim(), true);
                    (from, to)
                } else if let Some(d) = parse_day_bound(other, false) {
                    (Some(d), Some(d + 86_400))
                } else {
                    (None, None)
                }
            }
        }
    }
}

use chrono::Datelike;

fn parse_day_bound(s: &str, end_exclusive: bool) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
    let target = if end_exclusive {
        d + Duration::days(1)
    } else {
        d
    };
    let dt = target.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&dt)
        .single()
        .map(|v| v.timestamp())
}

fn build_where(filter: &QueryFilter) -> (String, Vec<SqlValue>) {
    let mut clauses = vec!["1=1".to_string()];
    let mut vals: Vec<SqlValue> = Vec::new();
    let (from_ts, to_ts) = filter.resolve_bounds();

    if let Some(f) = from_ts {
        clauses.push("r.created_ts >= ?".to_string());
        vals.push(SqlValue::Integer(f));
    }
    if let Some(t) = to_ts {
        clauses.push("r.created_ts < ?".to_string());
        vals.push(SqlValue::Integer(t));
    }
    if let Some(proj) = filter
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("COALESCE(s.project_name, '(unassigned)') = ?".to_string());
        vals.push(SqlValue::Text(proj.to_string()));
    }
    if let Some(model) = filter
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("(r.model = ? OR r.model_family = ?)".to_string());
        vals.push(SqlValue::Text(model.to_string()));
        vals.push(SqlValue::Text(model.to_string()));
    }
    if let Some(acc) = filter
        .account
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if acc == "(unknown)" {
            clauses.push("r.account_email = ''".to_string());
        } else {
            clauses.push("r.account_email = ?".to_string());
            vals.push(SqlValue::Text(acc.to_string()));
        }
    }
    if let Some(cid) = filter
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("r.conversation_id = ?".to_string());
        vals.push(SqlValue::Text(cid.to_string()));
    }

    (clauses.join(" AND "), vals)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SummaryStats {
    pub total_requests: u64,
    pub token_tracked_requests: u64,
    pub priced_requests: u64,
    pub priced_coverage_pct: f64,
    pub session_count: u64,
    pub project_count: u64,
    pub model_count: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub estimated_cost_usd: f64,
    pub input_cost_usd: f64,
    pub cache_read_cost_usd: f64,
    pub output_cost_usd: f64,
    pub error_requests: u64,
    pub tool_calls_total: u64,
    pub top_models: Vec<ModelRow>,
    pub top_projects: Vec<ProjectRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimeSeriesPoint {
    pub bucket: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
    pub cache_hit_rate_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VariantBreakdown {
    pub variant: String,
    pub model_version: String,
    pub requests: u64,
    pub share_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelRow {
    pub model: String,
    pub model_family: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub estimated_cost_usd: f64,
    pub pricing_source: String,
    pub matched_price_key: String,
    pub error_requests: u64,
    #[serde(default)]
    pub variants: Vec<VariantBreakdown>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectRow {
    pub project_name: String,
    pub workspace_path: String,
    pub sessions: u64,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub estimated_cost_usd: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountRow {
    pub account_email: String,
    pub plan_tier: String,
    pub sessions: u64,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub estimated_cost_usd: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRow {
    pub conversation_id: String,
    pub title: String,
    pub project_name: String,
    pub workspace_path: String,
    pub parent_conversation_id: String,
    pub root_conversation_id: String,
    pub nesting_depth: i64,
    pub agent_name: String,
    pub subagent_count: u64,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub estimated_cost_usd: f64,
    pub primary_model: String,
    #[serde(default)]
    pub primary_model_variant: String,
    #[serde(default)]
    pub primary_model_version: String,
    pub first_ts: i64,
    pub last_ts: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RequestItem {
    pub conversation_id: String,
    pub session_title: String,
    pub project_name: String,
    pub account_email: String,
    pub step_index: i64,
    pub created_at: String,
    pub created_ts: i64,
    pub model: String,
    pub model_family: String,
    #[serde(default)]
    pub model_version: String,
    #[serde(default)]
    pub model_variant: String,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub context_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub input_cost_usd: f64,
    pub cache_read_cost_usd: f64,
    pub output_cost_usd: f64,
    pub estimated_cost_usd: f64,
    pub pricing_source: String,
    pub tool_count: u64,
    pub tools: Vec<String>,
    pub has_thinking: bool,
    pub status: String,
    pub error_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RequestsPage {
    pub total: u64,
    pub page: usize,
    pub page_size: usize,
    pub items: Vec<RequestItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionDetail {
    pub session: SessionRow,
    pub children: Vec<SessionRow>,
    pub requests: Vec<RequestItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolRow {
    pub tool_name: String,
    pub calls: u64,
    pub errors: u64,
    pub error_rate_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCallItem {
    pub conversation_id: String,
    pub step_index: i64,
    pub tool_idx: i64,
    pub created_ts: i64,
    pub tool_name: String,
    pub is_error: bool,
    pub args_preview: String,
    pub session_title: String,
    pub project_name: String,
    pub model: String,
    pub error_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaPoint {
    pub ts: i64,
    pub account_email: String,
    pub pool: String,
    pub remaining_fraction: f64,
    pub reset_time: String,
    pub reset_in_seconds: i64,
    pub model: String,
    pub plan_tier: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaPoolLatest {
    pub account_email: String,
    pub pool: String,
    pub remaining_fraction: f64,
    pub reset_time: String,
    pub reset_in_seconds: i64,
    pub updated_ts: i64,
    pub burn_rate_per_hour_pct: Option<f64>,
    pub eta_empty_hours: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaPoolCycleStats {
    pub account_email: String,
    pub pool: String,
    pub completed_cycles: u64,
    pub last_reset_ts: Option<i64>,
    pub last_wasted_pct: Option<f64>,
    pub avg_wasted_pct: Option<f64>,
    pub avg_utilization_pct: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaOverview {
    pub latest: Vec<QuotaPoolLatest>,
    pub history: Vec<QuotaPoint>,
    #[serde(default)]
    pub cycles: Vec<QuotaPoolCycleStats>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PricingModelEntry {
    pub model: String,
    pub model_family: String,
    pub requests: u64,
    pub total_tokens: u64,
    pub resolved_source: String,
    pub matched_key: String,
    pub is_custom: bool,
    pub price: Option<ModelPrice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PricingOverview {
    pub synced_at: String,
    pub sync_source_url: String,
    pub synced_model_count: usize,
    pub observed_models: Vec<PricingModelEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FilterOptions {
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub accounts: Vec<String>,
}

pub fn get_summary(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
) -> Result<SummaryStats> {
    let (where_sql, params) = build_where(filter);
    let sql = format!(
        "SELECT r.conversation_id, COALESCE(s.project_name, '(unassigned)'), r.model,
                r.input_tokens, r.cache_read_tokens, r.output_tokens, r.has_tokens,
                r.tool_count, r.status, r.error_text
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql}"
    );

    let mut stmt = conn.prepare(&sql)?;
    let mut total_requests = 0u64;
    let mut token_tracked = 0u64;
    let mut priced_requests = 0u64;
    let mut input_tokens = 0u64;
    let mut cache_read_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut input_cost = 0.0f64;
    let mut cache_cost = 0.0f64;
    let mut output_cost = 0.0f64;
    let mut error_requests = 0u64;
    let mut tool_calls_total = 0u64;
    let mut sessions_set: HashSet<String> = HashSet::new();
    let mut projects_set: HashSet<String> = HashSet::new();
    let mut models_set: HashSet<String> = HashSet::new();

    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?.max(0) as u64,
            row.get::<_, i64>(4)?.max(0) as u64,
            row.get::<_, i64>(5)?.max(0) as u64,
            row.get::<_, i64>(6)?,
            row.get::<_, i64>(7)?.max(0) as u64,
            row.get::<_, String>(8)?,
            row.get::<_, String>(9)?,
        ))
    })?;

    let mut price_cache: HashMap<String, Option<crate::pricing::ResolvedPrice>> = HashMap::new();
    for r in rows.flatten() {
        let (cid, proj, model, inp, cr, out, has_tok, tc, status, err) = r;
        total_requests += 1;
        sessions_set.insert(cid);
        projects_set.insert(proj);
        if !model.is_empty() {
            models_set.insert(model.clone());
        }
        if has_tok > 0 {
            token_tracked += 1;
        }
        input_tokens = input_tokens.saturating_add(inp);
        cache_read_tokens = cache_read_tokens.saturating_add(cr);
        output_tokens = output_tokens.saturating_add(out);
        tool_calls_total = tool_calls_total.saturating_add(tc);
        if status.eq_ignore_ascii_case("ERROR") || !err.is_empty() {
            error_requests += 1;
        }
        let resolved = price_cache
            .entry(model)
            .or_insert_with_key(|m| pricing.resolve(m));
        let est = PricingEngine::estimate_with_resolved(resolved.as_ref(), inp, cr, out);
        if est.priced && has_tok > 0 {
            priced_requests += 1;
            input_cost += est.input_cost;
            cache_cost += est.cache_read_cost;
            output_cost += est.output_cost;
        }
    }

    let total_tokens = input_tokens + cache_read_tokens + output_tokens;
    let cache_denom = input_tokens + cache_read_tokens;
    let cache_hit_rate_pct = if cache_denom > 0 {
        (cache_read_tokens as f64 / cache_denom as f64) * 100.0
    } else {
        0.0
    };
    let priced_coverage_pct = if token_tracked > 0 {
        (priced_requests as f64 / token_tracked as f64) * 100.0
    } else {
        0.0
    };

    let mut top_models = get_models(conn, filter, pricing)?;
    top_models.truncate(5);
    let mut top_projects = get_projects(conn, filter, pricing)?;
    top_projects.truncate(5);

    Ok(SummaryStats {
        total_requests,
        token_tracked_requests: token_tracked,
        priced_requests,
        priced_coverage_pct: round2(priced_coverage_pct),
        session_count: sessions_set.len() as u64,
        project_count: projects_set.len() as u64,
        model_count: models_set.len() as u64,
        input_tokens,
        cache_read_tokens,
        output_tokens,
        total_tokens,
        cache_hit_rate_pct: round2(cache_hit_rate_pct),
        estimated_cost_usd: round6(input_cost + cache_cost + output_cost),
        input_cost_usd: round6(input_cost),
        cache_read_cost_usd: round6(cache_cost),
        output_cost_usd: round6(output_cost),
        error_requests,
        tool_calls_total,
        top_models,
        top_projects,
    })
}

pub fn get_timeseries(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
    granularity: &str,
) -> Result<Vec<TimeSeriesPoint>> {
    let bucket_col = if granularity.eq_ignore_ascii_case("hour") {
        "r.hour_key"
    } else {
        "r.day_key"
    };
    let (where_sql, params) = build_where(filter);
    let sql = format!(
        "SELECT {bucket_col}, r.model, r.input_tokens, r.cache_read_tokens, r.output_tokens
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql} AND {bucket_col} != ''
         ORDER BY {bucket_col} ASC"
    );

    let mut stmt = conn.prepare(&sql)?;
    let mut map: BTreeMap<String, (u64, u64, u64, u64, f64)> = BTreeMap::new();

    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? as u64,
            row.get::<_, i64>(3)? as u64,
            row.get::<_, i64>(4)? as u64,
        ))
    })?;

    for r in rows.flatten() {
        let (bucket, model, inp, cr, out) = r;
        let est = pricing.estimate_request(&model, inp, cr, out);
        let entry = map.entry(bucket).or_insert((0, 0, 0, 0, 0.0));
        entry.0 += 1;
        entry.1 += inp;
        entry.2 += cr;
        entry.3 += out;
        if est.priced {
            entry.4 += est.total_cost;
        }
    }

    Ok(map
        .into_iter()
        .map(|(bucket, (reqs, inp, cr, out, cost))| {
            let denom = inp + cr;
            TimeSeriesPoint {
                bucket,
                requests: reqs,
                input_tokens: inp,
                cache_read_tokens: cr,
                output_tokens: out,
                total_tokens: inp + cr + out,
                estimated_cost_usd: round6(cost),
                cache_hit_rate_pct: if denom > 0 {
                    round2((cr as f64 / denom as f64) * 100.0)
                } else {
                    0.0
                },
            }
        })
        .collect())
}

pub fn get_models(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
) -> Result<Vec<ModelRow>> {
    let (where_sql, params) = build_where(filter);
    let sql = format!(
        "SELECT r.model, r.model_family, r.input_tokens, r.cache_read_tokens, r.output_tokens, r.status, r.error_text, r.model_variant, r.model_version
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql}"
    );
    let mut stmt = conn.prepare(&sql)?;
    struct ModelAcc {
        family: String,
        reqs: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
        errs: u64,
        variant_counts: HashMap<String, (u64, String)>,
    }
    let mut map: HashMap<String, ModelAcc> = HashMap::new();

    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? as u64,
            row.get::<_, i64>(3)? as u64,
            row.get::<_, i64>(4)? as u64,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, String>(8)?,
        ))
    })?;

    for r in rows.flatten() {
        let (raw_model, family, inp, cr, out, status, err, model_variant, model_version) = r;
        let display_model = if raw_model.is_empty() {
            "(unknown / legacy)".to_string()
        } else {
            raw_model.clone()
        };
        let est = pricing.estimate_request(&raw_model, inp, cr, out);
        let is_err = u64::from(status.eq_ignore_ascii_case("ERROR") || !err.is_empty());
        let entry = map.entry(display_model).or_insert_with(|| ModelAcc {
            family,
            reqs: 0,
            inp: 0,
            cr: 0,
            out: 0,
            cost: 0.0,
            errs: 0,
            variant_counts: HashMap::new(),
        });
        entry.reqs += 1;
        entry.inp += inp;
        entry.cr += cr;
        entry.out += out;
        if est.priced {
            entry.cost += est.total_cost;
        }
        entry.errs += is_err;
        if !model_variant.is_empty() {
            let vc = entry
                .variant_counts
                .entry(model_variant)
                .or_insert_with(|| (0, model_version.clone()));
            vc.0 += 1;
            if vc.1.is_empty() && !model_version.is_empty() {
                vc.1 = model_version;
            }
        }
    }

    let mut list: Vec<ModelRow> = map
        .into_iter()
        .map(|(model, acc)| {
            let resolved = pricing.resolve(&model);
            let denom = acc.inp + acc.cr;
            let mut variants: Vec<VariantBreakdown> = acc
                .variant_counts
                .into_iter()
                .map(|(variant, (count, mv))| VariantBreakdown {
                    variant,
                    model_version: mv,
                    requests: count,
                    share_pct: if acc.reqs > 0 {
                        round2((count as f64 / acc.reqs as f64) * 100.0)
                    } else {
                        0.0
                    },
                })
                .collect();
            variants.sort_by(|a, b| {
                b.requests
                    .cmp(&a.requests)
                    .then_with(|| a.variant.cmp(&b.variant))
            });
            ModelRow {
                model,
                model_family: acc.family,
                requests: acc.reqs,
                input_tokens: acc.inp,
                cache_read_tokens: acc.cr,
                output_tokens: acc.out,
                total_tokens: acc.inp + acc.cr + acc.out,
                cache_hit_rate_pct: if denom > 0 {
                    round2((acc.cr as f64 / denom as f64) * 100.0)
                } else {
                    0.0
                },
                estimated_cost_usd: round6(acc.cost),
                pricing_source: resolved
                    .as_ref()
                    .map(|r| r.source.clone())
                    .unwrap_or_else(|| "unpriced".to_string()),
                matched_price_key: resolved
                    .as_ref()
                    .map(|r| r.matched_key.clone())
                    .unwrap_or_default(),
                error_requests: acc.errs,
                variants,
            }
        })
        .collect();

    list.sort_by(|a, b| {
        b.estimated_cost_usd
            .partial_cmp(&a.estimated_cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| b.requests.cmp(&a.requests))
    });
    Ok(list)
}

pub fn get_projects(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
) -> Result<Vec<ProjectRow>> {
    let (where_sql, params) = build_where(filter);
    let sql = format!(
        "SELECT COALESCE(s.project_name, '(unassigned)'), COALESCE(s.workspace_path, ''),
                r.conversation_id, r.model, r.input_tokens, r.cache_read_tokens, r.output_tokens
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql}"
    );
    let mut stmt = conn.prepare(&sql)?;
    struct Acc {
        workspace_path: String,
        sessions: HashSet<String>,
        requests: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
    }
    let mut map: HashMap<String, Acc> = HashMap::new();

    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)? as u64,
            row.get::<_, i64>(5)? as u64,
            row.get::<_, i64>(6)? as u64,
        ))
    })?;

    for r in rows.flatten() {
        let (proj, ws, cid, model, inp, cr, out) = r;
        let est = pricing.estimate_request(&model, inp, cr, out);
        let acc = map.entry(proj).or_insert_with(|| Acc {
            workspace_path: ws.clone(),
            sessions: HashSet::new(),
            requests: 0,
            inp: 0,
            cr: 0,
            out: 0,
            cost: 0.0,
        });
        if acc.workspace_path.is_empty() && !ws.is_empty() {
            acc.workspace_path = ws;
        }
        acc.sessions.insert(cid);
        acc.requests += 1;
        acc.inp += inp;
        acc.cr += cr;
        acc.out += out;
        if est.priced {
            acc.cost += est.total_cost;
        }
    }

    let mut list: Vec<ProjectRow> = map
        .into_iter()
        .map(|(project_name, acc)| {
            let denom = acc.inp + acc.cr;
            ProjectRow {
                project_name,
                workspace_path: acc.workspace_path,
                sessions: acc.sessions.len() as u64,
                requests: acc.requests,
                input_tokens: acc.inp,
                cache_read_tokens: acc.cr,
                output_tokens: acc.out,
                total_tokens: acc.inp + acc.cr + acc.out,
                cache_hit_rate_pct: if denom > 0 {
                    round2((acc.cr as f64 / denom as f64) * 100.0)
                } else {
                    0.0
                },
                estimated_cost_usd: round6(acc.cost),
            }
        })
        .collect();

    list.sort_by(|a, b| {
        b.estimated_cost_usd
            .partial_cmp(&a.estimated_cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
    });
    Ok(list)
}

pub fn get_accounts(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
) -> Result<Vec<AccountRow>> {
    let mut tier_map: HashMap<String, String> = HashMap::new();
    {
        let mut tstmt = conn.prepare(
            "SELECT account_email, plan_tier FROM account_events WHERE plan_tier != '' ORDER BY ts DESC",
        )?;
        for item in tstmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .flatten()
        {
            tier_map.entry(item.0).or_insert(item.1);
        }
    }

    let (where_sql, params) = build_where(filter);
    let sql = format!(
        "SELECT COALESCE(NULLIF(r.account_email, ''), '(unknown)'),
                r.conversation_id, r.model, r.input_tokens, r.cache_read_tokens, r.output_tokens
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql}"
    );
    let mut stmt = conn.prepare(&sql)?;
    struct Acc {
        sessions: HashSet<String>,
        requests: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
    }
    let mut map: HashMap<String, Acc> = HashMap::new();

    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)? as u64,
            row.get::<_, i64>(4)? as u64,
            row.get::<_, i64>(5)? as u64,
        ))
    })?;

    for (email, cid, model, inp, cr, out) in rows.flatten() {
        let est = pricing.estimate_request(&model, inp, cr, out);
        let acc = map.entry(email).or_insert_with(|| Acc {
            sessions: HashSet::new(),
            requests: 0,
            inp: 0,
            cr: 0,
            out: 0,
            cost: 0.0,
        });
        acc.sessions.insert(cid);
        acc.requests += 1;
        acc.inp += inp;
        acc.cr += cr;
        acc.out += out;
        if est.priced {
            acc.cost += est.total_cost;
        }
    }

    let mut list: Vec<AccountRow> = map
        .into_iter()
        .map(|(email, acc)| {
            let denom = acc.inp + acc.cr;
            let plan_tier = tier_map.get(&email).cloned().unwrap_or_default();
            AccountRow {
                account_email: email,
                plan_tier,
                sessions: acc.sessions.len() as u64,
                requests: acc.requests,
                input_tokens: acc.inp,
                cache_read_tokens: acc.cr,
                output_tokens: acc.out,
                total_tokens: acc.inp + acc.cr + acc.out,
                cache_hit_rate_pct: if denom > 0 {
                    round2((acc.cr as f64 / denom as f64) * 100.0)
                } else {
                    0.0
                },
                estimated_cost_usd: round6(acc.cost),
            }
        })
        .collect();

    list.sort_by(|a, b| {
        b.estimated_cost_usd
            .partial_cmp(&a.estimated_cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
    });
    Ok(list)
}

pub fn get_sessions(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
    limit: usize,
    include_subagents_rollup: bool,
    sort_by: &str,
) -> Result<Vec<SessionRow>> {
    let (where_sql, params) = build_where(filter);
    let sql = format!(
        "SELECT r.conversation_id, COALESCE(s.title, ''), COALESCE(s.project_name, '(unassigned)'),
                COALESCE(s.workspace_path, ''), COALESCE(s.parent_conversation_id, ''),
                COALESCE(NULLIF(s.root_conversation_id, ''), r.conversation_id),
                COALESCE(s.nesting_depth, 0), COALESCE(s.agent_name, ''),
                r.model, r.input_tokens, r.cache_read_tokens, r.output_tokens, r.created_ts,
                r.model_variant, r.model_version
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql}"
    );
    let mut stmt = conn.prepare(&sql)?;

    struct Acc {
        title: String,
        project_name: String,
        workspace_path: String,
        parent_id: String,
        root_id: String,
        depth: i64,
        agent_name: String,
        subagents: HashSet<String>,
        requests: u64,
        inp: u64,
        cr: u64,
        out: u64,
        cost: f64,
        model_counts: HashMap<String, u64>,
        variant_counts: HashMap<String, (u64, String)>,
        first_ts: i64,
        last_ts: i64,
    }

    let mut map: HashMap<String, Acc> = HashMap::new();

    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, i64>(9)? as u64,
            row.get::<_, i64>(10)? as u64,
            row.get::<_, i64>(11)? as u64,
            row.get::<_, i64>(12)?,
            row.get::<_, String>(13)?,
            row.get::<_, String>(14)?,
        ))
    })?;

    for r in rows.flatten() {
        let (
            cid,
            title,
            proj,
            ws,
            parent,
            root,
            depth,
            agent,
            model,
            inp,
            cr,
            out,
            ts,
            variant,
            mv,
        ) = r;
        let group_key = if include_subagents_rollup {
            root.clone()
        } else {
            cid.clone()
        };
        let est = pricing.estimate_request(&model, inp, cr, out);
        let acc = map.entry(group_key.clone()).or_insert_with(|| Acc {
            title: title.clone(),
            project_name: proj.clone(),
            workspace_path: ws.clone(),
            parent_id: if include_subagents_rollup {
                String::new()
            } else {
                parent.clone()
            },
            root_id: root.clone(),
            depth: if include_subagents_rollup { 0 } else { depth },
            agent_name: agent.clone(),
            subagents: HashSet::new(),
            requests: 0,
            inp: 0,
            cr: 0,
            out: 0,
            cost: 0.0,
            model_counts: HashMap::new(),
            variant_counts: HashMap::new(),
            first_ts: ts,
            last_ts: ts,
        });

        if include_subagents_rollup && cid == group_key {
            if !title.is_empty() {
                acc.title = title;
            }
            if proj != "(unassigned)" {
                acc.project_name = proj;
                acc.workspace_path = ws;
            }
        } else if include_subagents_rollup && cid != group_key {
            acc.subagents.insert(cid);
        }

        acc.requests += 1;
        acc.inp += inp;
        acc.cr += cr;
        acc.out += out;
        if est.priced {
            acc.cost += est.total_cost;
        }
        if !model.is_empty() {
            *acc.model_counts.entry(model).or_insert(0) += 1;
        }
        if !variant.is_empty() {
            let vc = acc
                .variant_counts
                .entry(variant)
                .or_insert_with(|| (0, mv.clone()));
            vc.0 += 1;
            if vc.1.is_empty() && !mv.is_empty() {
                vc.1 = mv;
            }
        }
        if ts > 0 && (acc.first_ts == 0 || ts < acc.first_ts) {
            acc.first_ts = ts;
        }
        if ts > acc.last_ts {
            acc.last_ts = ts;
        }
    }

    let mut list: Vec<SessionRow> = map
        .into_iter()
        .map(|(cid, acc)| {
            let primary_model = acc
                .model_counts
                .into_iter()
                .max_by_key(|(_, c)| *c)
                .map(|(m, _)| m)
                .unwrap_or_else(|| "(unknown)".to_string());
            let (primary_model_variant, primary_model_version) = acc
                .variant_counts
                .into_iter()
                .max_by_key(|(_, (c, _))| *c)
                .map(|(v, (_, mv))| (v, mv))
                .unwrap_or_default();
            let denom = acc.inp + acc.cr;
            SessionRow {
                conversation_id: cid,
                title: if acc.title.is_empty() {
                    "(untitled session)".to_string()
                } else {
                    acc.title
                },
                project_name: acc.project_name,
                workspace_path: acc.workspace_path,
                parent_conversation_id: acc.parent_id,
                root_conversation_id: acc.root_id,
                nesting_depth: acc.depth,
                agent_name: acc.agent_name,
                subagent_count: acc.subagents.len() as u64,
                requests: acc.requests,
                input_tokens: acc.inp,
                cache_read_tokens: acc.cr,
                output_tokens: acc.out,
                total_tokens: acc.inp + acc.cr + acc.out,
                cache_hit_rate_pct: if denom > 0 {
                    round2((acc.cr as f64 / denom as f64) * 100.0)
                } else {
                    0.0
                },
                estimated_cost_usd: round6(acc.cost),
                primary_model,
                primary_model_variant,
                primary_model_version,
                first_ts: acc.first_ts,
                last_ts: acc.last_ts,
            }
        })
        .collect();

    match sort_by {
        "tokens" => list.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens)),
        "recent" => list.sort_by(|a, b| b.last_ts.cmp(&a.last_ts)),
        "requests" => list.sort_by(|a, b| b.requests.cmp(&a.requests)),
        _ => list.sort_by(|a, b| {
            b.estimated_cost_usd
                .partial_cmp(&a.estimated_cost_usd)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        }),
    }

    if limit > 0 {
        list.truncate(limit);
    }
    Ok(list)
}

pub fn get_session_detail(
    conn: &Connection,
    conversation_id: &str,
    pricing: &PricingEngine,
) -> Result<Option<SessionDetail>> {
    let filter = QueryFilter {
        conversation_id: Some(conversation_id.to_string()),
        ..QueryFilter::default()
    };
    let sessions = get_sessions(conn, &filter, pricing, 1, false, "recent")?;
    let Some(session) = sessions.into_iter().next() else {
        return Ok(None);
    };

    let mut child_ids = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT conversation_id FROM sessions WHERE parent_conversation_id = ?1 OR (root_conversation_id = ?1 AND conversation_id != ?1)",
        )?;
        let rows = stmt.query_map([conversation_id], |row| row.get::<_, String>(0))?;
        for id in rows.flatten() {
            child_ids.push(id);
        }
    }

    let mut children = Vec::new();
    for cid in child_ids {
        let cf = QueryFilter {
            conversation_id: Some(cid),
            ..QueryFilter::default()
        };
        if let Some(child_row) = get_sessions(conn, &cf, pricing, 1, false, "recent")?
            .into_iter()
            .next()
        {
            children.push(child_row);
        }
    }
    children.sort_by(|a, b| a.first_ts.cmp(&b.first_ts));

    let reqs_page = get_requests(conn, &filter, pricing, 1, 2000, None, None, "step_asc")?;
    Ok(Some(SessionDetail {
        session,
        children,
        requests: reqs_page.items,
    }))
}

pub fn get_requests(
    conn: &Connection,
    filter: &QueryFilter,
    pricing: &PricingEngine,
    page: usize,
    page_size: usize,
    search: Option<&str>,
    status_filter: Option<&str>,
    sort: &str,
) -> Result<RequestsPage> {
    let (mut where_sql, mut params) = build_where(filter);

    if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
        where_sql.push_str(
            " AND (r.conversation_id LIKE ? OR COALESCE(s.title, '') LIKE ? OR r.model LIKE ? OR r.tools_json LIKE ? OR COALESCE(s.project_name, '') LIKE ?)",
        );
        let pat = format!("%{q}%");
        for _ in 0..5 {
            params.push(SqlValue::Text(pat.clone()));
        }
    }
    if let Some(st) = status_filter.map(str::trim).filter(|s| !s.is_empty()) {
        if st.eq_ignore_ascii_case("error") {
            where_sql.push_str(" AND (r.status = 'ERROR' OR r.error_text != '')");
        } else {
            where_sql.push_str(" AND r.status = ?");
            params.push(SqlValue::Text(st.to_uppercase()));
        }
    }

    let count_sql = format!(
        "SELECT COUNT(*) FROM requests r LEFT JOIN sessions s ON s.conversation_id = r.conversation_id WHERE {where_sql}"
    );
    let total: u64 = conn.query_row(&count_sql, params_from_iter(params.iter()), |row| {
        Ok(row.get::<_, i64>(0)? as u64)
    })?;

    let order_sql = match sort {
        "tokens_desc" => "r.total_tokens DESC, r.created_ts DESC",
        "step_asc" => "r.step_index ASC",
        "oldest" => "r.created_ts ASC, r.step_index ASC",
        _ => "r.created_ts DESC, r.step_index DESC",
    };

    let safe_page = page.clamp(1, 100_000);
    let safe_size = page_size.clamp(1, 2000);
    let offset = safe_page.saturating_sub(1).saturating_mul(safe_size);

    let data_sql = format!(
        "SELECT r.conversation_id, COALESCE(s.title, ''), COALESCE(s.project_name, '(unassigned)'),
                COALESCE(NULLIF(r.account_email, ''), '(unknown)'),
                r.step_index, r.created_at, r.created_ts, r.model, r.model_family,
                r.input_tokens, r.cache_read_tokens, r.output_tokens, r.total_tokens,
                r.tool_count, r.tools_json, r.has_thinking, r.status, r.error_text,
                r.model_version, r.model_variant
         FROM requests r
         LEFT JOIN sessions s ON s.conversation_id = r.conversation_id
         WHERE {where_sql}
         ORDER BY {order_sql}
         LIMIT ? OFFSET ?"
    );

    let mut data_params = params;
    data_params.push(SqlValue::Integer(safe_size as i64));
    data_params.push(SqlValue::Integer(offset as i64));

    let mut stmt = conn.prepare(&data_sql)?;
    let rows = stmt.query_map(params_from_iter(data_params.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, i64>(9)?.max(0) as u64,
            row.get::<_, i64>(10)?.max(0) as u64,
            row.get::<_, i64>(11)?.max(0) as u64,
            row.get::<_, i64>(12)?.max(0) as u64,
            row.get::<_, i64>(13)?.max(0) as u64,
            row.get::<_, String>(14)?,
            row.get::<_, i64>(15)? != 0,
            row.get::<_, String>(16)?,
            row.get::<_, String>(17)?,
            row.get::<_, String>(18)?,
            row.get::<_, String>(19)?,
        ))
    })?;

    let mut items = Vec::new();
    for r in rows.flatten() {
        let (
            cid,
            title,
            proj,
            account_email,
            step_index,
            created_at,
            created_ts,
            model,
            model_family,
            inp,
            cr,
            out,
            total_tok,
            tool_count,
            tools_json,
            has_thinking,
            status,
            error_text,
            model_version,
            model_variant,
        ) = r;
        let est = pricing.estimate_request(&model, inp, cr, out);
        let context_tokens = inp + cr;
        let cache_hit = if context_tokens > 0 {
            round2((cr as f64 / context_tokens as f64) * 100.0)
        } else {
            0.0
        };
        let tools: Vec<String> = serde_json::from_str(&tools_json).unwrap_or_default();
        items.push(RequestItem {
            conversation_id: cid,
            session_title: if title.is_empty() {
                "(untitled)".to_string()
            } else {
                title
            },
            project_name: proj,
            account_email,
            step_index,
            created_at,
            created_ts,
            model: if model.is_empty() {
                "(unknown)".to_string()
            } else {
                model
            },
            model_family,
            model_version,
            model_variant,
            input_tokens: inp,
            cache_read_tokens: cr,
            output_tokens: out,
            total_tokens: total_tok,
            context_tokens,
            cache_hit_rate_pct: cache_hit,
            input_cost_usd: round6(est.input_cost),
            cache_read_cost_usd: round6(est.cache_read_cost),
            output_cost_usd: round6(est.output_cost),
            estimated_cost_usd: round6(est.total_cost),
            pricing_source: est.source,
            tool_count,
            tools,
            has_thinking,
            status,
            error_text,
        });
    }

    Ok(RequestsPage {
        total,
        page: safe_page,
        page_size: safe_size,
        items,
    })
}

const QUOTA_HISTORY_MAX_POINTS_PER_POOL: usize = 160;

pub fn get_tools(conn: &Connection, filter: &QueryFilter, limit: usize) -> Result<Vec<ToolRow>> {
    let has_project = filter
        .project
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_model = filter
        .model
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_account = filter
        .account
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_conv = filter
        .conversation_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());

    let (sql, mut p) = if !has_project && !has_model && !has_account && !has_conv {
        let (from_ts, to_ts) = filter.resolve_bounds();
        let mut clauses = vec!["1=1".to_string()];
        let mut vals: Vec<SqlValue> = Vec::new();
        if let Some(f) = from_ts {
            clauses.push("created_ts >= ?".to_string());
            vals.push(SqlValue::Integer(f));
        }
        if let Some(t) = to_ts {
            clauses.push("created_ts < ?".to_string());
            vals.push(SqlValue::Integer(t));
        }
        (
            format!(
                "SELECT tool_name, COUNT(*) AS calls, SUM(is_error) AS errs
                 FROM request_tools
                 WHERE {}
                 GROUP BY tool_name
                 ORDER BY calls DESC
                 LIMIT ?",
                clauses.join(" AND ")
            ),
            vals,
        )
    } else {
        let (where_sql, params) = build_where(filter);
        let session_join = if has_project {
            "LEFT JOIN sessions s ON s.conversation_id = r.conversation_id"
        } else {
            ""
        };
        (
            format!(
                "SELECT rt.tool_name, COUNT(*) AS calls, SUM(rt.is_error) AS errs
                 FROM request_tools rt
                 INNER JOIN requests r ON r.conversation_id = rt.conversation_id AND r.step_index = rt.step_index
                 {session_join}
                 WHERE {where_sql}
                 GROUP BY rt.tool_name
                 ORDER BY calls DESC
                 LIMIT ?"
            ),
            params,
        )
    };
    p.push(SqlValue::Integer(limit.clamp(1, 1000) as i64));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(p.iter()), |row| {
        let calls = row.get::<_, i64>(1)? as u64;
        let errs = row.get::<_, i64>(2).unwrap_or(0) as u64;
        Ok(ToolRow {
            tool_name: row.get(0)?,
            calls,
            errors: errs,
            error_rate_pct: if calls > 0 {
                round2((errs as f64 / calls as f64) * 100.0)
            } else {
                0.0
            },
        })
    })?;
    Ok(rows.flatten().collect())
}

const MAX_TOOL_CALLS_LIMIT: usize = 200;

pub fn get_tool_calls(
    conn: &Connection,
    filter: &QueryFilter,
    tool_name: &str,
    only_errors: bool,
    limit: usize,
) -> Result<Vec<ToolCallItem>> {
    let trimmed = tool_name.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let safe_limit = limit.clamp(1, MAX_TOOL_CALLS_LIMIT);
    let mut clauses = vec!["rt.tool_name = ?".to_string()];
    let mut params: Vec<SqlValue> = vec![SqlValue::Text(trimmed.to_string())];

    if only_errors {
        clauses.push("rt.is_error = 1".to_string());
    }

    let (from_ts, to_ts) = filter.resolve_bounds();
    if let Some(f) = from_ts {
        clauses.push("rt.created_ts >= ?".to_string());
        params.push(SqlValue::Integer(f));
    }
    if let Some(t) = to_ts {
        clauses.push("rt.created_ts < ?".to_string());
        params.push(SqlValue::Integer(t));
    }

    if let Some(proj) = filter
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("COALESCE(s.project_name, '(unassigned)') = ?".to_string());
        params.push(SqlValue::Text(proj.to_string()));
    }
    if let Some(model) = filter
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("(r.model = ? OR r.model_family = ?)".to_string());
        params.push(SqlValue::Text(model.to_string()));
        params.push(SqlValue::Text(model.to_string()));
    }
    if let Some(acc) = filter
        .account
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("COALESCE(NULLIF(r.account_email, ''), '(unknown)') = ?".to_string());
        params.push(SqlValue::Text(acc.to_string()));
    }
    if let Some(cid) = filter
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push("rt.conversation_id = ?".to_string());
        params.push(SqlValue::Text(cid.to_string()));
    }

    let sql = format!(
        "SELECT rt.conversation_id, rt.step_index, rt.tool_idx, rt.created_ts, rt.tool_name,
                rt.is_error, rt.args_preview,
                COALESCE(NULLIF(s.title, ''), rt.conversation_id),
                COALESCE(NULLIF(s.project_name, ''), '(unassigned)'),
                COALESCE(r.model, ''),
                COALESCE(r.error_text, '')
         FROM request_tools rt
         INNER JOIN requests r ON r.conversation_id = rt.conversation_id AND r.step_index = rt.step_index
         LEFT JOIN sessions s ON s.conversation_id = rt.conversation_id
         WHERE {}
         ORDER BY rt.created_ts DESC, rt.step_index DESC, rt.tool_idx DESC
         LIMIT ?",
        clauses.join(" AND ")
    );
    params.push(SqlValue::Integer(safe_limit as i64));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        Ok(ToolCallItem {
            conversation_id: row.get(0)?,
            step_index: row.get(1)?,
            tool_idx: row.get(2)?,
            created_ts: row.get(3)?,
            tool_name: row.get(4)?,
            is_error: row.get::<_, i64>(5).unwrap_or(0) != 0,
            args_preview: row.get::<_, String>(6).unwrap_or_default(),
            session_title: row.get::<_, String>(7).unwrap_or_default(),
            project_name: row.get::<_, String>(8).unwrap_or_default(),
            model: row.get::<_, String>(9).unwrap_or_default(),
            error_text: row.get::<_, String>(10).unwrap_or_default(),
        })
    })?;

    Ok(rows.flatten().collect())
}

fn downsample_quota_points(points: Vec<QuotaPoint>, max_points: usize) -> Vec<QuotaPoint> {
    if max_points == 0 || points.len() <= max_points {
        return points;
    }
    if max_points == 1 {
        return vec![points.into_iter().last().unwrap()];
    }
    let last_idx = points.len() - 1;
    let mut selected = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let idx = (i * last_idx + (max_points - 1) / 2) / (max_points - 1);
        selected.push(points[idx].clone());
    }
    selected
}

const QUOTA_CYCLE_LOOKBACK_HOURS: i64 = 24 * 30;
const QUOTA_ACTIVE_THRESHOLD: f64 = 0.995;
const WEEKLY_RESET_MIN_GAP_SECS: i64 = 86_400;
const SHORT_RESET_MIN_GAP_SECS: i64 = 7_200;

fn is_weekly_quota_pool(pool: &str) -> bool {
    let lower = pool.to_lowercase();
    lower.contains("week") || lower.ends_with("-7d")
}

fn parse_rfc3339_ts(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|dt| dt.timestamp())
}

fn compute_quota_cycles(
    conn: &Connection,
    now_ts: i64,
    lookback_hours: i64,
    account: Option<&str>,
) -> Result<Vec<QuotaPoolCycleStats>> {
    let since_ts = if lookback_hours > 0 {
        now_ts.saturating_sub(lookback_hours.saturating_mul(3600))
    } else {
        0
    };

    let mut where_clause = String::from(
        "WHERE ts >= ? AND account_email != '' AND reset_time != '' AND remaining_fraction < ?",
    );
    let mut vals: Vec<SqlValue> = vec![
        SqlValue::Integer(since_ts),
        SqlValue::Real(QUOTA_ACTIVE_THRESHOLD),
    ];
    if let Some(acc) = account.map(str::trim).filter(|s| !s.is_empty() && *s != "(unknown)") {
        where_clause.push_str(" AND account_email = ?");
        vals.push(SqlValue::Text(acc.to_string()));
    }

    let sql = format!(
        "SELECT account_email, pool, remaining_fraction, reset_time
         FROM quota_snapshots
         {where_clause}
         ORDER BY account_email ASC, pool ASC, ts ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(vals.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, f64>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;

    let mut grouped: BTreeMap<(String, String), Vec<(i64, f64)>> = BTreeMap::new();
    for row in rows.flatten() {
        let (account_email, pool, rem, reset_time) = row;
        let Some(reset_ts) = parse_rfc3339_ts(&reset_time) else {
            continue;
        };
        let min_gap = if is_weekly_quota_pool(&pool) {
            WEEKLY_RESET_MIN_GAP_SECS
        } else {
            SHORT_RESET_MIN_GAP_SECS
        };
        let cycles = grouped.entry((account_email, pool)).or_default();
        match cycles.last_mut() {
            Some(last) if reset_ts.saturating_sub(last.0) <= min_gap => {
                if rem < last.1 {
                    last.1 = rem;
                }
            }
            _ => cycles.push((reset_ts, rem)),
        }
    }

    let mut out = Vec::with_capacity(grouped.len());
    for ((account_email, pool), cycles) in grouped {
        let completed: Vec<(i64, f64)> = cycles
            .into_iter()
            .filter(|(reset_ts, _)| *reset_ts <= now_ts)
            .collect();
        if completed.is_empty() {
            continue;
        }
        let completed_cycles = completed.len() as u64;
        let last = completed.last().copied();
        let last_reset_ts = last.map(|(ts, _)| ts);
        let last_wasted_pct = last.map(|(_, rem)| round2((rem * 100.0).clamp(0.0, 100.0)));
        let sum_wasted: f64 = completed
            .iter()
            .map(|(_, rem)| (rem * 100.0).clamp(0.0, 100.0))
            .sum();
        let avg_wasted = round2(sum_wasted / completed_cycles as f64);
        let avg_util = round2((100.0 - avg_wasted).clamp(0.0, 100.0));
        out.push(QuotaPoolCycleStats {
            account_email,
            pool,
            completed_cycles,
            last_reset_ts,
            last_wasted_pct,
            avg_wasted_pct: Some(avg_wasted),
            avg_utilization_pct: Some(avg_util),
        });
    }

    Ok(out)
}

pub fn get_quota_overview(
    conn: &Connection,
    range_hours: i64,
    account: Option<&str>,
) -> Result<QuotaOverview> {
    let clamped_hours = range_hours.clamp(0, 24 * 365);
    let since_ts = if clamped_hours > 0 {
        Local::now()
            .timestamp()
            .saturating_sub(clamped_hours.saturating_mul(3600))
    } else {
        0
    };

    let mut where_clause = String::from("WHERE ts >= ?");
    let mut vals: Vec<SqlValue> = vec![SqlValue::Integer(since_ts)];
    if let Some(acc) = account.map(str::trim).filter(|s| !s.is_empty()) {
        if acc == "(unknown)" {
            where_clause.push_str(" AND account_email = ''");
        } else {
            where_clause.push_str(" AND account_email = ?");
            vals.push(SqlValue::Text(acc.to_string()));
        }
    }

    let sql = format!(
        "WITH filtered AS (
            SELECT ts, COALESCE(NULLIF(account_email, ''), '(unknown)') AS acc,
                   pool, remaining_fraction, reset_time, reset_in_seconds, model, plan_tier,
                   ROW_NUMBER() OVER (PARTITION BY COALESCE(NULLIF(account_email, ''), '(unknown)'), pool ORDER BY ts ASC) AS rn,
                   COUNT(*) OVER (PARTITION BY COALESCE(NULLIF(account_email, ''), '(unknown)'), pool) AS cnt
            FROM quota_snapshots
            {where_clause}
         )
         SELECT ts, acc, pool, remaining_fraction, reset_time, reset_in_seconds, model, plan_tier
         FROM filtered
         WHERE cnt <= {max_pts}
            OR rn = 1
            OR rn = cnt
            OR ((rn - 1) * {max_pts_minus_1}) / (cnt - 1) > ((rn - 2) * {max_pts_minus_1}) / (cnt - 1)
         ORDER BY ts ASC",
        max_pts = QUOTA_HISTORY_MAX_POINTS_PER_POOL,
        max_pts_minus_1 = QUOTA_HISTORY_MAX_POINTS_PER_POOL - 1,
    );

    let mut stmt = conn.prepare(&sql)?;
    let mut by_pool: BTreeMap<(String, String), Vec<QuotaPoint>> = BTreeMap::new();
    let rows = stmt.query_map(params_from_iter(vals.iter()), |row| {
        Ok(QuotaPoint {
            ts: row.get(0)?,
            account_email: row.get(1)?,
            pool: row.get(2)?,
            remaining_fraction: row.get(3)?,
            reset_time: row.get(4)?,
            reset_in_seconds: row.get(5)?,
            model: row.get(6)?,
            plan_tier: row.get(7)?,
        })
    })?;
    for pt in rows.flatten() {
        by_pool
            .entry((pt.account_email.clone(), pt.pool.clone()))
            .or_default()
            .push(pt);
    }

    let mut latest = Vec::with_capacity(by_pool.len());
    let mut history = Vec::new();
    for ((account_email, pool), pts) in by_pool {
        let Some(last) = pts.last() else {
            continue;
        };
        let mut cycle_start = pts.len().saturating_sub(1);
        while cycle_start > 0 {
            let prev = &pts[cycle_start - 1];
            let curr = &pts[cycle_start];
            let reset_jumped = (curr.remaining_fraction - prev.remaining_fraction) > 0.05
                || (!curr.reset_time.is_empty()
                    && !prev.reset_time.is_empty()
                    && curr.reset_time != prev.reset_time);
            if reset_jumped {
                break;
            }
            cycle_start -= 1;
        }
        let mut burn_rate = None;
        let mut eta = None;
        if pts.len().saturating_sub(cycle_start) >= 2 {
            let first = &pts[cycle_start];
            let dt_hours = (last.ts - first.ts) as f64 / 3600.0;
            let drop = (first.remaining_fraction - last.remaining_fraction) * 100.0;
            if dt_hours > 0.05 && drop > 0.0 {
                let rate = drop / dt_hours;
                burn_rate = Some(round2(rate));
                if rate > 0.01 {
                    eta = Some(round2((last.remaining_fraction * 100.0) / rate));
                }
            }
        }
        latest.push(QuotaPoolLatest {
            account_email,
            pool,
            remaining_fraction: last.remaining_fraction,
            reset_time: last.reset_time.clone(),
            reset_in_seconds: last.reset_in_seconds,
            updated_ts: last.ts,
            burn_rate_per_hour_pct: burn_rate,
            eta_empty_hours: eta,
        });
        history.extend(downsample_quota_points(
            pts,
            QUOTA_HISTORY_MAX_POINTS_PER_POOL,
        ));
    }
    history.sort_by_key(|p| p.ts);

    let now_ts = Local::now().timestamp();
    let cycle_lookback = clamped_hours.max(QUOTA_CYCLE_LOOKBACK_HOURS);
    let cycles = compute_quota_cycles(conn, now_ts, cycle_lookback, account)?;

    Ok(QuotaOverview {
        latest,
        history,
        cycles,
    })
}

pub fn get_pricing_overview(conn: &Connection, pricing: &PricingEngine) -> Result<PricingOverview> {
    let mut stmt = conn.prepare(
        "SELECT model, model_family, COUNT(*), SUM(total_tokens)
         FROM requests
         WHERE model != ''
         GROUP BY model
         ORDER BY SUM(total_tokens) DESC",
    )?;
    let mut observed = Vec::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? as u64,
            row.get::<_, i64>(3).unwrap_or(0) as u64,
        ))
    })?;

    for (model, family, reqs, toks) in rows.flatten() {
        let resolved = pricing.resolve(&model);
        let lower = model.to_lowercase();
        let is_custom = pricing.custom.models.contains_key(&lower)
            || pricing.custom.models.contains_key(&family);
        observed.push(PricingModelEntry {
            model,
            model_family: family,
            requests: reqs,
            total_tokens: toks,
            resolved_source: resolved
                .as_ref()
                .map(|r| r.source.clone())
                .unwrap_or_else(|| "unpriced".to_string()),
            matched_key: resolved
                .as_ref()
                .map(|r| r.matched_key.clone())
                .unwrap_or_default(),
            is_custom,
            price: resolved.map(|r| r.price),
        });
    }

    Ok(PricingOverview {
        synced_at: pricing.cached.synced_at.clone(),
        sync_source_url: pricing.cached.source_url.clone(),
        synced_model_count: pricing.cached.models.len(),
        observed_models: observed,
    })
}

pub fn get_filter_options(conn: &Connection) -> Result<FilterOptions> {
    let mut projects = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT COALESCE(project_name, '(unassigned)') FROM sessions ORDER BY 1 ASC",
        )?;
        for p in stmt.query_map([], |r| r.get::<_, String>(0))?.flatten() {
            if !p.is_empty() {
                projects.push(p);
            }
        }
    }

    let mut models = Vec::new();
    {
        let mut stmt =
            conn.prepare("SELECT DISTINCT model FROM requests WHERE model != '' ORDER BY 1 ASC")?;
        for m in stmt.query_map([], |r| r.get::<_, String>(0))?.flatten() {
            models.push(m);
        }
    }

    let mut accounts = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT account_email FROM (
                SELECT account_email FROM account_events WHERE account_email != ''
                UNION
                SELECT account_email FROM requests WHERE account_email != ''
            ) ORDER BY 1 ASC",
        )?;
        for a in stmt.query_map([], |r| r.get::<_, String>(0))?.flatten() {
            accounts.push(a);
        }
    }

    Ok(FilterOptions {
        projects,
        models,
        accounts,
    })
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_stats_db;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_db_path(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("agy-tools-query-{label}-{nanos}.db"))
    }

    #[test]
    fn get_quota_overview_downsamples_per_pool_and_preserves_endpoints() {
        let path = temp_db_path("quota");
        let conn = open_stats_db(&path).unwrap();
        let now = Local::now().timestamp();
        let total_pts = 500i64;
        for i in 0..total_pts {
            let ts = now - (total_pts - i) * 60;
            let frac = 1.0 - (i as f64) / (total_pts as f64 * 2.0);
            conn.execute(
                "INSERT INTO quota_snapshots (ts, account_email, pool, remaining_fraction)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![ts, "alice@example.com", "gemini-5h", frac],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO quota_snapshots (ts, account_email, pool, remaining_fraction)
             VALUES (?1, '', 'gemini-5h', 0.9)",
            rusqlite::params![now - 120],
        )
        .unwrap();

        let all = get_quota_overview(&conn, 24, None).unwrap();
        let alice_pts: Vec<_> = all
            .history
            .iter()
            .filter(|p| p.account_email == "alice@example.com")
            .collect();
        assert_eq!(alice_pts.len(), QUOTA_HISTORY_MAX_POINTS_PER_POOL);
        assert_eq!(alice_pts.first().unwrap().ts, now - total_pts * 60);
        assert_eq!(alice_pts.last().unwrap().ts, now - 60);

        let alice_latest = all
            .latest
            .iter()
            .find(|p| p.account_email == "alice@example.com")
            .unwrap();
        assert!(alice_latest.burn_rate_per_hour_pct.unwrap() > 0.0);

        let unknown_only = get_quota_overview(&conn, 24, Some("(unknown)")).unwrap();
        assert_eq!(unknown_only.latest.len(), 1);
        assert_eq!(unknown_only.latest[0].account_email, "(unknown)");
        assert_eq!(unknown_only.history.len(), 1);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn get_tools_fast_path_matches_filtered_join_path() {
        let path = temp_db_path("tools");
        let conn = open_stats_db(&path).unwrap();
        let now = Local::now().timestamp();

        conn.execute(
            "INSERT INTO sessions (conversation_id, project_name) VALUES ('c1', 'proj-a')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, account_email)
             VALUES ('c1', 1, ?1, 'gemini-pro', 'alice@example.com')",
            rusqlite::params![now - 60],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO request_tools (conversation_id, step_index, tool_idx, created_ts, tool_name, is_error)
             VALUES ('c1', 1, 0, ?1, 'read_file', 0), ('c1', 1, 1, ?1, 'read_file', 1), ('c1', 1, 2, ?1, 'run_command', 0)",
            rusqlite::params![now - 60],
        )
        .unwrap();

        let fast = get_tools(
            &conn,
            &QueryFilter {
                range: Some("24h".to_string()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
        let by_account = get_tools(
            &conn,
            &QueryFilter {
                range: Some("24h".to_string()),
                account: Some("alice@example.com".to_string()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
        let by_project = get_tools(
            &conn,
            &QueryFilter {
                range: Some("24h".to_string()),
                project: Some("proj-a".to_string()),
                ..Default::default()
            },
            10,
        )
        .unwrap();

        assert_eq!(fast.len(), 2);
        assert_eq!(fast[0].tool_name, "read_file");
        assert_eq!(fast[0].calls, 2);
        assert_eq!(fast[0].errors, 1);
        assert_eq!(by_account.len(), 2);
        assert_eq!(by_account[0].calls, fast[0].calls);
        assert_eq!(by_project.len(), 2);
        assert_eq!(by_project[0].calls, fast[0].calls);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn get_tool_calls_filters_clamps_limits_and_uses_index() {
        let path = temp_db_path("tool_calls");
        let mut conn = open_stats_db(&path).unwrap();
        let now = Local::now().timestamp();

        let total_rows = MAX_TOOL_CALLS_LIMIT + 5;
        {
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT INTO sessions (conversation_id, title, project_name)
                 VALUES ('c1', 'Main session', 'proj-a'), ('c2', 'Other session', 'proj-b')",
                [],
            )
            .unwrap();
            for i in 0..total_rows {
                let ts = now - (total_rows - i) as i64;
                let step = (i + 1) as i64;
                let is_err = if i % 50 == 0 { 1 } else { 0 };
                let err_txt = if is_err == 1 { "permission denied" } else { "" };
                tx.execute(
                    "INSERT INTO requests (conversation_id, step_index, created_ts, model, account_email, error_text)
                     VALUES ('c1', ?1, ?2, 'gemini-pro', 'alice@example.com', ?3)",
                    rusqlite::params![step, ts, err_txt],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO request_tools (conversation_id, step_index, tool_idx, created_ts, tool_name, args_preview, is_error)
                     VALUES ('c1', ?1, 0, ?2, 'read_file', ?3, ?4)",
                    rusqlite::params![step, ts, format!("{{\"Path\":\"/tmp/f{i}.rs\"}}"), is_err],
                )
                .unwrap();
            }
            tx.execute(
                "INSERT INTO requests (conversation_id, step_index, created_ts, model, account_email)
                 VALUES ('c2', 1, ?1, 'claude-sonnet', 'bob@example.com')",
                rusqlite::params![now],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO request_tools (conversation_id, step_index, tool_idx, created_ts, tool_name, args_preview, is_error)
                 VALUES ('c2', 1, 0, ?1, 'read_file', '{\"Path\":\"/tmp/other.rs\"}', 1)",
                rusqlite::params![now],
            )
            .unwrap();
            tx.commit().unwrap();
        }

        let empty = get_tool_calls(&conn, &QueryFilter::default(), "   ", false, 10).unwrap();
        assert!(empty.is_empty());

        let zero_limit =
            get_tool_calls(&conn, &QueryFilter::default(), "read_file", false, 0).unwrap();
        assert_eq!(zero_limit.len(), 1);
        assert_eq!(zero_limit[0].conversation_id, "c2");

        let one_limit =
            get_tool_calls(&conn, &QueryFilter::default(), "read_file", false, 1).unwrap();
        assert_eq!(one_limit.len(), 1);

        let n_minus_1 = get_tool_calls(
            &conn,
            &QueryFilter::default(),
            "read_file",
            false,
            MAX_TOOL_CALLS_LIMIT - 1,
        )
        .unwrap();
        assert_eq!(n_minus_1.len(), MAX_TOOL_CALLS_LIMIT - 1);

        let n_exact = get_tool_calls(
            &conn,
            &QueryFilter::default(),
            "read_file",
            false,
            MAX_TOOL_CALLS_LIMIT,
        )
        .unwrap();
        assert_eq!(n_exact.len(), MAX_TOOL_CALLS_LIMIT);

        let n_plus_1 = get_tool_calls(
            &conn,
            &QueryFilter::default(),
            "read_file",
            false,
            MAX_TOOL_CALLS_LIMIT + 1,
        )
        .unwrap();
        assert_eq!(n_plus_1.len(), MAX_TOOL_CALLS_LIMIT);
        assert!(n_plus_1[0].created_ts >= n_plus_1[1].created_ts);

        let proj_a_errors = get_tool_calls(
            &conn,
            &QueryFilter {
                project: Some("proj-a".to_string()),
                ..Default::default()
            },
            "read_file",
            true,
            50,
        )
        .unwrap();
        assert_eq!(proj_a_errors.len(), 5);
        assert!(proj_a_errors
            .iter()
            .all(|c| c.is_error && c.project_name == "proj-a"));
        assert_eq!(proj_a_errors[0].error_text, "permission denied");

        let plan: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT rt.conversation_id FROM request_tools rt
                 WHERE rt.tool_name = 'read_file' AND rt.is_error = 1
                 ORDER BY rt.created_ts DESC LIMIT 20",
                [],
                |row| row.get::<_, String>(3),
            )
            .unwrap();
        assert!(
            plan.contains("idx_request_tools_name_err_ts"),
            "unexpected query plan: {plan}"
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn model_variants_do_not_alter_billing_and_group_under_original_model() {
        let now = Local::now().timestamp();
        let path =
            std::env::temp_dir().join(format!("agy_variant_billing_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let conn = crate::db::open_stats_db(&path).unwrap();

        conn.execute(
            "INSERT INTO requests (
                conversation_id, step_index, created_at, created_ts, day_key, hour_key,
                model, model_family, model_version, model_variant,
                input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens
             ) VALUES
             ('c1', 1, '', ?1, '2026-12-28', '2026-12-28 11:00', 'gemini-4-neon-medium', 'gemini-4-neon', 'gemini-4-neon', '', 100000, 50000, 10000, 160000, 1),
             ('c1', 2, '', ?1, '2026-12-28', '2026-12-28 11:00', 'gemini-4-neon-medium', 'gemini-4-neon', 'gemini-4-neon-control', 'control', 100000, 50000, 10000, 160000, 1),
             ('c1', 3, '', ?1, '2026-12-28', '2026-12-28 11:00', 'gemini-4-neon-medium', 'gemini-4-neon', 'gemini-4-neon-t1', 't1', 100000, 50000, 10000, 160000, 1)",
            rusqlite::params![now - 10],
        )
        .unwrap();

        let pricing = PricingEngine::load(&crate::paths::AppPaths::resolve());
        let single = pricing.estimate_request("gemini-4-neon-medium", 100_000, 50_000, 10_000);
        let models = get_models(&conn, &QueryFilter::default(), &pricing).unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "gemini-4-neon-medium");
        assert_eq!(models[0].requests, 3);
        assert!((models[0].estimated_cost_usd - round6(single.total_cost * 3.0)).abs() < 1e-6);
        assert_eq!(models[0].variants.len(), 2);
        assert!(models[0]
            .variants
            .iter()
            .any(|v| v.variant == "control" && v.requests == 1));
        assert!(models[0]
            .variants
            .iter()
            .any(|v| v.variant == "t1" && v.requests == 1));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn quota_cycles_track_last_reset_and_waste_without_idle_drift() {
        let now = Local::now().timestamp();
        let path =
            std::env::temp_dir().join(format!("agy_quota_cycles_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let conn = crate::db::open_stats_db(&path).unwrap();

        let past_reset_1 = chrono::DateTime::from_timestamp(now - 10 * 86_400, 0)
            .unwrap()
            .to_rfc3339();
        let past_reset_2 = chrono::DateTime::from_timestamp(now - 3 * 86_400, 0)
            .unwrap()
            .to_rfc3339();
        let idle_drift_reset = chrono::DateTime::from_timestamp(now - 2 * 86_400, 0)
            .unwrap()
            .to_rfc3339();
        let future_reset = chrono::DateTime::from_timestamp(now + 4 * 86_400, 0)
            .unwrap()
            .to_rfc3339();

        let rows = [
            (now - 11 * 86_400, "a@example.com", "gemini-weekly", 0.40, past_reset_1.as_str()),
            (now - 11 * 86_400 + 60, "a@example.com", "gemini-weekly", 0.85, past_reset_1.as_str()),
            (now - 10 * 86_400 - 60, "a@example.com", "gemini-weekly", 0.10, past_reset_1.as_str()),
            (now - 4 * 86_400, "a@example.com", "gemini-weekly", 0.30, past_reset_2.as_str()),
            (now - 2 * 86_400 - 300, "a@example.com", "gemini-weekly", 1.00, idle_drift_reset.as_str()),
            (now - 600, "a@example.com", "gemini-weekly", 0.65, future_reset.as_str()),
        ];
        for (ts, email, pool, rem, rt) in rows {
            conn.execute(
                "INSERT INTO quota_snapshots (ts, account_email, pool, remaining_fraction, reset_time, reset_in_seconds)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                rusqlite::params![ts, email, pool, rem, rt],
            )
            .unwrap();
        }

        let overview = get_quota_overview(&conn, 24, None).unwrap();
        assert_eq!(overview.cycles.len(), 1);
        let cycle = &overview.cycles[0];
        assert_eq!(cycle.account_email, "a@example.com");
        assert_eq!(cycle.pool, "gemini-weekly");
        assert_eq!(cycle.completed_cycles, 2);
        assert_eq!(cycle.last_reset_ts, Some(now - 3 * 86_400));
        assert_eq!(cycle.last_wasted_pct, Some(30.0));
        assert_eq!(cycle.avg_wasted_pct, Some(20.0));
        assert_eq!(cycle.avg_utilization_pct, Some(80.0));

        let _ = std::fs::remove_file(&path);
    }
}
