pub mod digest;
pub mod runner;

pub use digest::build_advisor_digest;
pub use runner::{
    detect_agy_binary, get_cached_report, now_epoch_secs, report_cache_path, run_agy_one_shot,
    save_cached_report, validate_effort, validate_model, AdvisorAnalyzeRequest, AdvisorReport,
    AdvisorRuntime, AdvisorRuntimeStatus,
};

use serde::{Deserialize, Serialize};

pub const DEFAULT_GLOBAL_DAYS: i64 = 14;
pub const MIN_GLOBAL_DAYS: i64 = 1;
pub const MAX_GLOBAL_DAYS: i64 = 90;

pub const GLOBAL_DIGEST_MAX_BYTES: usize = 12_288;
pub const SESSION_DIGEST_MAX_BYTES: usize = 12_288;

const CHARS_PER_TOKEN_EST: usize = 4;

#[derive(Debug, Clone, Deserialize)]
pub struct AdvisorDigestRequest {
    pub conversation_id: Option<String>,
    pub days: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdvisorScopeKind {
    Global,
    SessionTree,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorScope {
    pub kind: AdvisorScopeKind,
    pub days: i64,
    pub root_conversation_id: Option<String>,
    pub title: Option<String>,
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_request_ts: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OverviewMetrics {
    pub root_sessions: u64,
    pub subagent_sessions: u64,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
    pub high_water_requests: u64,
    pub high_water_tokens_pct: f64,
    pub first_turn_prefix_median: u64,
    pub first_turn_prefix_p90: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariantEfficiencyRow {
    pub model_family: String,
    pub model_variant: String,
    pub requests: u64,
    #[serde(default)]
    pub subagent_requests: u64,
    #[serde(default)]
    pub recent_7d_requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub avg_output_tokens: u64,
    pub total_tokens: u64,
    pub share_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTreeHotspot {
    pub root_conversation_id: String,
    pub title: String,
    pub project_name: String,
    pub subagent_count: u64,
    pub requests: u64,
    pub root_tokens: u64,
    pub subagent_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPhaseBlock {
    pub label: String,
    pub role: String,
    pub model_variant: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub quota_5h_drop_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentHotspot {
    pub conversation_id: String,
    pub agent_name: String,
    pub model_variant: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub avg_tools_per_turn: f64,
    #[serde(default)]
    pub single_tool_turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheMissSample {
    pub conversation_id: String,
    pub step_index: i64,
    pub reason: String,
    pub gap_secs: i64,
    pub input_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CacheWasteSummary {
    pub total_cold_misses: u64,
    pub idle_gap_misses: u64,
    pub overnight_resume_misses: u64,
    pub model_switch_misses: u64,
    #[serde(default)]
    pub short_gap_misses: u64,
    #[serde(default)]
    pub short_gap_wasted_tokens: u64,
    pub wasted_input_tokens: u64,
    pub share_of_input_pct: f64,
    pub top_samples: Vec<CacheMissSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpUtilizationRow {
    pub name: String,
    pub enabled: bool,
    pub tool_count: usize,
    pub call_count: u64,
    pub error_count: u64,
    pub idle_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepeatedReadHotspot {
    pub path: String,
    pub read_count: u64,
    pub distinct_conversations: u64,
    pub avg_line_span: Option<u64>,
    #[serde(default)]
    pub root_reads: u64,
    #[serde(default)]
    pub subagent_reads: u64,
    #[serde(default)]
    pub distinct_subagents: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolErrorHotspot {
    pub tool_name: String,
    pub total_calls: u64,
    pub error_count: u64,
    pub error_rate_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulesOutlineSection {
    pub heading: String,
    pub bytes: usize,
    pub est_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RulesFootprint {
    pub exists: bool,
    pub bytes: usize,
    pub est_tokens: usize,
    pub sections: Vec<RulesOutlineSection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillFootprintRow {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default)]
    pub editable: bool,
    pub bytes: usize,
    pub desc_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactStrategyDigest {
    pub id: String,
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_quota_delta_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_compactions_30d: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_affected_sessions_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactDigestSummary {
    pub current_tokens: Option<u64>,
    pub recommended_balanced: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_strategy: Option<String>,
    pub auto_tune_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_applied_ts: Option<i64>,
    pub quota_knee_tokens: Option<u64>,
    pub window_warning_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strategies: Vec<CompactStrategyDigest>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConfigFootprint {
    pub rules: RulesFootprint,
    pub enabled_mcp_count: usize,
    pub idle_mcp_count: usize,
    pub enabled_mcp_tool_count: usize,
    pub idle_mcp_tool_count: usize,
    pub skills_count: usize,
    pub skills_desc_tokens_total: usize,
    #[serde(default)]
    pub editable_skills_count: usize,
    #[serde(default)]
    pub editable_skills_desc_tokens: usize,
    pub top_skills: Vec<SkillFootprintRow>,
    pub plugins_count: usize,
    pub context_mode_max_read_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode_source_max_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode_updated_ts: Option<i64>,
    pub compact: Option<CompactDigestSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeterministicFinding {
    pub id: String,
    pub severity: String,
    pub category: String,
    pub title: String,
    pub detail: String,
    pub metric: String,
    pub action_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DigestBudgetMeta {
    pub serialized_bytes: usize,
    pub max_bytes: usize,
    pub est_tokens: usize,
    pub truncated: bool,
    pub omitted_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorDigest {
    pub generated_at: i64,
    pub scope: AdvisorScope,
    pub overview: OverviewMetrics,
    pub variant_efficiency: Vec<VariantEfficiencyRow>,
    pub session_trees: Vec<SessionTreeHotspot>,
    pub phase_blocks: Vec<SessionPhaseBlock>,
    pub top_subagents: Vec<SubagentHotspot>,
    pub cache_waste: CacheWasteSummary,
    pub mcp_utilization: Vec<McpUtilizationRow>,
    pub repeated_reads: Vec<RepeatedReadHotspot>,
    pub tool_errors: Vec<ToolErrorHotspot>,
    pub config: ConfigFootprint,
    pub findings: Vec<DeterministicFinding>,
    pub budget: DigestBudgetMeta,
}

pub fn truncate_chars(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        return raw.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = raw.chars().take(keep).collect();
    out.push('…');
    out
}

pub fn redact_text(raw: &str, home_dir: Option<&str>) -> String {
    let mut s = raw.to_string();
    if let Some(home) = home_dir {
        if !home.is_empty() && s.contains(home) {
            s = s.replace(home, "~");
        }
    }
    redact_emails(&s)
}

fn redact_emails(input: &str) -> String {
    if !input.contains('@') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut token = String::new();
    let flush = |tok: &mut String, dst: &mut String| {
        if tok.is_empty() {
            return;
        }
        if looks_like_email(tok) {
            dst.push_str("[redacted-email]");
        } else {
            dst.push_str(tok);
        }
        tok.clear();
    };
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '%' | '+' | '-' | '@') {
            token.push(ch);
        } else {
            flush(&mut token, &mut out);
            out.push(ch);
        }
    }
    flush(&mut token, &mut out);
    out
}

fn looks_like_email(tok: &str) -> bool {
    let Some((local, domain)) = tok.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

pub fn enforce_digest_budget(digest: &mut AdvisorDigest, max_bytes: usize) {
    let mut omitted = 0usize;
    let mut truncated = false;

    digest.budget = DigestBudgetMeta {
        serialized_bytes: 0,
        max_bytes,
        est_tokens: 0,
        truncated: false,
        omitted_items: 0,
    };

    loop {
        let size = serde_json::to_vec(digest).map(|v| v.len()).unwrap_or(0);
        if size <= max_bytes {
            digest.budget.serialized_bytes = size;
            digest.budget.est_tokens = size.div_ceil(CHARS_PER_TOKEN_EST);
            digest.budget.truncated = truncated;
            digest.budget.omitted_items = omitted;
            let final_size = serde_json::to_vec(digest).map(|v| v.len()).unwrap_or(size);
            digest.budget.serialized_bytes = final_size;
            digest.budget.est_tokens = final_size.div_ceil(CHARS_PER_TOKEN_EST);
            return;
        }

        if trim_one_low_priority_item(digest) {
            truncated = true;
            omitted += 1;
        } else {
            digest.budget.serialized_bytes = size;
            digest.budget.est_tokens = size.div_ceil(CHARS_PER_TOKEN_EST);
            digest.budget.truncated = true;
            digest.budget.omitted_items = omitted;
            return;
        }
    }
}

fn trim_one_low_priority_item(d: &mut AdvisorDigest) -> bool {
    if d.repeated_reads.len() > 2 {
        d.repeated_reads.pop();
        return true;
    }
    if d.tool_errors.len() > 2 {
        d.tool_errors.pop();
        return true;
    }
    if d.config.top_skills.len() > 2 {
        d.config.top_skills.pop();
        return true;
    }
    if d.config.rules.sections.len() > 3 {
        d.config.rules.sections.pop();
        return true;
    }
    if d.cache_waste.top_samples.len() > 1 {
        d.cache_waste.top_samples.pop();
        return true;
    }
    if d.top_subagents.len() > 2 {
        d.top_subagents.pop();
        return true;
    }
    if d.session_trees.len() > 2 {
        d.session_trees.pop();
        return true;
    }
    if d.phase_blocks.len() > 4 {
        d.phase_blocks.pop();
        return true;
    }
    if d.mcp_utilization.len() > 6 {
        d.mcp_utilization.pop();
        return true;
    }
    if d.findings.len() > 4 {
        d.findings.pop();
        return true;
    }
    false
}
