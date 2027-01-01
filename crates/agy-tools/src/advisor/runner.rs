use crate::advisor::{AdvisorDigest, AdvisorScope};
use crate::fs_atomic::{read_to_string_bounded, write_atomic_private};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

pub const MAX_CACHED_REPORTS: usize = 12;
const REPORT_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024;
const PRINT_TIMEOUT_ARG: &str = "180s";
const HARD_TIMEOUT_SECS: u64 = 185;
const ALLOWED_EFFORTS: &[&str] = &["low", "medium", "high"];

#[derive(Debug, Clone, Deserialize)]
pub struct AdvisorAnalyzeRequest {
    pub conversation_id: Option<String>,
    pub days: Option<i64>,
    pub effort: Option<String>,
    pub model: Option<String>,
    pub authorized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorRootCause {
    pub title: String,
    pub severity: String,
    pub impact: String,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorRecommendation {
    pub title: String,
    pub priority: u8,
    pub category: String,
    pub expected_gain: String,
    pub detail: String,
    pub action_type: String,
    pub action_target: Option<String>,
    pub copy_prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorAiResult {
    pub headline: String,
    pub estimated_savings_pct: String,
    pub root_causes: Vec<AdvisorRootCause>,
    pub recommendations: Vec<AdvisorRecommendation>,
    pub markdown_report: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorReport {
    pub id: String,
    pub created_at: i64,
    pub duration_ms: u64,
    pub effort: String,
    pub model: Option<String>,
    pub digest_bytes: usize,
    pub digest_est_tokens: usize,
    pub scope: AdvisorScope,
    pub result: AdvisorAiResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvisorReportMeta {
    pub id: String,
    pub created_at: i64,
    pub duration_ms: u64,
    pub effort: String,
    pub model: Option<String>,
    pub scope: AdvisorScope,
    pub headline: String,
    pub estimated_savings_pct: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdvisorRuntimeStatus {
    pub agy_available: bool,
    pub agy_path: Option<String>,
    pub running: bool,
    pub running_scope: Option<String>,
    pub started_at: Option<i64>,
    pub last_error: Option<String>,
    pub latest_report: Option<AdvisorReport>,
    pub history: Vec<AdvisorReportMeta>,
}

#[derive(Default)]
struct ActiveJobState {
    running: bool,
    scope_label: Option<String>,
    started_at: Option<i64>,
    last_error: Option<String>,
    cancel_tx: Option<watch::Sender<bool>>,
}

#[derive(Clone, Default)]
pub struct AdvisorRuntime {
    inner: Arc<Mutex<ActiveJobState>>,
}

pub struct JobGuard {
    runtime: AdvisorRuntime,
    completed: bool,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.runtime
                .finish(Some("analysis task aborted unexpectedly".to_string()));
        }
    }
}

impl AdvisorRuntime {
    pub fn try_start(&self, scope_label: String) -> Result<(JobGuard, watch::Receiver<bool>)> {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.running {
            bail!("another advisor analysis is already running");
        }
        let (tx, rx) = watch::channel(false);
        st.running = true;
        st.scope_label = Some(scope_label);
        st.started_at = Some(now_epoch_secs());
        st.last_error = None;
        st.cancel_tx = Some(tx);
        Ok((
            JobGuard {
                runtime: self.clone(),
                completed: false,
            },
            rx,
        ))
    }

    pub fn finish(&self, error: Option<String>) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.scope_label = None;
        st.started_at = None;
        st.cancel_tx = None;
        st.last_error = error;
    }

    pub fn cancel(&self) -> bool {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !st.running {
            return false;
        }
        if let Some(tx) = st.cancel_tx.take() {
            let _ = tx.send(true);
            return true;
        }
        false
    }

    pub fn status(&self, cache_path: &Path) -> AdvisorRuntimeStatus {
        let agy_path = detect_agy_binary().map(|p| p.to_string_lossy().to_string());
        let reports = load_cached_reports(cache_path);
        let latest_report = reports.first().cloned();
        let history = reports
            .iter()
            .map(|r| AdvisorReportMeta {
                id: r.id.clone(),
                created_at: r.created_at,
                duration_ms: r.duration_ms,
                effort: r.effort.clone(),
                model: r.model.clone(),
                scope: r.scope.clone(),
                headline: r.result.headline.clone(),
                estimated_savings_pct: r.result.estimated_savings_pct.clone(),
            })
            .collect();

        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        AdvisorRuntimeStatus {
            agy_available: agy_path.is_some(),
            agy_path,
            running: st.running,
            running_scope: st.scope_label.clone(),
            started_at: st.started_at,
            last_error: st.last_error.clone(),
            latest_report,
            history,
        }
    }
}

impl JobGuard {
    pub fn mark_done(mut self, error: Option<String>) {
        self.completed = true;
        self.runtime.finish(error);
    }
}

pub fn report_cache_path(cli_dir: &Path) -> PathBuf {
    cli_dir.join("agy-tools-advisor-reports.json")
}

pub fn load_cached_reports(path: &Path) -> Vec<AdvisorReport> {
    let Ok(raw) = read_to_string_bounded(path, REPORT_CACHE_MAX_BYTES) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<AdvisorReport>>(&raw).unwrap_or_default()
}

pub fn save_cached_report(path: &Path, report: AdvisorReport) -> Result<Vec<AdvisorReport>> {
    let mut reports = load_cached_reports(path);
    reports.retain(|r| r.id != report.id);
    reports.insert(0, report);
    if reports.len() > MAX_CACHED_REPORTS {
        reports.truncate(MAX_CACHED_REPORTS);
    }
    let bytes = serde_json::to_vec_pretty(&reports)?;
    write_atomic_private(path, &bytes)?;
    Ok(reports)
}

pub fn get_cached_report(path: &Path, id: &str) -> Option<AdvisorReport> {
    load_cached_reports(path).into_iter().find(|r| r.id == id)
}

pub fn detect_agy_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "agy.exe" } else { "agy" };
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = crate::paths::resolve_home_dir() {
        let local_bin = home.join(".local").join("bin").join(bin_name);
        if local_bin.is_file() {
            return Some(local_bin);
        }
    }
    None
}

pub fn validate_effort(raw: Option<&str>) -> Result<String> {
    let val = raw.unwrap_or("medium").trim().to_ascii_lowercase();
    if ALLOWED_EFFORTS.contains(&val.as_str()) {
        Ok(val)
    } else {
        bail!("unsupported effort '{val}', allowed: low, medium, high")
    }
}

pub fn model_has_inline_effort(model: &str) -> bool {
    let low = model.trim().to_ascii_lowercase();
    low.ends_with("(low)") || low.ends_with("(medium)") || low.ends_with("(high)")
}

pub fn validate_model(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > 80 {
        bail!("model name is too long");
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/' | ' ' | '(' | ')'))
    {
        bail!("invalid characters in model name");
    }
    let low = s.to_ascii_lowercase();
    if low.ends_with("(xhigh)") || low.ends_with("(max)") {
        bail!("xhigh/max model variants are disabled for advisor runs to protect quota");
    }
    Ok(Some(s.to_string()))
}

pub fn build_analysis_prompt(digest: &AdvisorDigest) -> Result<String> {
    let compact_json = serde_json::to_string(digest)?;
    Ok(format!(
        r#"你是 Antigravity CLI Token 与配额优化审计专家。
你只需基于下方提供的结构化 JSON 证据摘要包完成深度分析。

严格约束：
1. 禁止调用任何工具、禁止读取文件、禁止执行命令；所有需要的数据已在下方 JSON 中给出。
2. 仅输出一个合法的 JSON 对象，不要包含任何 Markdown 代码块包裹或多余前后缀文字。
3. 所有分析必须引用摘要包中的真实数字、MCP 名称、文件路径或模型档位，不得编造数据。
4. 审计口径约束（必须严格遵守）：
   - 区分缓存命中读取（cache_read_tokens）、非缓存输入（input_tokens）与输出/思考（output_tokens）：高缓存命中率下的总 token 不等同于等比例配额消耗；GEMINI.md / Skills 首轮前缀主要影响新建会话首轮建缓存与冷启重算，而非每轮全额计费。
   - 模型档位与时间趋势：必须结合 variant_efficiency 中的 recent_7d_requests 与 subagent_requests 区分“近 7 天仍在高频发生的现行问题（尤其是子代理继承 xhigh）”与“近 7 天已归零或极低的历史存量模型”；不得把已停用的历史模型当作当前核心优化杠杆。
   - 缓存冷启归因：区分用户可控冷启（overnight_resume、idle_gap、热缓存期 model_switch）与短间隔同模型缓存雪崩（short_gap_misses / short_gap_wasted_tokens，可能源于服务端缓存驱逐、前缀变动或上下文压缩），不要把 short_gap_misses 误归咎于切模型或停顿。
   - 对 apply_compact 建议：必须严格引用 config.compact.strategies 中的实测 tokens、est_quota_delta_pct、est_compactions_30d 与 quota_knee_tokens；若当前阈值已在 quota_knee_tokens 之下且更低档位预计节省很小（如 <5%）但压缩次数明显上升，或 last_applied_ts 显示近期刚调参（历史窗口混有旧阈值存量），不得盲目推荐切换或夸大收益。
   - 对 disable_mcp 建议：仅允许针对 mcp_utilization 中 idle_enabled == true 且 call_count == 0 的 MCP；严禁建议禁用有调用记录（call_count > 0）或已禁用的 MCP。
   - 对重复读盘归因：需同时参考 context_mode_max_read_bytes、context_mode_source_max_bytes、context_mode_updated_ts、scope.earliest_request_ts、avg_line_span 以及 root_reads / subagent_reads / distinct_subagents。先比对 scope.earliest_request_ts 与 context_mode_updated_ts：若 scope.earliest_request_ts >= context_mode_updated_ts（说明本次审计范围内的请求全部发生在新阈值生效之后），严禁宣称“历史窗口混有旧阈值存量”；仅当最早请求早于 context_mode_updated_ts 且更新距 generated_at 不足 72 小时时，才提示历史窗口可能混有旧阈值影响。同时必须区分“主会话汇总复核读盘（root_reads 占主导、distinct_subagents <= 1）”与“跨子代理重复读盘（distinct_subagents >= 2 且 subagent_reads 偏高）”，不得把主会话证据核验误归咎于子代理未分区。
   - 对子代理串行重放归因：检查 top_subagents 中的 requests、avg_tools_per_turn 与 single_tool_turns；若高消耗子代理同时出现高轮次（如 requests >= 12）与低并行度（avg_tools_per_turn < 2.0 或 single_tool_turns 占多数），必须将其作为独立根因指出（单工具串行调用导致大上下文反复重放），并建议批量并行调用工具与先查本地源码/头文件再联网。
   - 对 Skill 优化建议：仅允许针对 config.top_skills 中 editable == true 的用户可编辑 Skill，并基于 editable_skills_count 与 editable_skills_desc_tokens 估算收益；严禁建议修改内置 builtin 或插件只读 Skill，也不得将包含只读基线的 skills_desc_tokens_total 全部算作可裁剪空间。
   - estimated_savings_pct 必须基于可落地项的真实配额或非缓存输入占比保守估算，不得把不同口径的百分比简单相加。
5. 对 action_type 的取值限定为：
   - "disable_mcp"：action_target 填写要禁用的闲置 MCP 名称（必须来自 mcp_utilization 且 idle_enabled == true）
   - "apply_compact"：action_target 填写 "quota_saver"、"balanced" 或 "continuity"
   - "copy_prompt"：针对 GEMINI.md / SKILL.md / context-mode 等文件修改，给出可直接复制执行的 copy_prompt
   - "manual"：工作流习惯类建议（如拆会话、切换默认 effort）

输出 JSON Schema：
{{
  "headline": "1-2句核心结论，点明最大消耗源与实测数字",
  "estimated_savings_pct": "例如 35%-55%",
  "root_causes": [
    {{
      "title": "根因标题",
      "severity": "high | medium | low",
      "impact": "量化影响",
      "evidence": "引用的具体指标/名称/次数"
    }}
  ],
  "recommendations": [
    {{
      "title": "优化建议标题",
      "priority": 1,
      "category": "mcp | compact | model | rules | skill | workflow | tools",
      "expected_gain": "预计收益",
      "detail": "具体落地说明",
      "action_type": "disable_mcp | apply_compact | copy_prompt | manual",
      "action_target": "可选字符串或 null",
      "copy_prompt": "可选字符串或 null"
    }}
  ],
  "markdown_report": "简洁结构化的中文 Markdown 总结报告（适合复制归档）"
}}

证据摘要包 JSON：
{compact_json}
"#
    ))
}

pub async fn run_agy_one_shot(
    agy_bin: &Path,
    digest: &AdvisorDigest,
    effort: &str,
    model: Option<&str>,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(AdvisorAiResult, u64)> {
    let prompt = build_analysis_prompt(digest)?;
    let bin = agy_bin.to_path_buf();
    let effort_owned = effort.to_string();
    let model_owned = model.map(str::to_string);

    tokio::task::spawn_blocking(move || {
        run_agy_blocking(&bin, &prompt, &effort_owned, model_owned.as_deref(), cancel_rx)
    })
    .await
    .context("advisor worker thread panicked")?
}

fn has_file_backed_agy_token() -> bool {
    let paths = crate::paths::AppPaths::resolve();
    paths.agy_token_unified.is_file() || paths.agy_token_legacy.is_file()
}

fn build_agy_command(
    agy_bin: &Path,
    prompt: &str,
    effort: &str,
    model: Option<&str>,
    force_file_token_env: bool,
    has_ssh_connection: bool,
) -> Command {
    let mut cmd = Command::new(agy_bin);
    cmd.arg("--output-format")
        .arg("json")
        .arg("--mode")
        .arg("plan")
        .arg("--sandbox")
        .arg("--disable-slash-commands")
        .arg("--print-timeout")
        .arg(PRINT_TIMEOUT_ARG);

    if let Some(m) = model {
        cmd.arg("--model").arg(m);
        if !model_has_inline_effort(m) {
            cmd.arg("--effort").arg(effort);
        }
    } else {
        cmd.arg("--effort").arg(effort);
    }

    cmd.arg(format!("-p={prompt}"));
    // Workaround: agy on Linux reads file-backed OAuth tokens only when SSH_CONNECTION is set.
    if cfg!(target_os = "linux") && force_file_token_env && !has_ssh_connection {
        cmd.env("SSH_CONNECTION", "1");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run_agy_blocking(
    agy_bin: &Path,
    prompt: &str,
    effort: &str,
    model: Option<&str>,
    cancel_rx: watch::Receiver<bool>,
) -> Result<(AdvisorAiResult, u64)> {
    let start = Instant::now();
    let mut cmd = build_agy_command(
        agy_bin,
        prompt,
        effort,
        model,
        has_file_backed_agy_token(),
        env::var_os("SSH_CONNECTION").is_some(),
    );

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to launch {}", agy_bin.display()))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let timeout = Duration::from_secs(HARD_TIMEOUT_SECS);
    let status = loop {
        if *cancel_rx.borrow() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("analysis cancelled by user");
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("agy analysis timed out after {HARD_TIMEOUT_SECS}s");
        }
        if let Some(st) = child.try_wait().context("failed polling agy process")? {
            break st;
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    let duration_ms = start.elapsed().as_millis() as u64;

    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        let snippet: String = stderr.trim().chars().take(400).collect();
        bail!(
            "agy exited with status {}: {}",
            status,
            if snippet.is_empty() { "no stderr" } else { &snippet }
        );
    }

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let parsed = parse_structured_output(&stdout)?;
    Ok((parsed, duration_ms))
}

pub fn parse_structured_output(raw: &str) -> Result<AdvisorAiResult> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("agy returned empty output");
    }

    if let Ok(direct) = serde_json::from_str::<AdvisorAiResult>(trimmed) {
        return Ok(direct);
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(inner_text) = extract_envelope_text(&val) {
            if let Ok(parsed) = parse_json_from_text(&inner_text) {
                return Ok(parsed);
            }
            return Ok(fallback_markdown_result(inner_text));
        }
    }

    if let Ok(parsed) = parse_json_from_text(trimmed) {
        return Ok(parsed);
    }

    Ok(fallback_markdown_result(trimmed.to_string()))
}

fn extract_envelope_text(val: &Value) -> Option<String> {
    for key in ["result", "response", "text", "content", "output", "message"] {
        if let Some(s) = val.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn parse_json_from_text(text: &str) -> Result<AdvisorAiResult> {
    let trimmed = text.trim();
    if let Ok(direct) = serde_json::from_str::<AdvisorAiResult>(trimmed) {
        return Ok(direct);
    }

    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if let Ok(direct) = serde_json::from_str::<AdvisorAiResult>(stripped) {
        return Ok(direct);
    }

    let start = stripped.find('{').context("no json object found")?;
    let end = stripped.rfind('}').context("no closing brace found")?;
    if end <= start {
        bail!("invalid json bounds");
    }
    let slice = &stripped[start..=end];
    let parsed: AdvisorAiResult = serde_json::from_str(slice)?;
    Ok(parsed)
}

fn fallback_markdown_result(markdown: String) -> AdvisorAiResult {
    let headline = markdown
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().trim_start_matches('#').trim().chars().take(120).collect())
        .unwrap_or_else(|| "已完成 AI 分析，请查看下方报告正文".to_string());
    AdvisorAiResult {
        headline,
        estimated_savings_pct: "-".to_string(),
        root_causes: Vec::new(),
        recommendations: Vec::new(),
        markdown_report: markdown,
    }
}

pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advisor::AdvisorScopeKind;
    use std::fs;

    fn sample_report(idx: usize) -> AdvisorReport {
        AdvisorReport {
            id: format!("rep-{idx:03}"),
            created_at: 1_700_000_000 + idx as i64,
            duration_ms: 1200,
            effort: "medium".to_string(),
            model: None,
            digest_bytes: 2048,
            digest_est_tokens: 512,
            scope: AdvisorScope {
                kind: AdvisorScopeKind::Global,
                days: 14,
                root_conversation_id: None,
                title: None,
                project_name: None,
                earliest_request_ts: None,
            },
            result: AdvisorAiResult {
                headline: format!("Headline {idx}"),
                estimated_savings_pct: "30%".to_string(),
                root_causes: Vec::new(),
                recommendations: Vec::new(),
                markdown_report: format!("# Report {idx}"),
            },
        }
    }

    #[test]
    fn parses_envelope_and_fenced_json_outputs() {
        let inner = r###"```json
{
  "headline": "XHigh subagents dominate quota",
  "estimated_savings_pct": "50%-65%",
  "root_causes": [
    {"title": "XHigh waves", "severity": "high", "impact": "65%", "evidence": "209 reqs"}
  ],
  "recommendations": [
    {
      "title": "Disable idle rea MCP",
      "priority": 1,
      "category": "mcp",
      "expected_gain": "15% prefix",
      "detail": "Turn off rea when not reversing",
      "action_type": "disable_mcp",
      "action_target": "rea",
      "copy_prompt": null
    }
  ],
  "markdown_report": "## Summary\nDisable rea"
}
```"###;
        let envelope = serde_json::json!({ "result": inner }).to_string();
        let parsed = parse_structured_output(&envelope).unwrap();
        assert_eq!(parsed.headline, "XHigh subagents dominate quota");
        assert_eq!(parsed.recommendations.len(), 1);
        assert_eq!(parsed.recommendations[0].action_target.as_deref(), Some("rea"));
    }

    #[test]
    fn rejects_invalid_effort_and_model_inputs() {
        assert_eq!(validate_effort(None).unwrap(), "medium");
        assert_eq!(validate_effort(Some("LOW")).unwrap(), "low");
        assert!(validate_effort(Some("xhigh")).is_err());
        assert!(validate_model(Some("gemini-2.5-pro")).unwrap().is_some());
        assert!(validate_model(Some("Gemini Neon (Medium)")).unwrap().is_some());
        assert!(validate_model(Some("Gemini Neon (XHigh)")).is_err());
        assert!(validate_model(Some("Gemini Neon (Max)")).is_err());
        assert!(validate_model(Some("bad;rm -rf /")).is_err());
        assert!(model_has_inline_effort("Gemini Neon (Medium)"));
        assert!(!model_has_inline_effort("claude-sonnet-4-5"));
    }

    #[test]
    fn report_cache_enforces_fifo_capacity_boundary() {
        let dir = env::temp_dir().join(format!("agy-advisor-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reports.json");

        assert!(load_cached_reports(&path).is_empty());

        save_cached_report(&path, sample_report(0)).unwrap();
        assert_eq!(load_cached_reports(&path).len(), 1);

        for i in 1..MAX_CACHED_REPORTS {
            save_cached_report(&path, sample_report(i)).unwrap();
        }
        let at_cap = load_cached_reports(&path);
        assert_eq!(at_cap.len(), MAX_CACHED_REPORTS);

        save_cached_report(&path, sample_report(MAX_CACHED_REPORTS)).unwrap();
        let after_evict = load_cached_reports(&path);
        assert_eq!(after_evict.len(), MAX_CACHED_REPORTS);
        assert_eq!(after_evict[0].id, format!("rep-{MAX_CACHED_REPORTS:03}"));
        assert!(after_evict.iter().all(|r| r.id != "rep-000"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_agy_command_attaches_prompt_and_omits_invalid_settings() {
        let cmd = build_agy_command(
            Path::new("agy"),
            "-leading-dash prompt",
            "medium",
            None,
            true,
            false,
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args.iter().any(|a| a == "-p"));
        assert!(!args.iter().any(|a| a == "--settings"));
        assert_eq!(args.last().map(String::as_str), Some("-p=-leading-dash prompt"));
        assert!(args.windows(2).any(|w| w == ["--output-format", "json"]));
        assert!(args.windows(2).any(|w| w == ["--effort", "medium"]));
        let has_ssh_override = cmd
            .get_envs()
            .any(|(k, v)| k == "SSH_CONNECTION" && v == Some(std::ffi::OsStr::new("1")));
        assert_eq!(has_ssh_override, cfg!(target_os = "linux"));

        let cmd_inline = build_agy_command(
            Path::new("agy"),
            "hello",
            "low",
            Some("Gemini Neon (Medium)"),
            false,
            false,
        );
        let inline_args: Vec<String> = cmd_inline
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(inline_args
            .windows(2)
            .any(|w| w == ["--model", "Gemini Neon (Medium)"]));
        assert!(!inline_args.iter().any(|a| a == "--effort"));
        assert!(!cmd_inline.get_envs().any(|(k, _)| k == "SSH_CONNECTION"));
    }

    #[test]
    fn runtime_mutex_blocks_concurrent_jobs_and_resets_on_drop() {
        let rt = AdvisorRuntime::default();
        {
            let (_guard, _rx) = rt.try_start("global".to_string()).unwrap();
            assert!(rt.try_start("second".to_string()).is_err());
            assert!(rt.cancel());
        }
        let (_guard2, _rx2) = rt.try_start("after-drop".to_string()).unwrap();
    }
}
