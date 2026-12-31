use crate::advisor::{
    enforce_digest_budget, redact_text, truncate_chars, AdvisorDigest, AdvisorDigestRequest,
    AdvisorScope, AdvisorScopeKind, CacheMissSample, CacheWasteSummary, CompactDigestSummary,
    ConfigFootprint, DeterministicFinding, McpUtilizationRow, OverviewMetrics, RepeatedReadHotspot,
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
    let variant_efficiency = compute_variant_efficiency(&requests, overview.total_tokens);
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
            let subs = compute_top_subagents(root_id, &sessions_map, &requests);
            (Vec::new(), blocks, subs)
        }
    };

    let mcp_views = list_mcp(cfg).unwrap_or_default();
    let mcp_utilization = compute_mcp_utilization(&mcp_views, &tool_calls);
    let repeated_reads = compute_repeated_reads(&tool_calls, home_ref);
    let tool_errors = compute_tool_errors(&tool_calls);
    let config = build_config_footprint(conn, cfg, &mcp_utilization);

    let findings = build_deterministic_findings(
        &overview,
        &variant_efficiency,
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
        "SELECT conversation_id, step_index, created_ts, model_family, model_variant,
                input_tokens, cache_read_tokens, output_tokens, total_tokens
         FROM requests
         WHERE has_tokens = 1 AND created_ts >= ?1
         ORDER BY conversation_id ASC, created_ts ASC, step_index ASC",
    )?;
    let requests: Vec<RawRequest> = req_stmt
        .query_map(params![cutoff_ts], |r| {
            Ok(RawRequest {
                conversation_id: r.get(0)?,
                step_index: r.get(1)?,
                created_ts: r.get(2)?,
                model_family: r.get(3)?,
                model_variant: r.get(4)?,
                input_tokens: r.get::<_, i64>(5)?.max(0) as u64,
                cache_read_tokens: r.get::<_, i64>(6)?.max(0) as u64,
                output_tokens: r.get::<_, i64>(7)?.max(0) as u64,
                total_tokens: r.get::<_, i64>(8)?.max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut conv_ids: HashSet<String> = requests
        .iter()
        .map(|r| r.conversation_id.clone())
        .collect();
    let sessions_map = load_sessions_by_ids(conn, &mut conv_ids)?;

    let mut tool_stmt = conn.prepare(
        "SELECT conversation_id, tool_name, args_preview, is_error
         FROM request_tools
         WHERE created_ts >= ?1",
    )?;
    let tool_calls: Vec<RawToolCall> = tool_stmt
        .query_map(params![cutoff_ts], |r| {
            Ok(RawToolCall {
                conversation_id: r.get(0)?,
                tool_name: r.get(1)?,
                args_preview: r.get(2)?,
                is_error: r.get::<_, i64>(3)? != 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let scope = AdvisorScope {
        kind: AdvisorScopeKind::Global,
        days,
        root_conversation_id: None,
        title: None,
        project_name: None,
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
        "SELECT conversation_id, step_index, created_ts, model_family, model_variant,
                input_tokens, cache_read_tokens, output_tokens, total_tokens
         FROM requests
         WHERE has_tokens = 1 AND conversation_id IN ({placeholders})
         ORDER BY created_ts ASC, conversation_id ASC, step_index ASC"
    );
    let mut req_stmt = conn.prepare(&req_sql)?;
    let requests: Vec<RawRequest> = req_stmt
        .query_map(rusqlite::params_from_iter(tree_ids.iter()), |r| {
            Ok(RawRequest {
                conversation_id: r.get(0)?,
                step_index: r.get(1)?,
                created_ts: r.get(2)?,
                model_family: r.get(3)?,
                model_variant: r.get(4)?,
                input_tokens: r.get::<_, i64>(5)?.max(0) as u64,
                cache_read_tokens: r.get::<_, i64>(6)?.max(0) as u64,
                output_tokens: r.get::<_, i64>(7)?.max(0) as u64,
                total_tokens: r.get::<_, i64>(8)?.max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let tool_sql = format!(
        "SELECT conversation_id, tool_name, args_preview, is_error
         FROM request_tools
         WHERE conversation_id IN ({placeholders})"
    );
    let mut tool_stmt = conn.prepare(&tool_sql)?;
    let tool_calls: Vec<RawToolCall> = tool_stmt
        .query_map(rusqlite::params_from_iter(tree_ids.iter()), |r| {
            Ok(RawToolCall {
                conversation_id: r.get(0)?,
                tool_name: r.get(1)?,
                args_preview: r.get(2)?,
                is_error: r.get::<_, i64>(3)? != 0,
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

    let scope = AdvisorScope {
        kind: AdvisorScopeKind::SessionTree,
        days,
        root_conversation_id: Some(root_id),
        title,
        project_name,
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
    requests: &[RawRequest],
    grand_total: u64,
) -> Vec<VariantEfficiencyRow> {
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
            } else if switched {
                summary.model_switch_misses += 1;
                "model_switch"
            } else if gap >= IDLE_GAP_SECS {
                summary.idle_gap_misses += 1;
                "idle_gap"
            } else {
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

    let mut rows: Vec<SubagentHotspot> = map
        .into_iter()
        .map(|(cid, (agent, mv, reqs, inp, out, tot))| SubagentHotspot {
            conversation_id: cid.chars().take(8).collect(),
            agent_name: agent,
            model_variant: mv,
            requests: reqs,
            input_tokens: inp,
            output_tokens: out,
            total_tokens: tot,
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

fn extract_mcp_server(tool_name: &str, args_preview: &str, known_names: &[String]) -> Option<String> {
    if tool_name == "call_mcp_tool" {
        if let Some(srv) = extract_json_string_field(args_preview, "ServerName")
            .or_else(|| extract_json_string_field(args_preview, "server_name"))
        {
            return Some(srv);
        }
    }
    if let Some(rest) = tool_name.strip_prefix("mcp__") {
        if let Some((srv, _)) = rest.split_once("__") {
            return Some(srv.to_string());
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

fn compute_repeated_reads(
    tool_calls: &[RawToolCall],
    home: Option<&str>,
) -> Vec<RepeatedReadHotspot> {
    struct Acc {
        count: u64,
        convs: HashSet<String>,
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
            span_sum: 0,
            span_count: 0,
        });
        acc.count += 1;
        acc.convs.insert(tc.conversation_id.clone());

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

    let skills = list_skills(cfg);
    let skills_count = skills.len();
    let skills_desc_tokens_total: usize = skills.iter().map(|s| s.desc_tokens).sum();
    let mut top_skills: Vec<SkillFootprintRow> = skills
        .into_iter()
        .map(|s| SkillFootprintRow {
            name: s.name,
            bytes: s.bytes,
            desc_tokens: s.desc_tokens,
        })
        .collect();
    top_skills.sort_by_key(|s| (Reverse(s.desc_tokens), Reverse(s.bytes)));
    top_skills.truncate(TOP_SKILLS);

    let plugins_count = list_plugins(cfg).len();
    let context_mode_max_read_bytes = read_context_mode_max_read_bytes();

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
        CompactDigestSummary {
            current_tokens,
            recommended_balanced: balanced,
            active_strategy,
            auto_tune_enabled: c.auto_tune.enabled,
            quota_knee_tokens: c.quota_knee_tokens,
            window_warning_count: usize::from(c.window_warning.is_some()),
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
        top_skills,
        plugins_count,
        context_mode_max_read_bytes,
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

fn read_context_mode_max_read_bytes() -> Option<u64> {
    let path = crate::paths::resolve_home_dir()?
        .join(".context-mode")
        .join("context-mode.json");
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("maxReadBytes").and_then(Value::as_u64)
}

fn build_deterministic_findings(
    overview: &OverviewMetrics,
    variants: &[VariantEfficiencyRow],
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
            out.push(DeterministicFinding {
                id: "xhigh_effort_dominance".to_string(),
                severity: "high".to_string(),
                category: "model".to_string(),
                title: "XHigh 推理档位占比偏高，隐藏思考放大配额消耗".to_string(),
                detail: format!(
                    "{} xhigh 占总消耗 {:.1}%{}；日常扫描/子代理建议降至 medium。",
                    xh.model_family, xh.share_pct, ratio_note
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
            action_hint: Some("tune_compact".to_string()),
        });
    }

    if let Some(top_read) = repeated_reads.first() {
        let small_slice = top_read
            .avg_line_span
            .is_some_and(|s| s <= SMALL_SLICE_LINE_THRESHOLD)
            && config
                .context_mode_max_read_bytes
                .is_some_and(|b| b <= SMALL_CONTEXT_MODE_BYTES);
        if top_read.read_count >= REPEATED_READ_WARN_COUNT || small_slice {
            let slice_note = config
                .context_mode_max_read_bytes
                .map(|b| format!("；当前 context-mode maxReadBytes = {} B", b))
                .unwrap_or_default();
            out.push(DeterministicFinding {
                id: "repeated_file_reads".to_string(),
                severity: "medium".to_string(),
                category: "tools".to_string(),
                title: "存在高频重复读盘或小块切片读盘".to_string(),
                detail: format!(
                    "{} 被重复读取 {} 次（跨 {} 个会话）{}。",
                    top_read.path,
                    top_read.read_count,
                    top_read.distinct_conversations,
                    slice_note
                ),
                metric: format!("最高单文件 {} 次读取", top_read.read_count),
                action_hint: Some("raise_read_limit".to_string()),
            });
        }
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
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    if !out.is_empty() {
        Some(out)
    } else {
        None
    }
}

fn extract_json_u64_field(raw: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\"");
    let idx = raw.find(&needle)?;
    let rest = &raw[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let digits: String = after_colon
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
        assert!(!tree.phase_blocks.is_empty());
        assert_eq!(tree.top_subagents.len(), 1);
        assert!(tree.budget.serialized_bytes <= SESSION_DIGEST_MAX_BYTES);

        let _ = fs::remove_dir_all(&dir);
    }
}
