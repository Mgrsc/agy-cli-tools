use crate::advisor::{
    enforce_digest_budget, redact_text, truncate_chars, AdvisorDigest, AdvisorDigestRequest,
    AdvisorScope, AdvisorScopeKind, CacheMissSample, CacheWasteSummary, CompactDigestSummary,
    CompactStrategyDigest, ConfigFootprint, DeterministicFinding, McpUtilizationRow, OverviewMetrics,
    RepeatedReadHotspot,
    RulesFootprint, RulesOutlineSection, SessionPhaseBlock, SessionTreeHotspot, SkillFootprintRow,
    SubagentHotspot, ToolErrorHotspot, VariantEfficiencyRow, DEFAULT_GLOBAL_DAYS,
    GLOBAL_DIGEST_MAX_BYTES, MAX_GLOBAL_DAYS, MIN_GLOBAL_DAYS, SESSION_DIGEST_MAX_BYTES,
};
use crate::agyconfig::{
    est_tokens, list_mcp, list_plugins, list_skills, read_rules, ConfigPaths,
};
use crate::compact_tune::{analyze_compact, parse_absolute_compact_tokens};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

const SECONDS_PER_DAY: i64 = 86_400;
const RECENT_TREND_DAYS: i64 = 7;
const RECENT_CONFIG_CHANGE_SECS: i64 = 24 * 3_600;
const HIGH_WATER_CONTEXT_TOKENS: u64 = 150_000;
const IDLE_GAP_SECS: i64 = 300;
const OVERNIGHT_GAP_SECS: i64 = 14_400;
const COLD_MISS_MIN_INPUT_TOKENS: u64 = 15_000;
const COLD_MISS_MIN_PREV_CONTEXT: u64 = 30_000;
const MIN_SESSION_TREE_TOKENS: u64 = 50_000;

const TOP_VARIANTS: usize = 8;
const TOP_SESSION_TREES: usize = 5;
const TOP_PHASE_BLOCKS: usize = 12;
const TOP_SUBAGENTS: usize = 5;
const TOP_CACHE_SAMPLES: usize = 3;
const TOP_REPEATED_READS: usize = 8;
const TOP_TOOL_ERRORS: usize = 5;
const TOP_RULES_SECTIONS: usize = 12;
const TOP_SKILLS: usize = 6;
const MAX_TITLE_CHARS: usize = 72;
const MAX_PATH_CHARS: usize = 88;
const MAX_HEADING_CHARS: usize = 64;

const IDLE_HEAVY_MCP_TOOL_THRESHOLD: usize = 5;
const CACHE_WASTE_WARN_PCT: f64 = 15.0;
const HIGH_WATER_WARN_PCT: f64 = 25.0;
const REPEATED_READ_MIN_COUNT: u64 = 3;
const REPEATED_READ_WARN_COUNT: u64 = 8;
const SMALL_SLICE_LINE_THRESHOLD: u64 = 160;
const SMALL_CONTEXT_MODE_BYTES: u64 = 16_384;
const SERIAL_SUBAGENT_MIN_REQUESTS: u64 = 12;
const SERIAL_SUBAGENT_MAX_AVG_TOOLS: f64 = 2.2;
const RULES_LARGE_TOKEN_THRESHOLD: usize = 2_500;
const COMPACT_DRIFT_TOKENS: u64 = 25_000;

#[derive(Clone)]
struct SessionMeta {
    conversation_id: String,
    title: String,
    project_name: String,
    agent_name: String,
    parent_conversation_id: String,
    root_conversation_id: String,
    nesting_depth: i64,
}

#[derive(Clone)]
struct RawRequest {
    conversation_id: String,
    step_index: i64,
    created_ts: i64,
    model_family: String,
    model_variant: String,
    input_tokens: u64,
    cache_read_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
}

#[derive(Clone)]
struct RawToolCall {
    conversation_id: String,
    step_index: i64,
    tool_name: String,
    args_preview: String,
    is_error: bool,
}

pub fn build_advisor_digest(
    conn: &Connection,
    cfg: &ConfigPaths,
    req: &AdvisorDigestRequest,
) -> Result<AdvisorDigest> {
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = req
        .days
        .unwrap_or(DEFAULT_GLOBAL_DAYS)
        .clamp(MIN_GLOBAL_DAYS, MAX_GLOBAL_DAYS);
    let home_dir = crate::paths::resolve_home_dir().map(|p| p.to_string_lossy().to_string());
    let home_ref = home_dir.as_deref();

    let (scope, sessions_map, requests, tool_calls) =
        if let Some(conv_id) = req.conversation_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            load_session_tree_scope(conn, conv_id, days, home_ref)?
        } else {
            let cutoff_ts = now_ts.saturating_sub(days * SECONDS_PER_DAY);
            load_global_scope(conn, cutoff_ts, days, home_ref)?
        };

    let overview = compute_overview(&sessions_map, &requests);
    let variant_efficiency =
        compute_variant_efficiency(&sessions_map, &requests, overview.total_tokens, now_ts);
    let cache_waste = compute_cache_waste(&requests, overview.input_tokens);

    let (session_trees, phase_blocks, top_subagents) = match scope.kind {
        AdvisorScopeKind::Global => (
            compute_session_trees(&sessions_map, &requests, home_ref),
            Vec::new(),
            Vec::new(),
        ),
        AdvisorScopeKind::SessionTree => {
            let root_id = scope.root_conversation_id.as_deref().unwrap_or("");
            let blocks = compute_phase_blocks(conn, root_id, &sessions_map, &requests);
            let subs = compute_top_subagents(root_id, &sessions_map, &requests, &tool_calls);
            (Vec::new(), blocks, subs)
        }
    };

    let mcp_views = list_mcp(cfg).unwrap_or_default();
    let mcp_utilization = compute_mcp_utilization(&mcp_views, &tool_calls);
    let repeated_reads = compute_repeated_reads(&tool_calls, &sessions_map, home_ref);
    let tool_errors = compute_tool_errors(&tool_calls);
    let config = build_config_footprint(conn, cfg, &mcp_utilization);

    let findings = build_deterministic_findings(
        now_ts,
        &scope,
        &overview,
        &variant_efficiency,
        &top_subagents,
        &cache_waste,
        &mcp_utilization,
        &repeated_reads,
        &config,
    );

    let max_bytes = match scope.kind {
        AdvisorScopeKind::Global => GLOBAL_DIGEST_MAX_BYTES,
        AdvisorScopeKind::SessionTree => SESSION_DIGEST_MAX_BYTES,
    };

    let mut digest = AdvisorDigest {
        generated_at: now_ts,
        scope,
        overview,
        variant_efficiency,
        session_trees,
        phase_blocks,
        top_subagents,
        cache_waste,
        mcp_utilization,
        repeated_reads,
        tool_errors,
        config,
        findings,
        budget: Default::default(),
    };
    enforce_digest_budget(&mut digest, max_bytes);
    Ok(digest)
}

type ScopeLoadResult = (
    AdvisorScope,
    HashMap<String, SessionMeta>,
    Vec<RawRequest>,
    Vec<RawToolCall>,
);

#[derive(Default)]
struct VariantAccum {
    requests: u64,
    subagent_requests: u64,
    recent_7d_requests: u64,
    input_tokens: u64,
    cache_read_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
}

fn load_global_scope(
    conn: &Connection,
    cutoff_ts: i64,
    days: i64,
    _home: Option<&str>,
) -> Result<ScopeLoadResult> {
    let mut req_stmt = conn.prepare(
        "SELECT conversation_id, step_index, created_ts, model, model_family, model_variant,
                input_tokens, cache_read_tokens, output_tokens, total_tokens
         FROM requests
         WHERE has_tokens = 1 AND created_ts >= ?1
         ORDER BY conversation_id ASC, created_ts ASC, step_index ASC",
    )?;
    let requests: Vec<RawRequest> = req_stmt
        .query_map(params![cutoff_ts], |r| {
            let model: String = r.get(3)?;
            let model_family: String = r.get(4)?;
            let raw_variant: String = r.get(5)?;
            Ok(RawRequest {
                conversation_id: r.get(0)?,
                step_index: r.get(1)?,
                created_ts: r.get(2)?,
                model_variant: resolve_model_variant(&model, &model_family, &raw_variant),
                model_family,
                input_tokens: r.get::<_, i64>(6)?.max(0) as u64,
                cache_read_tokens: r.get::<_, i64>(7)?.max(0) as u64,
                output_tokens: r.get::<_, i64>(8)?.max(0) as u64,
                total_tokens: r.get::<_, i64>(9)?.max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut conv_ids: HashSet<String> = requests
        .iter()
        .map(|r| r.conversation_id.clone())
        .collect();
    let sessions_map = load_sessions_by_ids(conn, &mut conv_ids)?;

    let mut tool_stmt = conn.prepare(
        "SELECT conversation_id, step_index, tool_name, args_preview, is_error
         FROM request_tools
         WHERE created_ts >= ?1",
    )?;
    let tool_calls: Vec<RawToolCall> = tool_stmt
        .query_map(params![cutoff_ts], |r| {
            Ok(RawToolCall {
                conversation_id: r.get(0)?,
                step_index: r.get(1)?,
                tool_name: r.get(2)?,
                args_preview: r.get(3)?,
                is_error: r.get::<_, i64>(4)? != 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let earliest_request_ts = requests.iter().map(|r| r.created_ts).min();
    let scope = AdvisorScope {
        kind: AdvisorScopeKind::Global,
        days,
        root_conversation_id: None,
        title: None,
        project_name: None,
        earliest_request_ts,
    };
    Ok((scope, sessions_map, requests, tool_calls))
}

fn load_session_tree_scope(
    conn: &Connection,
    conversation_id: &str,
    days: i64,
    home: Option<&str>,
) -> Result<ScopeLoadResult> {
    let root_id: String = conn
        .query_row(
            "SELECT CASE WHEN root_conversation_id != '' THEN root_conversation_id ELSE conversation_id END
             FROM sessions WHERE conversation_id = ?1",
            params![conversation_id],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| conversation_id.to_string());

    let mut sess_stmt = conn.prepare(
        "SELECT conversation_id, title, project_name, agent_name,
                parent_conversation_id, root_conversation_id, nesting_depth
         FROM sessions
         WHERE conversation_id = ?1 OR root_conversation_id = ?1 OR parent_conversation_id = ?1",
    )?;
    let mut sessions_map = HashMap::new();
    let rows = sess_stmt.query_map(params![&root_id], |r| {
        Ok(SessionMeta {
            conversation_id: r.get(0)?,
            title: r.get(1)?,
            project_name: r.get(2)?,
            agent_name: r.get(3)?,
            parent_conversation_id: r.get(4)?,
            root_conversation_id: r.get(5)?,
            nesting_depth: r.get(6)?,
        })
    })?;
    for row in rows {
        let meta = row?;
        sessions_map.insert(meta.conversation_id.clone(), meta);
    }

    let mut tree_ids: Vec<String> = sessions_map.keys().cloned().collect();
    if tree_ids.is_empty() {
        tree_ids.push(root_id.clone());
    }
    tree_ids.sort();

    let placeholders = vec!["?"; tree_ids.len()].join(",");
    let req_sql = format!(
        "SELECT conversation_id, step_index, created_ts, model, model_family, model_variant,
                input_tokens, cache_read_tokens, output_tokens, total_tokens
         FROM requests
         WHERE has_tokens = 1 AND conversation_id IN ({placeholders})
         ORDER BY created_ts ASC, conversation_id ASC, step_index ASC"
    );
    let mut req_stmt = conn.prepare(&req_sql)?;
    let requests: Vec<RawRequest> = req_stmt
        .query_map(rusqlite::params_from_iter(tree_ids.iter()), |r| {
            let model: String = r.get(3)?;
            let model_family: String = r.get(4)?;
            let raw_variant: String = r.get(5)?;
            Ok(RawRequest {
                conversation_id: r.get(0)?,
                step_index: r.get(1)?,
                created_ts: r.get(2)?,
                model_variant: resolve_model_variant(&model, &model_family, &raw_variant),
                model_family,
                input_tokens: r.get::<_, i64>(6)?.max(0) as u64,
                cache_read_tokens: r.get::<_, i64>(7)?.max(0) as u64,
                output_tokens: r.get::<_, i64>(8)?.max(0) as u64,
                total_tokens: r.get::<_, i64>(9)?.max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let tool_sql = format!(
        "SELECT conversation_id, step_index, tool_name, args_preview, is_error
         FROM request_tools
         WHERE conversation_id IN ({placeholders})"
    );
    let mut tool_stmt = conn.prepare(&tool_sql)?;
    let tool_calls: Vec<RawToolCall> = tool_stmt
        .query_map(rusqlite::params_from_iter(tree_ids.iter()), |r| {
            Ok(RawToolCall {
                conversation_id: r.get(0)?,
                step_index: r.get(1)?,
                tool_name: r.get(2)?,
                args_preview: r.get(3)?,
                is_error: r.get::<_, i64>(4)? != 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let root_meta = sessions_map.get(&root_id);
    let title = root_meta
        .map(|m| truncate_chars(&redact_text(&m.title, home), MAX_TITLE_CHARS))
        .filter(|s| !s.is_empty());
    let project_name = root_meta
        .map(|m| m.project_name.clone())
        .filter(|s| !s.is_empty());
    let earliest_request_ts = requests.iter().map(|r| r.created_ts).min();

    let scope = AdvisorScope {
        kind: AdvisorScopeKind::SessionTree,
        days,
        root_conversation_id: Some(root_id),
        title,
        project_name,
        earliest_request_ts,
    };
    Ok((scope, sessions_map, requests, tool_calls))
}

fn load_sessions_by_ids(
    conn: &Connection,
    conv_ids: &mut HashSet<String>,
) -> Result<HashMap<String, SessionMeta>> {
    let mut out = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT conversation_id, title, project_name, agent_name,
                parent_conversation_id, root_conversation_id, nesting_depth
         FROM sessions",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SessionMeta {
            conversation_id: r.get(0)?,
            title: r.get(1)?,
            project_name: r.get(2)?,
            agent_name: r.get(3)?,
            parent_conversation_id: r.get(4)?,
            root_conversation_id: r.get(5)?,
            nesting_depth: r.get(6)?,
        })
    })?;
    let mut all = HashMap::new();
    for row in rows {
        let meta = row?;
        all.insert(meta.conversation_id.clone(), meta);
    }

    let mut extra_roots = Vec::new();
    for cid in conv_ids.iter() {
        if let Some(meta) = all.get(cid) {
            if !meta.root_conversation_id.is_empty() && !conv_ids.contains(&meta.root_conversation_id) {
                extra_roots.push(meta.root_conversation_id.clone());
            }
            out.insert(cid.clone(), meta.clone());
        }
    }
    for rid in extra_roots {
        conv_ids.insert(rid.clone());
        if let Some(meta) = all.get(&rid) {
            out.insert(rid, meta.clone());
        }
    }
    Ok(out)
}

fn is_subagent(meta: Option<&SessionMeta>) -> bool {
    meta.is_some_and(|m| !m.parent_conversation_id.is_empty() || m.nesting_depth > 0)
}

fn compute_overview(
    sessions: &HashMap<String, SessionMeta>,
    requests: &[RawRequest],
) -> OverviewMetrics {
    let mut input_tokens = 0u64;
    let mut cache_read_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut total_tokens = 0u64;
    let mut high_water_requests = 0u64;
    let mut high_water_tokens = 0u64;

    let mut active_convs: HashSet<&str> = HashSet::new();
    let mut first_turn_ctx: HashMap<&str, (i64, u64)> = HashMap::new();

    for r in requests {
        active_convs.insert(&r.conversation_id);
        input_tokens += r.input_tokens;
        cache_read_tokens += r.cache_read_tokens;
        output_tokens += r.output_tokens;
        total_tokens += r.total_tokens;

        let ctx = r.input_tokens.saturating_add(r.cache_read_tokens);
        if ctx >= HIGH_WATER_CONTEXT_TOKENS {
            high_water_requests += 1;
            high_water_tokens += r.total_tokens;
        }
        first_turn_ctx
            .entry(&r.conversation_id)
            .and_modify(|entry| {
                if r.step_index < entry.0 {
                    *entry = (r.step_index, ctx);
                }
            })
            .or_insert((r.step_index, ctx));
    }

    let mut root_sessions = 0u64;
    let mut subagent_sessions = 0u64;
    for cid in active_convs {
        if is_subagent(sessions.get(cid)) {
            subagent_sessions += 1;
        } else {
            root_sessions += 1;
        }
    }

    let mut prefixes: Vec<u64> = first_turn_ctx
        .values()
        .map(|(_, ctx)| *ctx)
        .filter(|&c| c > 0)
        .collect();
    prefixes.sort_unstable();

    let denom_cache = input_tokens.saturating_add(cache_read_tokens);
    let cache_hit_rate_pct = if denom_cache > 0 {
        round1((cache_read_tokens as f64 / denom_cache as f64) * 100.0)
    } else {
        0.0
    };
    let high_water_tokens_pct = if total_tokens > 0 {
        round1((high_water_tokens as f64 / total_tokens as f64) * 100.0)
    } else {
        0.0
    };

    OverviewMetrics {
        root_sessions,
        subagent_sessions,
        requests: requests.len() as u64,
        input_tokens,
        cache_read_tokens,
        output_tokens,
        total_tokens,
        cache_hit_rate_pct,
        high_water_requests,
        high_water_tokens_pct,
        first_turn_prefix_median: percentile_u64(&prefixes, 0.50),
        first_turn_prefix_p90: percentile_u64(&prefixes, 0.90),
    }
}

fn compute_variant_efficiency(
    sessions: &HashMap<String, SessionMeta>,
    requests: &[RawRequest],
    grand_total: u64,
    now_ts: i64,
) -> Vec<VariantEfficiencyRow> {
    let recent_cutoff = now_ts.saturating_sub(RECENT_TREND_DAYS * SECONDS_PER_DAY);
    let mut map: HashMap<(String, String), VariantAccum> = HashMap::new();
    for r in requests {
        let fam = if r.model_family.is_empty() {
            "unknown".to_string()
        } else {
            r.model_family.clone()
        };
        let var = if r.model_variant.is_empty() {
            "default".to_string()
        } else {
            r.model_variant.clone()
        };
        let e = map.entry((fam, var)).or_default();
        e.requests += 1;
        if is_subagent(sessions.get(&r.conversation_id)) {
            e.subagent_requests += 1;
        }
        if r.created_ts >= recent_cutoff {
            e.recent_7d_requests += 1;
        }
        e.input_tokens += r.input_tokens;
        e.cache_read_tokens += r.cache_read_tokens;
        e.output_tokens += r.output_tokens;
        e.total_tokens += r.total_tokens;
    }

    let mut rows: Vec<VariantEfficiencyRow> = map
        .into_iter()
        .map(|((fam, var), acc)| VariantEfficiencyRow {
            model_family: fam,
            model_variant: var,
            requests: acc.requests,
            subagent_requests: acc.subagent_requests,
            recent_7d_requests: acc.recent_7d_requests,
            input_tokens: acc.input_tokens,
            cache_read_tokens: acc.cache_read_tokens,
            output_tokens: acc.output_tokens,
            avg_output_tokens: acc.output_tokens.checked_div(acc.requests).unwrap_or(0),
            total_tokens: acc.total_tokens,
            share_pct: if grand_total > 0 {
                round1((acc.total_tokens as f64 / grand_total as f64) * 100.0)
            } else {
                0.0
            },
        })
        .collect();
    rows.sort_by_key(|r| Reverse(r.total_tokens));
    rows.truncate(TOP_VARIANTS);
    rows
}

fn compute_cache_waste(requests: &[RawRequest], total_input: u64) -> CacheWasteSummary {
    let mut by_conv: HashMap<&str, Vec<&RawRequest>> = HashMap::new();
    for r in requests {
        by_conv.entry(&r.conversation_id).or_default().push(r);
    }

    let mut summary = CacheWasteSummary::default();
    let mut samples: Vec<CacheMissSample> = Vec::new();

    for (cid, mut list) in by_conv {
        list.sort_by_key(|r| (r.created_ts, r.step_index));
        for pair in list.windows(2) {
            let prev = pair[0];
            let curr = pair[1];
            let prev_ctx = prev.input_tokens.saturating_add(prev.cache_read_tokens);
            if prev_ctx < COLD_MISS_MIN_PREV_CONTEXT || curr.input_tokens < COLD_MISS_MIN_INPUT_TOKENS
            {
                continue;
            }
            let cache_collapsed = curr.cache_read_tokens.saturating_mul(2) < prev_ctx
                && curr.input_tokens.saturating_mul(2) >= curr.cache_read_tokens;
            if !cache_collapsed {
                continue;
            }

            let gap = curr.created_ts.saturating_sub(prev.created_ts);
            let switched = prev.model_family != curr.model_family
                || prev.model_variant != curr.model_variant;

            let reason = if gap >= OVERNIGHT_GAP_SECS {
                summary.overnight_resume_misses += 1;
                "overnight_resume"
            } else if gap >= IDLE_GAP_SECS {
                summary.idle_gap_misses += 1;
                "idle_gap"
            } else if switched {
                summary.model_switch_misses += 1;
                "model_switch"
            } else {
                summary.short_gap_misses += 1;
                summary.short_gap_wasted_tokens += curr.input_tokens;
                continue;
            };

            summary.total_cold_misses += 1;
            summary.wasted_input_tokens += curr.input_tokens;
            samples.push(CacheMissSample {
                conversation_id: cid.chars().take(8).collect(),
                step_index: curr.step_index,
                reason: reason.to_string(),
                gap_secs: gap,
                input_tokens: curr.input_tokens,
            });
        }
    }

    samples.sort_by_key(|s| Reverse(s.input_tokens));
    samples.truncate(TOP_CACHE_SAMPLES);
    summary.top_samples = samples;
    summary.share_of_input_pct = if total_input > 0 {
        round1((summary.wasted_input_tokens as f64 / total_input as f64) * 100.0)
    } else {
        0.0
    };
    summary
}

fn compute_session_trees(
    sessions: &HashMap<String, SessionMeta>,
    requests: &[RawRequest],
    home: Option<&str>,
) -> Vec<SessionTreeHotspot> {
    struct Acc {
        subagents: HashSet<String>,
        requests: u64,
        root_tokens: u64,
        subagent_tokens: u64,
        input_tokens: u64,
        cache_read_tokens: u64,
        output_tokens: u64,
        total_tokens: u64,
    }

    let mut trees: HashMap<String, Acc> = HashMap::new();
    for r in requests {
        let meta = sessions.get(&r.conversation_id);
        let root_id = meta
            .map(|m| {
                if !m.root_conversation_id.is_empty() {
                    m.root_conversation_id.clone()
                } else {
                    m.conversation_id.clone()
                }
            })
            .unwrap_or_else(|| r.conversation_id.clone());
        let sub = is_subagent(meta) || root_id != r.conversation_id;
        let acc = trees.entry(root_id).or_insert_with(|| Acc {
            subagents: HashSet::new(),
            requests: 0,
            root_tokens: 0,
            subagent_tokens: 0,
            input_tokens: 0,
            cache_read_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
        });
        acc.requests += 1;
        acc.input_tokens += r.input_tokens;
        acc.cache_read_tokens += r.cache_read_tokens;
        acc.output_tokens += r.output_tokens;
        acc.total_tokens += r.total_tokens;
        if sub {
            acc.subagents.insert(r.conversation_id.clone());
            acc.subagent_tokens += r.total_tokens;
        } else {
            acc.root_tokens += r.total_tokens;
        }
    }

    let mut rows: Vec<SessionTreeHotspot> = trees
        .into_iter()
        .filter(|(_, acc)| acc.total_tokens >= MIN_SESSION_TREE_TOKENS)
        .map(|(root_id, acc)| {
            let meta = sessions.get(&root_id);
            let title = meta
                .map(|m| truncate_chars(&redact_text(&m.title, home), MAX_TITLE_CHARS))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(untitled)".to_string());
            let project_name = meta
                .map(|m| m.project_name.clone())
                .unwrap_or_default();
            let denom = acc.input_tokens + acc.cache_read_tokens;
            SessionTreeHotspot {
                root_conversation_id: root_id,
                title,
                project_name,
                subagent_count: acc.subagents.len() as u64,
                requests: acc.requests,
                root_tokens: acc.root_tokens,
                subagent_tokens: acc.subagent_tokens,
                output_tokens: acc.output_tokens,
                total_tokens: acc.total_tokens,
                cache_hit_rate_pct: if denom > 0 {
                    round1((acc.cache_read_tokens as f64 / denom as f64) * 100.0)
                } else {
                    0.0
                },
            }
        })
        .collect();

    rows.sort_by_key(|r| Reverse(r.total_tokens));
    rows.truncate(TOP_SESSION_TREES);
    rows
}

fn compute_phase_blocks(
    conn: &Connection,
    root_id: &str,
    sessions: &HashMap<String, SessionMeta>,
    requests: &[RawRequest],
) -> Vec<SessionPhaseBlock> {
    if requests.is_empty() {
        return Vec::new();
    }

    let mut sorted: Vec<&RawRequest> = requests.iter().collect();
    sorted.sort_by_key(|r| (r.created_ts, r.step_index));

    struct MutableBlock {
        role: String,
        model_variant: String,
        start_ts: i64,
        end_ts: i64,
        subagents: HashSet<String>,
        requests: u64,
        input_tokens: u64,
        cache_read_tokens: u64,
        output_tokens: u64,
        total_tokens: u64,
    }

    let mut blocks: Vec<MutableBlock> = Vec::new();
    for r in sorted {
        let sub = is_subagent(sessions.get(&r.conversation_id)) || r.conversation_id != root_id;
        let role = if sub { "subagent" } else { "root" };
        let mv = if r.model_variant.is_empty() {
            r.model_family.clone()
        } else {
            format!("{}-{}", r.model_family, r.model_variant)
        };

        let same_phase = blocks.last().is_some_and(|b| {
            b.role == role
                && b.model_variant == mv
                && r.created_ts.saturating_sub(b.end_ts) < OVERNIGHT_GAP_SECS
        });

        if same_phase {
            let b = blocks.last_mut().unwrap();
            b.end_ts = b.end_ts.max(r.created_ts);
            if sub {
                b.subagents.insert(r.conversation_id.clone());
            }
            b.requests += 1;
            b.input_tokens += r.input_tokens;
            b.cache_read_tokens += r.cache_read_tokens;
            b.output_tokens += r.output_tokens;
            b.total_tokens += r.total_tokens;
        } else {
            let mut subagents = HashSet::new();
            if sub {
                subagents.insert(r.conversation_id.clone());
            }
            blocks.push(MutableBlock {
                role: role.to_string(),
                model_variant: mv,
                start_ts: r.created_ts,
                end_ts: r.created_ts,
                subagents,
                requests: 1,
                input_tokens: r.input_tokens,
                cache_read_tokens: r.cache_read_tokens,
                output_tokens: r.output_tokens,
                total_tokens: r.total_tokens,
            });
        }
    }

    let mut out: Vec<SessionPhaseBlock> = blocks
        .into_iter()
        .enumerate()
        .map(|(idx, b)| {
            let label = if b.role == "subagent" {
                format!("P{}: {} subagents", idx + 1, b.subagents.len())
            } else {
                format!("P{}: root", idx + 1)
            };
            let drop = estimate_phase_5h_drop(conn, b.start_ts, b.end_ts);
            SessionPhaseBlock {
                label,
                role: b.role,
                model_variant: b.model_variant,
                requests: b.requests,
                input_tokens: b.input_tokens,
                cache_read_tokens: b.cache_read_tokens,
                output_tokens: b.output_tokens,
                total_tokens: b.total_tokens,
                quota_5h_drop_pct: drop,
            }
        })
        .collect();

    if out.len() > TOP_PHASE_BLOCKS {
        out.sort_by_key(|b| Reverse(b.total_tokens));
        out.truncate(TOP_PHASE_BLOCKS);
    }
    out
}

fn estimate_phase_5h_drop(conn: &Connection, start_ts: i64, end_ts: i64) -> Option<f64> {
    let mut stmt = conn
        .prepare(
            "SELECT account_email, reset_time, remaining_fraction
             FROM quota_snapshots
             WHERE pool = 'gemini-5h' AND ts BETWEEN ?1 AND ?2
             ORDER BY ts ASC",
        )
        .ok()?;
    let rows = stmt
        .query_map(params![start_ts.saturating_sub(60), end_ts.saturating_add(60)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
            ))
        })
        .ok()?;

    let mut epoch_bounds: HashMap<(String, String), (f64, f64)> = HashMap::new();
    for row in rows.flatten() {
        let (acc, reset, frac) = row;
        if !(0.0..=1.0).contains(&frac) {
            continue;
        }
        epoch_bounds
            .entry((acc, reset))
            .and_modify(|(first, low)| {
                if frac < *low {
                    *low = frac;
                }
                let _ = first;
            })
            .or_insert((frac, frac));
    }

    let total_drop: f64 = epoch_bounds
        .values()
        .map(|(first, low)| (first - low).max(0.0) * 100.0)
        .sum();
    if total_drop >= 0.1 {
        Some(round1(total_drop))
    } else {
        None
    }
}

fn compute_top_subagents(
    root_id: &str,
    sessions: &HashMap<String, SessionMeta>,
    requests: &[RawRequest],
    tool_calls: &[RawToolCall],
) -> Vec<SubagentHotspot> {
    let mut map: HashMap<String, (String, String, u64, u64, u64, u64)> = HashMap::new();
    for r in requests {
        let meta = sessions.get(&r.conversation_id);
        if !is_subagent(meta) && r.conversation_id == root_id {
            continue;
        }
        let agent = meta
            .map(|m| m.agent_name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "subagent".to_string());
        let mv = if r.model_variant.is_empty() {
            r.model_family.clone()
        } else {
            format!("{}-{}", r.model_family, r.model_variant)
        };
        let e = map
            .entry(r.conversation_id.clone())
            .or_insert((agent, mv, 0, 0, 0, 0));
        e.2 += 1;
        e.3 += r.input_tokens;
        e.4 += r.output_tokens;
        e.5 += r.total_tokens;
    }

    let mut per_step_tools: HashMap<(&str, i64), u64> = HashMap::new();
    let mut total_tools_by_conv: HashMap<&str, u64> = HashMap::new();
    for tc in tool_calls {
        *per_step_tools
            .entry((tc.conversation_id.as_str(), tc.step_index))
            .or_insert(0) += 1;
        *total_tools_by_conv
            .entry(tc.conversation_id.as_str())
            .or_insert(0) += 1;
    }
    let mut single_turns_by_conv: HashMap<&str, u64> = HashMap::new();
    for ((cid, _), cnt) in per_step_tools {
        if cnt == 1 {
            *single_turns_by_conv.entry(cid).or_insert(0) += 1;
        }
    }

    let mut rows: Vec<SubagentHotspot> = map
        .into_iter()
        .map(|(cid, (agent, mv, reqs, inp, out, tot))| {
            let total_tools = total_tools_by_conv.get(cid.as_str()).copied().unwrap_or(0);
            let single_tool_turns = single_turns_by_conv.get(cid.as_str()).copied().unwrap_or(0);
            let avg_tools_per_turn = if reqs > 0 {
                ((total_tools as f64 / reqs as f64) * 100.0).round() / 100.0
            } else {
                0.0
            };
            SubagentHotspot {
                conversation_id: cid.chars().take(8).collect(),
                agent_name: agent,
                model_variant: mv,
                requests: reqs,
                input_tokens: inp,
                output_tokens: out,
                total_tokens: tot,
                avg_tools_per_turn,
                single_tool_turns,
            }
        })
        .collect();
    rows.sort_by_key(|r| Reverse(r.total_tokens));
    rows.truncate(TOP_SUBAGENTS);
    rows
}

fn compute_mcp_utilization(
    mcp_views: &[crate::agyconfig::McpServerView],
    tool_calls: &[RawToolCall],
) -> Vec<McpUtilizationRow> {
    let mut counts: HashMap<String, (u64, u64)> = HashMap::new();
    let known_names: Vec<String> = mcp_views.iter().map(|m| m.name.clone()).collect();

    for tc in tool_calls {
        let server = extract_mcp_server(&tc.tool_name, &tc.args_preview, &known_names);
        if let Some(srv) = server {
            let e = counts.entry(srv).or_insert((0, 0));
            e.0 += 1;
            if tc.is_error {
                e.1 += 1;
            }
        }
    }

    let mut rows: Vec<McpUtilizationRow> = mcp_views
        .iter()
        .map(|m| {
            let (calls, errs) = counts.get(&m.name).copied().unwrap_or((0, 0));
            McpUtilizationRow {
                name: m.name.clone(),
                enabled: m.enabled,
                tool_count: m.tool_count,
                call_count: calls,
                error_count: errs,
                idle_enabled: m.enabled && calls == 0,
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        b.idle_enabled
            .cmp(&a.idle_enabled)
            .then_with(|| b.tool_count.cmp(&a.tool_count))
            .then_with(|| b.call_count.cmp(&a.call_count))
            .then_with(|| a.name.cmp(&b.name))
    });
    rows
}

fn resolve_model_variant(model: &str, model_family: &str, model_variant: &str) -> String {
    let trimmed = model_variant.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() {
        return String::new();
    }
    const KNOWN_VARIANTS: &[&str] = &["xhigh", "medium", "minimal", "high", "low", "max"];
    for variant in KNOWN_VARIANTS {
        if m.ends_with(&format!("-{variant}"))
            || m.ends_with(&format!("_{variant}"))
            || m.ends_with(&format!("({variant})"))
            || m.ends_with(&format!(" {variant}"))
        {
            return (*variant).to_string();
        }
    }
    let fam = model_family.trim().to_ascii_lowercase();
    if !fam.is_empty() {
        if let Some(rest) = m.strip_prefix(&fam) {
            let rest = rest.trim_start_matches(['-', '_', ' ']);
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    String::new()
}

fn extract_mcp_server(tool_name: &str, args_preview: &str, known_names: &[String]) -> Option<String> {
    if tool_name == "call_mcp_tool" {
        if let Some(srv) = extract_json_string_field(args_preview, "ServerName")
            .or_else(|| extract_json_string_field(args_preview, "server_name"))
        {
            return Some(resolve_known_mcp_name(&srv, known_names));
        }
    }
    if let Some(rest) = tool_name.strip_prefix("mcp__") {
        if let Some((srv, _)) = rest.split_once("__") {
            return Some(resolve_known_mcp_name(srv, known_names));
        }
    }
    for name in known_names {
        if tool_name.starts_with(&format!("{name}__"))
            || tool_name.starts_with(&format!("{name}:"))
            || tool_name.starts_with(&format!("{name}."))
        {
            return Some(name.clone());
        }
    }
    None
}

fn resolve_known_mcp_name(raw_server: &str, known_names: &[String]) -> String {
    let trimmed = raw_server.trim();
    if let Some(exact) = known_names
        .iter()
        .find(|n| n.eq_ignore_ascii_case(trimmed))
    {
        return exact.clone();
    }
    let lower = trimmed.to_ascii_lowercase();
    let mut best: Option<&String> = None;
    for name in known_names {
        let nl = name.to_ascii_lowercase();
        let matched = lower.ends_with(&format!("_{nl}"))
            || lower.ends_with(&format!("-{nl}"))
            || lower.ends_with(&format!("/{nl}"))
            || lower.ends_with(&format!(":{nl}"));
        if matched && best.is_none_or(|b| name.len() > b.len()) {
            best = Some(name);
        }
    }
    best.cloned().unwrap_or_else(|| trimmed.to_string())
}

fn compute_repeated_reads(
    tool_calls: &[RawToolCall],
    sessions: &HashMap<String, SessionMeta>,
    home: Option<&str>,
) -> Vec<RepeatedReadHotspot> {
    struct Acc {
        count: u64,
        convs: HashSet<String>,
        subagents: HashSet<String>,
        root_reads: u64,
        subagent_reads: u64,
        span_sum: u64,
        span_count: u64,
    }

    let mut by_path: HashMap<String, Acc> = HashMap::new();
    for tc in tool_calls {
        let lower = tc.tool_name.to_ascii_lowercase();
        if !matches!(
            lower.as_str(),
            "read_file" | "view_file" | "read" | "read_notebook"
        ) {
            continue;
        }
        let Some(raw_path) = extract_json_string_field(&tc.args_preview, "Path")
            .or_else(|| extract_json_string_field(&tc.args_preview, "path"))
            .or_else(|| extract_json_string_field(&tc.args_preview, "AbsolutePath"))
            .or_else(|| extract_json_string_field(&tc.args_preview, "file_path"))
        else {
            continue;
        };
        let norm_path = truncate_chars(&redact_text(&raw_path, home), MAX_PATH_CHARS);
        let acc = by_path.entry(norm_path).or_insert_with(|| Acc {
            count: 0,
            convs: HashSet::new(),
            subagents: HashSet::new(),
            root_reads: 0,
            subagent_reads: 0,
            span_sum: 0,
            span_count: 0,
        });
        acc.count += 1;
        acc.convs.insert(tc.conversation_id.clone());
        if is_subagent(sessions.get(&tc.conversation_id)) {
            acc.subagent_reads += 1;
            acc.subagents.insert(tc.conversation_id.clone());
        } else {
            acc.root_reads += 1;
        }

        let start = extract_json_u64_field(&tc.args_preview, "StartLine")
            .or_else(|| extract_json_u64_field(&tc.args_preview, "start_line"));
        let end = extract_json_u64_field(&tc.args_preview, "EndLine")
            .or_else(|| extract_json_u64_field(&tc.args_preview, "end_line"));
        if let (Some(s), Some(e)) = (start, end) {
            if e >= s {
                acc.span_sum += e - s + 1;
                acc.span_count += 1;
            }
        }
    }

    let mut rows: Vec<RepeatedReadHotspot> = by_path
        .into_iter()
        .filter(|(_, acc)| acc.count >= REPEATED_READ_MIN_COUNT)
        .map(|(path, acc)| RepeatedReadHotspot {
            path,
            read_count: acc.count,
            distinct_conversations: acc.convs.len() as u64,
            avg_line_span: acc.span_sum.checked_div(acc.span_count),
            root_reads: acc.root_reads,
            subagent_reads: acc.subagent_reads,
            distinct_subagents: acc.subagents.len() as u64,
        })
        .collect();
    rows.sort_by_key(|r| Reverse(r.read_count));
    rows.truncate(TOP_REPEATED_READS);
    rows
}

fn compute_tool_errors(tool_calls: &[RawToolCall]) -> Vec<ToolErrorHotspot> {
    let mut map: HashMap<String, (u64, u64)> = HashMap::new();
    for tc in tool_calls {
        let e = map.entry(tc.tool_name.clone()).or_insert((0, 0));
        e.0 += 1;
        if tc.is_error {
            e.1 += 1;
        }
    }

    let mut rows: Vec<ToolErrorHotspot> = map
        .into_iter()
        .filter(|(_, (_, errs))| *errs >= 2)
        .map(|(name, (total, errs))| ToolErrorHotspot {
            tool_name: name,
            total_calls: total,
            error_count: errs,
            error_rate_pct: if total > 0 {
                round1((errs as f64 / total as f64) * 100.0)
            } else {
                0.0
            },
        })
        .collect();
    rows.sort_by_key(|r| Reverse(r.error_count));
    rows.truncate(TOP_TOOL_ERRORS);
    rows
}

fn build_config_footprint(
    conn: &Connection,
    cfg: &ConfigPaths,
    mcp_rows: &[McpUtilizationRow],
) -> ConfigFootprint {
    let rules = match read_rules(cfg) {
        Ok(rv) => RulesFootprint {
            exists: rv.exists,
            bytes: rv.bytes,
            est_tokens: rv.est_tokens,
            sections: extract_markdown_outline(&rv.content),
        },
        Err(_) => RulesFootprint::default(),
    };

    let enabled_mcp_count = mcp_rows.iter().filter(|m| m.enabled).count();
    let idle_mcp_count = mcp_rows.iter().filter(|m| m.idle_enabled).count();
    let enabled_mcp_tool_count: usize = mcp_rows
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.tool_count)
        .sum();
    let idle_mcp_tool_count: usize = mcp_rows
        .iter()
        .filter(|m| m.idle_enabled)
        .map(|m| m.tool_count)
        .sum();

    let raw_skills = list_skills(cfg);
    let mut dedup_skills: HashMap<String, crate::agyconfig::SkillInfo> = HashMap::new();
    for s in raw_skills {
        let key = s.name.to_ascii_lowercase();
        match dedup_skills.get(&key) {
            Some(existing) if existing.editable && !s.editable => {}
            Some(existing) if existing.editable == s.editable => {}
            _ => {
                dedup_skills.insert(key, s);
            }
        }
    }
    let skills: Vec<crate::agyconfig::SkillInfo> = dedup_skills.into_values().collect();
    let skills_count = skills.len();
    let skills_desc_tokens_total: usize = skills.iter().map(|s| s.desc_tokens).sum();
    let editable_skills_count = skills.iter().filter(|s| s.editable).count();
    let editable_skills_desc_tokens: usize = skills
        .iter()
        .filter(|s| s.editable)
        .map(|s| s.desc_tokens)
        .sum();
    let mut top_skills: Vec<SkillFootprintRow> = skills
        .into_iter()
        .filter(|s| s.editable)
        .map(|s| SkillFootprintRow {
            name: s.name,
            source: s.source,
            editable: s.editable,
            bytes: s.bytes,
            desc_tokens: s.desc_tokens,
        })
        .collect();
    top_skills.sort_by_key(|s| (Reverse(s.desc_tokens), Reverse(s.bytes)));
    top_skills.truncate(TOP_SKILLS);

    let plugins_count = list_plugins(cfg).len();
    let (context_mode_max_read_bytes, context_mode_source_max_bytes, context_mode_updated_ts) =
        read_context_mode_limits();

    let compact = analyze_compact(conn, cfg).ok().map(|c| {
        let balanced = c
            .strategies
            .iter()
            .find(|s| s.id == "balanced")
            .map(|s| s.tokens)
            .unwrap_or(c.recommended_tokens);
        let current_tokens = c
            .current_override
            .as_deref()
            .and_then(parse_absolute_compact_tokens);
        let active_strategy = current_tokens.and_then(|cur| {
            if c.strategies
                .iter()
                .any(|s| s.id == c.auto_tune.strategy && s.tokens == cur)
            {
                return Some(c.auto_tune.strategy.clone());
            }
            c.strategies
                .iter()
                .find(|s| s.tokens == cur)
                .map(|s| s.id.clone())
        });
        let strategies = c
            .strategies
            .iter()
            .map(|s| CompactStrategyDigest {
                id: s.id.clone(),
                tokens: s.tokens,
                est_quota_delta_pct: s.est_quota_delta_pct,
                est_compactions_30d: s.est_compactions_30d,
                est_affected_sessions_pct: s.est_affected_sessions_pct,
            })
            .collect();
        CompactDigestSummary {
            current_tokens,
            recommended_balanced: balanced,
            active_strategy,
            auto_tune_enabled: c.auto_tune.enabled,
            last_applied_ts: c.auto_tune.last_applied_ts,
            quota_knee_tokens: c.quota_knee_tokens,
            window_warning_count: usize::from(c.window_warning.is_some()),
            strategies,
        }
    });

    ConfigFootprint {
        rules,
        enabled_mcp_count,
        idle_mcp_count,
        enabled_mcp_tool_count,
        idle_mcp_tool_count,
        skills_count,
        skills_desc_tokens_total,
        editable_skills_count,
        editable_skills_desc_tokens,
        top_skills,
        plugins_count,
        context_mode_max_read_bytes,
        context_mode_source_max_bytes,
        context_mode_updated_ts,
        compact,
    }
}

fn extract_markdown_outline(content: &str) -> Vec<RulesOutlineSection> {
    let mut sections: Vec<(String, usize, usize)> = Vec::new();
    let mut current_heading = "(intro)".to_string();
    let mut current_bytes = 0usize;
    let mut current_tokens = 0usize;

    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("# ") || trimmed.starts_with("## ") {
            if current_bytes > 0 {
                sections.push((current_heading, current_bytes, current_tokens));
            }
            current_heading = truncate_chars(trimmed.trim_start_matches('#').trim(), MAX_HEADING_CHARS);
            current_bytes = line.len() + 1;
            current_tokens = est_tokens(line);
        } else {
            current_bytes += line.len() + 1;
            current_tokens += est_tokens(line);
        }
    }
    if current_bytes > 0 {
        sections.push((current_heading, current_bytes, current_tokens));
    }

    let mut out: Vec<RulesOutlineSection> = sections
        .into_iter()
        .map(|(heading, bytes, est_tokens)| RulesOutlineSection {
            heading,
            bytes,
            est_tokens,
        })
        .collect();
    out.sort_by_key(|s| Reverse(s.bytes));
    out.truncate(TOP_RULES_SECTIONS);
    out
}

fn read_context_mode_limits() -> (Option<u64>, Option<u64>, Option<i64>) {
    let Some(home) = crate::paths::resolve_home_dir() else {
        return (None, None, None);
    };
    let path = home.join(".context-mode").join("context-mode.json");
    let updated_ts = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    let Ok(raw) = fs::read_to_string(&path) else {
        return (None, None, updated_ts);
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return (None, None, updated_ts);
    };
    let max_read = val.get("maxReadBytes").and_then(Value::as_u64);
    let source_max = val.get("sourceMaxBytes").and_then(Value::as_u64);
    (max_read, source_max, updated_ts)
}

#[allow(clippy::too_many_arguments)]
fn build_deterministic_findings(
    now_ts: i64,
    scope: &AdvisorScope,
    overview: &OverviewMetrics,
    variants: &[VariantEfficiencyRow],
    top_subagents: &[SubagentHotspot],
    cache_waste: &CacheWasteSummary,
    mcp_rows: &[McpUtilizationRow],
    repeated_reads: &[RepeatedReadHotspot],
    config: &ConfigFootprint,
) -> Vec<DeterministicFinding> {
    let mut out = Vec::new();

    let idle_heavy: Vec<&McpUtilizationRow> = mcp_rows
        .iter()
        .filter(|m| m.idle_enabled && m.tool_count >= IDLE_HEAVY_MCP_TOOL_THRESHOLD)
        .collect();
    if !idle_heavy.is_empty() {
        let names: Vec<&str> = idle_heavy.iter().map(|m| m.name.as_str()).collect();
        let tools_sum: usize = idle_heavy.iter().map(|m| m.tool_count).sum();
        out.push(DeterministicFinding {
            id: "idle_heavy_mcp".to_string(),
            severity: "high".to_string(),
            category: "mcp".to_string(),
            title: "存在已启用但长期 0 调用的重型 MCP".to_string(),
            detail: format!(
                "{} 在统计窗口内调用 0 次，但持续向每轮系统前缀注入约 {} 个工具声明。",
                names.join(", "),
                tools_sum
            ),
            metric: format!("{} 个闲置 MCP · {} 工具声明", idle_heavy.len(), tools_sum),
            action_hint: Some("disable_idle_mcp".to_string()),
        });
    }

    let xhigh_row = variants
        .iter()
        .find(|v| v.model_variant.eq_ignore_ascii_case("xhigh") && v.requests >= 5);
    let med_row = variants
        .iter()
        .find(|v| v.model_variant.eq_ignore_ascii_case("medium") && v.requests >= 5);
    if let Some(xh) = xhigh_row {
        if xh.share_pct >= 30.0 {
            let ratio_note = med_row
                .filter(|m| m.avg_output_tokens > 0)
                .map(|m| {
                    format!(
                        "（均次输出 {} tok，为 medium 的 {:.1}x）",
                        xh.avg_output_tokens,
                        xh.avg_output_tokens as f64 / m.avg_output_tokens as f64
                    )
                })
                .unwrap_or_default();
            let sub_note = if xh.subagent_requests > 0 {
                format!("，含子代理 {} 次、近 7 天 {} 次", xh.subagent_requests, xh.recent_7d_requests)
            } else {
                format!("，近 7 天 {} 次", xh.recent_7d_requests)
            };
            out.push(DeterministicFinding {
                id: "xhigh_effort_dominance".to_string(),
                severity: "high".to_string(),
                category: "model".to_string(),
                title: "XHigh 推理档位占比偏高，隐藏思考放大配额消耗".to_string(),
                detail: format!(
                    "{} xhigh 占总消耗 {:.1}%{}{}；日常扫描/子代理建议降至 medium。",
                    xh.model_family, xh.share_pct, ratio_note, sub_note
                ),
                metric: format!("{:.1}% 总消耗 · {} 次请求", xh.share_pct, xh.requests),
                action_hint: Some("lower_subagent_effort".to_string()),
            });
        }
    }

    if cache_waste.total_cold_misses > 0
        && (cache_waste.share_of_input_pct >= CACHE_WASTE_WARN_PCT
            || cache_waste.overnight_resume_misses > 0)
    {
        out.push(DeterministicFinding {
            id: "cache_cold_misses".to_string(),
            severity: if cache_waste.share_of_input_pct >= 25.0 {
                "high".to_string()
            } else {
                "medium".to_string()
            },
            category: "cache".to_string(),
            title: "存在高频缓存失效 / 隔夜续跑高水位旧会话".to_string(),
            detail: format!(
                "检测到 {} 次全量缓存冷启（隔夜续跑 {} 次、停顿超时 {} 次、切模型 {} 次），累计浪费非缓存输入占总输入 {:.1}%。",
                cache_waste.total_cold_misses,
                cache_waste.overnight_resume_misses,
                cache_waste.idle_gap_misses,
                cache_waste.model_switch_misses,
                cache_waste.share_of_input_pct
            ),
            metric: format!(
                "{} 次冷启 · 占非缓存输入 {:.1}%",
                cache_waste.total_cold_misses, cache_waste.share_of_input_pct
            ),
            action_hint: Some("split_sessions".to_string()),
        });
    }

    if overview.high_water_tokens_pct >= HIGH_WATER_WARN_PCT {
        let should_hint_compact = config.compact.as_ref().is_none_or(|c| {
            c.current_tokens
                .is_none_or(|cur| cur > c.recommended_balanced)
        });
        out.push(DeterministicFinding {
            id: "high_water_tail".to_string(),
            severity: "medium".to_string(),
            category: "context".to_string(),
            title: "高水位上下文（>=150K）拖尾请求占比较高".to_string(),
            detail: format!(
                "有 {} 次请求在 >=150K 上下文高位循环，占总 tokens 的 {:.1}%。",
                overview.high_water_requests, overview.high_water_tokens_pct
            ),
            metric: format!("{:.1}% tokens · {} 次请求", overview.high_water_tokens_pct, overview.high_water_requests),
            action_hint: if should_hint_compact {
                Some("tune_compact".to_string())
            } else {
                None
            },
        });
    }

    if let Some(top_read) = repeated_reads.first() {
        let effective_limit = match (
            config.context_mode_max_read_bytes,
            config.context_mode_source_max_bytes,
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let low_limit = effective_limit.is_some_and(|b| b > 0 && b <= SMALL_CONTEXT_MODE_BYTES);
        let small_slice = top_read
            .avg_line_span
            .is_some_and(|s| s <= SMALL_SLICE_LINE_THRESHOLD)
            && low_limit;
        if top_read.read_count >= REPEATED_READ_WARN_COUNT || small_slice {
            let slice_note = match (
                config.context_mode_max_read_bytes,
                config.context_mode_source_max_bytes,
            ) {
                (Some(m), Some(s)) if s != m => {
                    format!("；当前 context-mode maxReadBytes = {m} B / sourceMaxBytes = {s} B")
                }
                (Some(m), _) => format!("；当前 context-mode maxReadBytes = {m} B"),
                (None, Some(s)) => format!("；当前 context-mode sourceMaxBytes = {s} B"),
                (None, None) => String::new(),
            };
            let span_note = top_read
                .avg_line_span
                .map(|s| format!("，均次跨度 {s} 行"))
                .unwrap_or_default();
            let recent_cfg_note = config
                .context_mode_updated_ts
                .filter(|&ts| {
                    now_ts.saturating_sub(ts) < RECENT_CONFIG_CHANGE_SECS
                        && scope.earliest_request_ts.is_none_or(|first| first < ts)
                })
                .map(|_| "（配置 24h 内刚更新，历史读盘可能受旧阈值影响）")
                .unwrap_or("");
            let role_split_note = if top_read.root_reads > 0 || top_read.subagent_reads > 0 {
                format!(
                    "，主会话 {} 次 / {} 个子代理 {} 次",
                    top_read.root_reads, top_read.distinct_subagents, top_read.subagent_reads
                )
            } else {
                String::new()
            };
            out.push(DeterministicFinding {
                id: "repeated_file_reads".to_string(),
                severity: "medium".to_string(),
                category: "tools".to_string(),
                title: "存在高频重复读盘或小块切片读盘".to_string(),
                detail: format!(
                    "{} 被重复读取 {} 次（跨 {} 个会话{}{}）{}{}。",
                    top_read.path,
                    top_read.read_count,
                    top_read.distinct_conversations,
                    role_split_note,
                    span_note,
                    slice_note,
                    recent_cfg_note
                ),
                metric: format!("最高单文件 {} 次读取", top_read.read_count),
                action_hint: if low_limit {
                    Some("raise_read_limit".to_string())
                } else {
                    None
                },
            });
        }
    }

    let serial_subs: Vec<&SubagentHotspot> = top_subagents
        .iter()
        .filter(|s| {
            s.requests >= SERIAL_SUBAGENT_MIN_REQUESTS
                && s.single_tool_turns * 2 >= s.requests
                && s.avg_tools_per_turn < SERIAL_SUBAGENT_MAX_AVG_TOOLS
        })
        .collect();
    if let Some(worst) = serial_subs.first() {
        out.push(DeterministicFinding {
            id: "serial_subagent_chatter".to_string(),
            severity: "high".to_string(),
            category: "workflow".to_string(),
            title: "子代理存在高频单工具串行调用，大上下文反复重放".to_string(),
            detail: format!(
                "检测到 {} 个热点子代理呈串行挤牙膏模式；最重子代理 {}（{}）共 {} 轮，其中 {} 轮仅调用 1 个工具（均次 {:.2} 工具/轮），建议批量并行调用并控制轮次。",
                serial_subs.len(),
                worst.conversation_id,
                worst.model_variant,
                worst.requests,
                worst.single_tool_turns,
                worst.avg_tools_per_turn
            ),
            metric: format!(
                "{} 个串行子代理 · 最高 {} 轮（{} 轮单工具）",
                serial_subs.len(),
                worst.requests,
                worst.single_tool_turns
            ),
            action_hint: None,
        });
    }

    if let Some(comp) = &config.compact {
        if let Some(cur) = comp.current_tokens {
            let diff = cur.abs_diff(comp.recommended_balanced);
            if diff >= COMPACT_DRIFT_TOKENS {
                out.push(DeterministicFinding {
                    id: "compact_threshold_drift".to_string(),
                    severity: "medium".to_string(),
                    category: "compact".to_string(),
                    title: "自动压缩阈值与实测最优均衡值偏差较大".to_string(),
                    detail: format!(
                        "当前配置 {}K，基于历史曲线模拟的均衡建议值为 {}K。",
                        cur / 1000,
                        comp.recommended_balanced / 1000
                    ),
                    metric: format!("{}K → {}K", cur / 1000, comp.recommended_balanced / 1000),
                    action_hint: Some("apply_compact_balanced".to_string()),
                });
            }
        }
    }

    if config.rules.est_tokens >= RULES_LARGE_TOKEN_THRESHOLD {
        out.push(DeterministicFinding {
            id: "large_rules_file".to_string(),
            severity: "low".to_string(),
            category: "rules".to_string(),
            title: "全局 GEMINI.md 规则体量较大".to_string(),
            detail: format!(
                "当前 GEMINI.md 约 {} tokens（{} 字节），会在每个主/子代理首轮注入，建议将低频场景规则拆为按需加载的 Skill。",
                config.rules.est_tokens, config.rules.bytes
            ),
            metric: format!("~{} tokens", config.rules.est_tokens),
            action_hint: Some("slim_rules".to_string()),
        });
    }

    out
}

fn extract_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = raw.find(&needle)?;
    let rest = &raw[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let quoted = after_colon.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in quoted.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(unwrap_inner_json_string(out));
        } else {
            out.push(ch);
        }
    }
    if !out.is_empty() {
        Some(unwrap_inner_json_string(out))
    } else {
        None
    }
}

fn unwrap_inner_json_string(s: String) -> String {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        if let Ok(inner) = serde_json::from_str::<String>(&s) {
            return inner;
        }
        return s[1..s.len() - 1].to_string();
    }
    s
}

fn extract_json_u64_field(raw: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\"");
    let idx = raw.find(&needle)?;
    let rest = &raw[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let num_start = after_colon.strip_prefix('"').unwrap_or(after_colon);
    let digits: String = num_start
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn percentile_u64(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_stats_db;
    use std::path::PathBuf;

    fn temp_cfg(tag: &str) -> (PathBuf, ConfigPaths) {
        let dir = std::env::temp_dir().join(format!(
            "agy-advisor-test-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let app = crate::paths::AppPaths {
            cli_dir: dir.clone(),
            brain_dir: dir.join("brain"),
            conversations_dir: dir.join("conversations"),
            summaries_db: dir.join("summaries.db"),
            stats_db: dir.join("stats.db"),
            telemetry_log: dir.join("telemetry.jsonl"),
            pricing_custom: dir.join("pricing.json"),
            pricing_cache: dir.join("pricing_cache.json"),
            accounts_vault: dir.join("vault.json"),
            warmup_config: dir.join("warmup.json"),
            active_cache: dir.join("active.json"),
            agy_token_unified: dir.join("token_unified"),
            agy_token_legacy: dir.join("token_legacy"),
            statusline_config: dir.join("statusline.json"),
            agy_settings: dir.join("settings.json"),
            last_statusline: dir.join("last_statusline.json"),
            service_env: dir.join("service.env"),
            server_state: dir.join("server.json"),
        };
        let cfg = ConfigPaths::from_app(&app);
        (dir, cfg)
    }

    #[test]
    fn empty_db_produces_valid_digest_without_panic() {
        let (dir, cfg) = temp_cfg("empty");
        let conn = open_stats_db(&dir.join("stats.db")).unwrap();
        let digest = build_advisor_digest(
            &conn,
            &cfg,
            &AdvisorDigestRequest {
                conversation_id: None,
                days: Some(0),
            },
        )
        .unwrap();
        assert_eq!(digest.scope.days, MIN_GLOBAL_DAYS);
        assert_eq!(digest.overview.requests, 0);
        assert!(digest.budget.serialized_bytes <= GLOBAL_DIGEST_MAX_BYTES);
        assert!(!digest.budget.truncated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn budget_enforcer_caps_oversized_digest_and_sets_truncated_flag() {
        let mut digest = AdvisorDigest {
            generated_at: 1_700_000_000,
            scope: AdvisorScope {
                kind: AdvisorScopeKind::Global,
                days: 14,
                root_conversation_id: None,
                title: None,
                project_name: None,
                earliest_request_ts: None,
            },
            overview: OverviewMetrics::default(),
            variant_efficiency: Vec::new(),
            session_trees: (0..20)
                .map(|i| SessionTreeHotspot {
                    root_conversation_id: format!("conv-{i:04}"),
                    title: "A very long session title for budget testing".repeat(2),
                    project_name: "demo".to_string(),
                    subagent_count: 5,
                    requests: 100,
                    root_tokens: 500_000,
                    subagent_tokens: 1_500_000,
                    output_tokens: 50_000,
                    total_tokens: 2_000_000,
                    cache_hit_rate_pct: 90.0,
                })
                .collect(),
            phase_blocks: Vec::new(),
            top_subagents: Vec::new(),
            cache_waste: CacheWasteSummary::default(),
            mcp_utilization: Vec::new(),
            repeated_reads: (0..30)
                .map(|i| RepeatedReadHotspot {
                    path: format!("~/dev/project/src/module_{i}/very_long_file_name.rs"),
                    read_count: 20 + i,
                    distinct_conversations: 4,
                    avg_line_span: Some(120),
                    root_reads: 2,
                    subagent_reads: 18 + i,
                    distinct_subagents: 3,
                })
                .collect(),
            tool_errors: Vec::new(),
            config: ConfigFootprint::default(),
            findings: Vec::new(),
            budget: Default::default(),
        };

        enforce_digest_budget(&mut digest, 2_400);
        assert!(digest.budget.truncated);
        assert!(digest.budget.omitted_items > 0);
        assert!(digest.budget.serialized_bytes <= 2_400);
        assert!(digest.budget.est_tokens <= 600);
    }

    #[test]
    fn redacts_home_path_and_emails() {
        let raw = "User alice@example.com edited /home/alice/dev/app/main.rs";
        let out = redact_text(raw, Some("/home/alice"));
        assert!(!out.contains("alice@example.com"));
        assert!(!out.contains("/home/alice"));
        assert!(out.contains("[redacted-email]"));
        assert!(out.contains("~/dev/app/main.rs"));
    }

    #[test]
    fn builds_global_and_session_tree_digests_with_idle_mcp_and_cache_waste() {
        let (dir, cfg) = temp_cfg("e2e");
        let conn = open_stats_db(&dir.join("stats.db")).unwrap();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let t0 = now - 20_000;

        conn.execute(
            "INSERT INTO sessions (conversation_id, title, project_name, agent_name, parent_conversation_id, root_conversation_id, nesting_depth)
             VALUES ('root-1', 'Audit user@corp.com repo', 'demo', '', '', 'root-1', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (conversation_id, title, project_name, agent_name, parent_conversation_id, root_conversation_id, nesting_depth)
             VALUES ('sub-1', 'Wave 1', 'demo', 'research', 'root-1', 'root-1', 1)",
            [],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('root-1', 1, ?1, 'gemini-neon', 'gemini', 'xhigh', 20000, 80000, 5000, 105000, 1)",
            params![t0],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('root-1', 2, ?1, 'gemini-neon', 'gemini', 'xhigh', 95000, 5000, 4000, 104000, 1)",
            params![t0 + 16_000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('sub-1', 1, ?1, 'gemini-neon', 'gemini', 'xhigh', 15000, 60000, 12000, 87000, 1)",
            params![t0 + 100],
        )
        .unwrap();

        for idx in 0..4 {
            conn.execute(
                "INSERT INTO request_tools (conversation_id, step_index, tool_idx, created_ts, tool_name, args_preview, is_error)
                 VALUES ('sub-1', 1, ?1, ?2, 'read_file', '{\"Path\":\"/tmp/big.rs\",\"StartLine\":1,\"EndLine\":100}', 0)",
                params![idx, t0 + 100],
            )
            .unwrap();
        }

        let global = build_advisor_digest(
            &conn,
            &cfg,
            &AdvisorDigestRequest {
                conversation_id: None,
                days: Some(14),
            },
        )
        .unwrap();
        assert_eq!(global.scope.kind, AdvisorScopeKind::Global);
        assert_eq!(global.overview.root_sessions, 1);
        assert_eq!(global.overview.subagent_sessions, 1);
        assert_eq!(global.cache_waste.overnight_resume_misses, 1);
        assert_eq!(global.session_trees.len(), 1);
        assert!(!global.session_trees[0].title.contains("user@corp.com"));
        assert_eq!(global.repeated_reads.len(), 1);
        assert_eq!(global.repeated_reads[0].avg_line_span, Some(100));
        assert_eq!(global.repeated_reads[0].root_reads, 0);
        assert_eq!(global.repeated_reads[0].subagent_reads, 4);
        assert_eq!(global.repeated_reads[0].distinct_subagents, 1);
        assert_eq!(global.scope.earliest_request_ts, Some(t0));
        assert!(global.budget.serialized_bytes <= GLOBAL_DIGEST_MAX_BYTES);

        let tree = build_advisor_digest(
            &conn,
            &cfg,
            &AdvisorDigestRequest {
                conversation_id: Some("sub-1".to_string()),
                days: Some(14),
            },
        )
        .unwrap();
        assert_eq!(tree.scope.kind, AdvisorScopeKind::SessionTree);
        assert_eq!(tree.scope.root_conversation_id.as_deref(), Some("root-1"));
        assert_eq!(tree.scope.earliest_request_ts, Some(t0));
        assert!(!tree.phase_blocks.is_empty());
        assert_eq!(tree.top_subagents.len(), 1);
        assert_eq!(tree.top_subagents[0].avg_tools_per_turn, 4.0);
        assert_eq!(tree.top_subagents[0].single_tool_turns, 0);
        assert!(tree.budget.serialized_bytes <= SESSION_DIGEST_MAX_BYTES);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_double_quoted_args_plugin_mcp_and_model_variant_fallback() {
        let preview = r#"{"Arguments":"{\"queries\":[\"x\"]}","ServerName":"\"context-mode_ctx\"","ToolName":"\"ctx_search\""}"#;
        assert_eq!(
            extract_json_string_field(preview, "ServerName").as_deref(),
            Some("context-mode_ctx")
        );
        let known = vec!["ctx".to_string(), "rea".to_string()];
        assert_eq!(
            extract_mcp_server("call_mcp_tool", preview, &known).as_deref(),
            Some("ctx")
        );
        assert_eq!(
            extract_mcp_server("mcp__context-mode_ctx__ctx_search", "{}", &known).as_deref(),
            Some("ctx")
        );

        let read_preview =
            r#"{"EndLine":"1030","Path":"\"/home/alice/dev/app.rs\"","StartLine":"875"}"#;
        assert_eq!(
            extract_json_string_field(read_preview, "Path").as_deref(),
            Some("/home/alice/dev/app.rs")
        );
        assert_eq!(extract_json_u64_field(read_preview, "StartLine"), Some(875));
        assert_eq!(extract_json_u64_field(read_preview, "EndLine"), Some(1030));

        assert_eq!(
            resolve_model_variant("gemini-4-neon-xhigh", "gemini-4-neon", ""),
            "xhigh"
        );
        assert_eq!(
            resolve_model_variant("gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen", ""),
            "high"
        );
        assert_eq!(
            resolve_model_variant("claude-sonnet-5-5-medium", "claude-sonnet-5-5", ""),
            "medium"
        );
        assert_eq!(
            resolve_model_variant("gemini-4-neon-medium", "gemini-4-neon", "low"),
            "low"
        );
    }

    #[test]
    fn empty_model_variant_column_falls_back_to_model_suffix_for_efficiency_and_cache_waste() {
        let (dir, cfg) = temp_cfg("variant-fallback");
        let conn = open_stats_db(&dir.join("stats.db")).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let t0 = now - 600;

        conn.execute(
            "INSERT INTO sessions (conversation_id, title, project_name, agent_name, parent_conversation_id, root_conversation_id, nesting_depth)
             VALUES ('c1', 'Variant test', 'demo', '', '', 'c1', 0)",
            [],
        )
        .unwrap();

        for i in 0..6 {
            conn.execute(
                "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
                 VALUES ('c1', ?1, ?2, 'gemini-4-neon-xhigh', 'gemini-4-neon', '', 20000, 100000, 8000, 128000, 1)",
                params![i + 1, t0 + i * 10],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('c1', 7, ?1, 'gemini-4-neon-medium', 'gemini-4-neon', '', 110000, 5000, 2000, 117000, 1)",
            params![t0 + 70],
        )
        .unwrap();

        let digest = build_advisor_digest(
            &conn,
            &cfg,
            &AdvisorDigestRequest {
                conversation_id: None,
                days: Some(14),
            },
        )
        .unwrap();

        assert!(digest
            .variant_efficiency
            .iter()
            .any(|v| v.model_family == "gemini-4-neon" && v.model_variant == "xhigh" && v.requests == 6));
        assert!(digest
            .variant_efficiency
            .iter()
            .any(|v| v.model_family == "gemini-4-neon" && v.model_variant == "medium" && v.requests == 1));
        assert_eq!(digest.cache_waste.model_switch_misses, 1);
        assert!(digest.findings.iter().any(|f| f.id == "xhigh_effort_dominance"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tracks_subagent_recent_7d_cache_priority_short_gap_and_editable_skills() {
        let (dir, mut cfg) = temp_cfg("deep-audit");
        cfg.user_skills_dir = dir.join("user_skills");
        cfg.config_skills_dir = dir.join("config_skills");
        cfg.builtin_skills_dir = dir.join("builtin_skills");
        fs::create_dir_all(cfg.user_skills_dir.join("my-skill")).unwrap();
        fs::create_dir_all(cfg.config_skills_dir.join("my-skill")).unwrap();
        fs::create_dir_all(cfg.builtin_skills_dir.join("sys-skill")).unwrap();
        fs::write(
            cfg.user_skills_dir.join("my-skill").join("SKILL.md"),
            "---\nname: my-skill\ndescription: Editable user skill description.\n---\nBody\n",
        )
        .unwrap();
        fs::write(
            cfg.config_skills_dir.join("my-skill").join("SKILL.md"),
            "---\nname: my-skill\ndescription: Duplicate readonly skill copy.\n---\nBody\n",
        )
        .unwrap();
        fs::write(
            cfg.builtin_skills_dir.join("sys-skill").join("SKILL.md"),
            "---\nname: sys-skill\ndescription: Builtin readonly skill with a very long description that should never be listed in top_skills for user edits.\n---\nBody\n",
        )
        .unwrap();

        let conn = open_stats_db(&dir.join("stats.db")).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let old_ts = now - 10 * SECONDS_PER_DAY;
        let recent_ts = now - 1_200;

        conn.execute(
            "INSERT INTO sessions (conversation_id, title, project_name, agent_name, parent_conversation_id, root_conversation_id, nesting_depth)
             VALUES ('root-a', 'Main', 'demo', '', '', 'root-a', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (conversation_id, title, project_name, agent_name, parent_conversation_id, root_conversation_id, nesting_depth)
             VALUES ('sub-a', 'Child', 'demo', 'research', 'root-a', 'root-a', 1)",
            [],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('root-a', 1, ?1, 'gemini-4-neon-xhigh', 'gemini-4-neon', '', 20000, 100000, 3000, 123000, 1)",
            params![old_ts],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('root-a', 2, ?1, 'gemini-4-neon-medium', 'gemini-4-neon', '', 110000, 0, 2000, 112000, 1)",
            params![old_ts + 600],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('root-a', 3, ?1, 'gemini-4-neon-medium', 'gemini-4-neon', '', 115000, 0, 2000, 117000, 1)",
            params![old_ts + 640],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('root-a', 4, ?1, 'gemini-4-neon-xhigh', 'gemini-4-neon', '', 118000, 0, 2000, 120000, 1)",
            params![old_ts + 670],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (conversation_id, step_index, created_ts, model, model_family, model_variant, input_tokens, cache_read_tokens, output_tokens, total_tokens, has_tokens)
             VALUES ('sub-a', 1, ?1, 'gemini-4-neon-xhigh', 'gemini-4-neon', '', 20000, 80000, 4000, 104000, 1)",
            params![recent_ts],
        )
        .unwrap();

        let digest = build_advisor_digest(
            &conn,
            &cfg,
            &AdvisorDigestRequest {
                conversation_id: None,
                days: Some(30),
            },
        )
        .unwrap();

        let xh = digest
            .variant_efficiency
            .iter()
            .find(|v| v.model_variant == "xhigh")
            .unwrap();
        assert_eq!(xh.requests, 3);
        assert_eq!(xh.subagent_requests, 1);
        assert_eq!(xh.recent_7d_requests, 1);

        assert_eq!(digest.cache_waste.idle_gap_misses, 1);
        assert_eq!(digest.cache_waste.model_switch_misses, 1);
        assert_eq!(digest.cache_waste.short_gap_misses, 1);
        assert_eq!(digest.cache_waste.short_gap_wasted_tokens, 115_000);
        assert_eq!(digest.cache_waste.total_cold_misses, 2);

        assert_eq!(digest.config.skills_count, 2);
        assert_eq!(digest.config.editable_skills_count, 1);
        assert_eq!(digest.config.top_skills.len(), 1);
        assert_eq!(digest.config.top_skills[0].name, "my-skill");
        assert!(digest.config.top_skills[0].editable);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn high_water_tail_suppresses_tune_compact_hint_when_at_or_below_balanced() {
        let overview = OverviewMetrics {
            high_water_requests: 50,
            high_water_tokens_pct: 60.0,
            ..OverviewMetrics::default()
        };
        let cfg_at_balanced = ConfigFootprint {
            compact: Some(CompactDigestSummary {
                current_tokens: Some(225_000),
                recommended_balanced: 225_000,
                active_strategy: Some("balanced".to_string()),
                auto_tune_enabled: true,
                last_applied_ts: None,
                quota_knee_tokens: Some(250_000),
                window_warning_count: 0,
                strategies: Vec::new(),
            }),
            ..ConfigFootprint::default()
        };
        let scope = AdvisorScope {
            kind: AdvisorScopeKind::Global,
            days: 14,
            root_conversation_id: None,
            title: None,
            project_name: None,
            earliest_request_ts: None,
        };
        let findings = build_deterministic_findings(
            1_700_000_000,
            &scope,
            &overview,
            &[],
            &[],
            &CacheWasteSummary::default(),
            &[],
            &[],
            &cfg_at_balanced,
        );
        let hw = findings.iter().find(|f| f.id == "high_water_tail").unwrap();
        assert_eq!(hw.action_hint, None);

        let cfg_above = ConfigFootprint {
            compact: Some(CompactDigestSummary {
                current_tokens: Some(300_000),
                recommended_balanced: 225_000,
                active_strategy: None,
                auto_tune_enabled: false,
                last_applied_ts: None,
                quota_knee_tokens: Some(250_000),
                window_warning_count: 0,
                strategies: Vec::new(),
            }),
            ..ConfigFootprint::default()
        };
        let findings_above = build_deterministic_findings(
            1_700_000_000,
            &scope,
            &overview,
            &[],
            &[],
            &CacheWasteSummary::default(),
            &[],
            &[],
            &cfg_above,
        );
        let hw_above = findings_above
            .iter()
            .find(|f| f.id == "high_water_tail")
            .unwrap();
        assert_eq!(hw_above.action_hint.as_deref(), Some("tune_compact"));
    }

    #[test]
    fn splits_root_vs_subagent_reads_suppresses_post_update_cfg_note_and_flags_serial_subagent() {
        let now_ts = 1_700_010_000;
        let cfg_updated_ts = now_ts - 3_600;
        let post_update_scope = AdvisorScope {
            kind: AdvisorScopeKind::SessionTree,
            days: 14,
            root_conversation_id: Some("root-1".to_string()),
            title: Some("Review".to_string()),
            project_name: Some("winkit".to_string()),
            earliest_request_ts: Some(cfg_updated_ts + 600),
        };
        let pre_update_scope = AdvisorScope {
            earliest_request_ts: Some(cfg_updated_ts - 600),
            ..post_update_scope.clone()
        };
        let reads = vec![RepeatedReadHotspot {
            path: "~/dev/winkit/runtime.rs".to_string(),
            read_count: 12,
            distinct_conversations: 4,
            avg_line_span: Some(170),
            root_reads: 6,
            subagent_reads: 6,
            distinct_subagents: 3,
        }];
        let subs = vec![SubagentHotspot {
            conversation_id: "d1cb8eca".to_string(),
            agent_name: "research".to_string(),
            model_variant: "gemini-4-neon-high".to_string(),
            requests: 24,
            input_tokens: 156_000,
            output_tokens: 45_000,
            total_tokens: 2_400_000,
            avg_tools_per_turn: 1.62,
            single_tool_turns: 19,
        }];
        let cfg = ConfigFootprint {
            context_mode_max_read_bytes: Some(65_536),
            context_mode_updated_ts: Some(cfg_updated_ts),
            ..ConfigFootprint::default()
        };

        let post_findings = build_deterministic_findings(
            now_ts,
            &post_update_scope,
            &OverviewMetrics::default(),
            &[],
            &subs,
            &CacheWasteSummary::default(),
            &[],
            &reads,
            &cfg,
        );
        let rr_post = post_findings
            .iter()
            .find(|f| f.id == "repeated_file_reads")
            .unwrap();
        assert!(!rr_post.detail.contains("24h 内刚更新"));
        assert!(rr_post.detail.contains("主会话 6 次 / 3 个子代理 6 次"));
        let serial = post_findings
            .iter()
            .find(|f| f.id == "serial_subagent_chatter")
            .unwrap();
        assert!(serial.detail.contains("d1cb8eca"));
        assert!(serial.detail.contains("19 轮仅调用 1 个工具"));

        let pre_findings = build_deterministic_findings(
            now_ts,
            &pre_update_scope,
            &OverviewMetrics::default(),
            &[],
            &[],
            &CacheWasteSummary::default(),
            &[],
            &reads,
            &cfg,
        );
        let rr_pre = pre_findings
            .iter()
            .find(|f| f.id == "repeated_file_reads")
            .unwrap();
        assert!(rr_pre.detail.contains("24h 内刚更新"));
    }
}
