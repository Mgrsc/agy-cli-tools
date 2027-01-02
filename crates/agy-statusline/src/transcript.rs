use crate::payload::Payload;
use crate::width::truncate_plain;
use serde_json::Value;
use std::collections::HashMap;
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TAIL_BYTES: u64 = 524_288;
const LAST_PLANNER_TAIL_BYTES: u64 = 65_536;

#[derive(Clone, Debug)]
pub struct AgentActivity {
    pub role: String,
    pub model: String,
    pub running: bool,
    pub start_ts: f64,
    pub end_ts: f64,
}

#[derive(Clone, Debug, Default)]
pub struct TranscriptSummary {
    pub running_tools: Vec<(String, String)>,
    pub completed_tools: HashMap<String, u32>,
    pub agents: Vec<AgentActivity>,
    pub session_start_ts: f64,
    pub last_planner_model: Option<String>,
    pub last_planner_step: Option<i64>,
    pub last_checkpoint_step: Option<i64>,
    pub last_checkpoint_output_tokens: Option<u64>,
}

impl TranscriptSummary {
    pub fn is_post_compact(&self) -> bool {
        match (self.last_checkpoint_step, self.last_planner_step) {
            (Some(cp), Some(planner)) => cp > planner,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }
}

pub fn now_unix_ts() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn resolve_transcript_path(payload: &Payload) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(raw) = payload.transcript_path.as_deref().map(str::trim) {
        if !raw.is_empty() {
            candidates.push(PathBuf::from(raw));
            let norm = raw.replace('\\', "/");
            if norm.contains("/.gemini/antigravity/") {
                candidates.push(PathBuf::from(
                    norm.replace("/.gemini/antigravity/", "/.gemini/antigravity-cli/"),
                ));
            } else if norm.contains("/.gemini/antigravity-cli/") {
                candidates.push(PathBuf::from(
                    norm.replace("/.gemini/antigravity-cli/", "/.gemini/antigravity/"),
                ));
            }
        }
    }

    let conv_id = payload
        .conversation_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            payload
                .session_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        });

    if let Some(cid) = conv_id {
        if !is_safe_conversation_id(cid) {
            return candidates.into_iter().find(|p| p.is_file());
        }
        let home = env::var("HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| env::var("USERPROFILE").ok().filter(|v| !v.trim().is_empty()))
            .map(PathBuf::from)
            .unwrap_or_else(|| env::temp_dir().join("agy-statusline-nohome"));
        candidates.push(
            home.join(".gemini")
                .join("antigravity-cli")
                .join("brain")
                .join(cid)
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl"),
        );
        candidates.push(
            home.join(".gemini")
                .join("antigravity")
                .join("brain")
                .join(cid)
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl"),
        );
    }

    candidates.into_iter().find(|p| p.is_file())
}

pub fn parse_transcript(payload: &Payload, now_ts: f64) -> TranscriptSummary {
    let Some(path) = resolve_transcript_path(payload) else {
        return TranscriptSummary::default();
    };
    parse_transcript_file(&path, payload.agent_state.as_deref().unwrap_or(""), now_ts)
}

pub fn read_transcript_tail_state(payload: &Payload) -> TranscriptSummary {
    let Some(path) = resolve_transcript_path(payload) else {
        return TranscriptSummary::default();
    };
    read_transcript_tail_state_file(&path)
}

pub fn read_transcript_tail_state_file(path: &Path) -> TranscriptSummary {
    let mut summary = TranscriptSummary::default();
    let Ok(mut file) = File::open(path) else {
        return summary;
    };
    let Ok(meta) = file.metadata() else {
        return summary;
    };
    let size = meta.len();
    let mut raw_bytes = Vec::new();
    if size > LAST_PLANNER_TAIL_BYTES {
        if file
            .seek(SeekFrom::Start(size - LAST_PLANNER_TAIL_BYTES))
            .is_err()
        {
            return summary;
        }
        let mut reader = BufReader::new(file);
        let mut discard = Vec::new();
        let _ = reader.read_until(b'\n', &mut discard);
        let _ = reader.read_to_end(&mut raw_bytes);
    } else if file.read_to_end(&mut raw_bytes).is_err() {
        return summary;
    }

    let text = String::from_utf8_lossy(&raw_bytes);
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || (!trimmed.contains("PLANNER_RESPONSE") && !trimmed.contains("CHECKPOINT"))
        {
            continue;
        }
        let Ok(step) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match step.get("type").and_then(Value::as_str) {
            Some("PLANNER_RESPONSE") => {
                summary.last_planner_model = step
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                summary.last_planner_step = step.get("step_index").and_then(Value::as_i64);
                if summary.last_planner_model.is_some() || summary.last_planner_step.is_some() {
                    break;
                }
            }
            Some("CHECKPOINT")
                if summary.last_checkpoint_step.is_none()
                    && step.get("status").and_then(Value::as_str) == Some("DONE") =>
            {
                summary.last_checkpoint_step = step.get("step_index").and_then(Value::as_i64);
                summary.last_checkpoint_output_tokens =
                    step.get("output_tokens").and_then(Value::as_u64);
            }
            _ => {}
        }
    }
    summary
}

pub fn read_last_planner_turn(payload: &Payload) -> (Option<String>, Option<i64>) {
    let summary = read_transcript_tail_state(payload);
    (summary.last_planner_model, summary.last_planner_step)
}

pub fn read_last_planner_turn_file(path: &Path) -> (Option<String>, Option<i64>) {
    let summary = read_transcript_tail_state_file(path);
    (summary.last_planner_model, summary.last_planner_step)
}

pub fn parse_transcript_file(path: &Path, agent_state: &str, now_ts: f64) -> TranscriptSummary {
    let mut summary = TranscriptSummary::default();
    let Ok(mut file) = File::open(path) else {
        return summary;
    };
    let Ok(meta) = file.metadata() else {
        return summary;
    };
    let size = meta.len();

    let mut raw_bytes = Vec::new();
    if size > MAX_TAIL_BYTES {
        if file.seek(SeekFrom::Start(size - MAX_TAIL_BYTES)).is_err() {
            return summary;
        }
        let mut reader = BufReader::new(file);
        let mut discard = Vec::new();
        let _ = reader.read_until(b'\n', &mut discard);
        let _ = reader.take(MAX_TAIL_BYTES).read_to_end(&mut raw_bytes);
    } else {
        let _ = file.take(MAX_TAIL_BYTES).read_to_end(&mut raw_bytes);
    }

    let text = String::from_utf8_lossy(&raw_bytes);
    let mut pending_tools: Vec<(String, String)> = Vec::new();
    let mut pending_agent_indices: Vec<usize> = Vec::new();
    let mut agents_by_id: HashMap<String, usize> = HashMap::new();
    let mut all_agents: Vec<AgentActivity> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(step) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
        let status = step.get("status").and_then(Value::as_str).unwrap_or("");
        let step_ts = step
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(parse_iso_utc)
            .unwrap_or(now_ts);
        let content = step.get("content").and_then(Value::as_str).unwrap_or("");

        match step_type {
            "PLANNER_RESPONSE" => {
                if let Some(model) = step
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    summary.last_planner_model = Some(model.to_string());
                }
                if let Some(idx) = step.get("step_index").and_then(Value::as_i64) {
                    summary.last_planner_step = Some(idx);
                }
                for (name, _) in pending_tools.drain(..) {
                    *summary.completed_tools.entry(name).or_insert(0) += 1;
                }
                if let Some(tcs) = step.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        let raw_name = tc.get("name").and_then(Value::as_str).unwrap_or("");
                        let tname = shorten_tool_name(raw_name);
                        if tname.is_empty() {
                            continue;
                        }
                        let args = tc.get("args");
                        let target = extract_tool_target(args);
                        pending_tools.push((tname, target));
                        if raw_name == "invoke_subagent" {
                            for (role, model) in extract_subagent_specs(args) {
                                let idx = all_agents.len();
                                all_agents.push(AgentActivity {
                                    role,
                                    model,
                                    running: true,
                                    start_ts: step_ts,
                                    end_ts: 0.0,
                                });
                                pending_agent_indices.push(idx);
                            }
                        } else if raw_name == "manage_subagents" {
                            if let Some(action) = args
                                .and_then(Value::as_object)
                                .and_then(|m| m.get("Action"))
                                .map(unwrap_arg)
                            {
                                if action.eq_ignore_ascii_case("kill_all") {
                                    for ag in &mut all_agents {
                                        if ag.running {
                                            ag.running = false;
                                            ag.end_ts = step_ts;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "CHECKPOINT" => {
                if status == "DONE" {
                    if let Some(idx) = step.get("step_index").and_then(Value::as_i64) {
                        summary.last_checkpoint_step = Some(idx);
                        summary.last_checkpoint_output_tokens =
                            step.get("output_tokens").and_then(Value::as_u64);
                    }
                }
            }
            "USER_INPUT" => {
                for (name, _) in pending_tools.drain(..) {
                    *summary.completed_tools.entry(name).or_insert(0) += 1;
                }
            }
            "SYSTEM_MESSAGE" => {
                for sid in find_sender_ids(content) {
                    if let Some(&idx) = agents_by_id.get(&sid) {
                        if let Some(ag) = all_agents.get_mut(idx) {
                            if ag.running {
                                ag.running = false;
                                ag.end_ts = step_ts;
                            }
                        }
                    }
                }
            }
            _ => {
                if !pending_tools.is_empty() && matches!(status, "DONE" | "ERROR" | "CANCELED") {
                    let (done_name, _) = pending_tools.remove(0);
                    *summary
                        .completed_tools
                        .entry(done_name.clone())
                        .or_insert(0) += 1;
                    if done_name == "invoke_subagent" && !pending_agent_indices.is_empty() {
                        for cid in find_conversation_ids(content) {
                            if !pending_agent_indices.is_empty() {
                                let idx = pending_agent_indices.remove(0);
                                agents_by_id.insert(cid, idx);
                            }
                        }
                    }
                }
            }
        }
    }

    if agent_state.trim().eq_ignore_ascii_case("idle") && !pending_tools.is_empty() {
        for (name, _) in pending_tools.drain(..) {
            *summary.completed_tools.entry(name).or_insert(0) += 1;
        }
    }

    summary.running_tools = pending_tools;
    summary.agents = all_agents;
    summary
}

fn shorten_tool_name(name: &str) -> String {
    if let Some(rest) = name.strip_prefix("mcp__") {
        if let Some((_, last)) = rest.rsplit_once("__") {
            if !last.is_empty() {
                return last.to_string();
            }
        }
    }
    match name {
        "read_file" => "read".to_string(),
        "edit_file" => "edit".to_string(),
        "write_file" => "write".to_string(),
        "run_command" => "cmd".to_string(),
        "search_web" => "web".to_string(),
        other => other.to_string(),
    }
}

fn unwrap_arg(val: &Value) -> String {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
                serde_json::from_str::<String>(trimmed)
                    .map(|u| u.trim().to_string())
                    .unwrap_or_else(|_| trimmed[1..trimmed.len() - 1].trim().to_string())
            } else {
                trimmed.to_string()
            }
        }
        Value::Null => String::new(),
        other => other.to_string().trim().to_string(),
    }
}

fn extract_tool_target(args: Option<&Value>) -> String {
    let Some(obj) = args.and_then(Value::as_object) else {
        return String::new();
    };
    for key in [
        "Path",
        "AbsolutePath",
        "path",
        "file_path",
        "TargetFile",
        "ScriptPath",
    ] {
        if let Some(v) = obj.get(key) {
            let val = unwrap_arg(v).replace('\\', "/");
            if !val.is_empty() {
                let base = val.trim_end_matches('/').rsplit('/').next().unwrap_or(&val);
                return truncate_plain(base, 22);
            }
        }
    }
    for key in ["toolSummary", "Role", "query", "Description", "CommandLine"] {
        if let Some(v) = obj.get(key) {
            let collapsed = unwrap_arg(v)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !collapsed.is_empty() {
                return truncate_plain(&collapsed, 22);
            }
        }
    }
    String::new()
}

fn extract_subagent_specs(args: Option<&Value>) -> Vec<(String, String)> {
    let Some(obj) = args.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut specs = Vec::new();
    if let Some(sub) = obj.get("Subagents") {
        let parsed = match sub {
            Value::Array(_) => Some(sub.clone()),
            Value::String(s) => {
                let unwrapped = unwrap_arg(sub);
                serde_json::from_str::<Value>(&unwrapped)
                    .or_else(|_| serde_json::from_str::<Value>(s))
                    .ok()
            }
            _ => None,
        };
        if let Some(Value::Array(items)) = parsed {
            for item in items {
                if let Some(map) = item.as_object() {
                    let role = map
                        .get("Role")
                        .or_else(|| map.get("TypeName"))
                        .map(unwrap_arg)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "subagent".to_string());
                    let model = map
                        .get("Model")
                        .map(unwrap_arg)
                        .filter(|s| !s.eq_ignore_ascii_case("inherit"))
                        .unwrap_or_default();
                    specs.push((role, model));
                }
            }
        }
    } else {
        let role = obj
            .get("Role")
            .or_else(|| obj.get("TypeName"))
            .map(unwrap_arg)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "subagent".to_string());
        let model = obj
            .get("Model")
            .map(unwrap_arg)
            .filter(|s| !s.eq_ignore_ascii_case("inherit"))
            .unwrap_or_default();
        specs.push((role, model));
    }
    specs
}

fn is_id_byte(b: u8) -> bool {
    b.is_ascii_hexdigit() || b == b'-'
}

fn find_sender_ids(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = content.as_bytes();
    let needle = b"sender=";
    let mut i = 0;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let start = i + needle.len();
            let mut end = start;
            while end < bytes.len() && is_id_byte(bytes[end]) {
                end += 1;
            }
            if end - start >= 8 {
                out.push(content[start..end].to_string());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn find_conversation_ids(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let key = "\"conversationId\"";
    let mut rest = content;
    while let Some(pos) = rest.find(key) {
        let after = &rest[pos + key.len()..];
        let trimmed = after.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let val_start = after_colon.trim_start();
            if let Some(quoted) = val_start.strip_prefix('"') {
                if let Some(end_q) = quoted.find('"') {
                    let id = &quoted[..end_q];
                    if id.len() >= 8 && id.bytes().all(is_id_byte) {
                        out.push(id.to_string());
                    }
                    rest = &quoted[end_q + 1..];
                    continue;
                }
            }
        }
        rest = after;
    }
    out
}

fn is_safe_conversation_id(cid: &str) -> bool {
    !cid.is_empty()
        && cid.len() <= 128
        && cid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse_iso_utc(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.len() < 19 || !s.is_ascii() {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;
    let days = days_from_civil(year, month, day);
    let mut total = (days * 86400 + hour * 3600 + min * 60 + sec) as f64;
    let mut tail = &s[19..];
    if let Some(frac_tail) = tail.strip_prefix('.') {
        let frac_len = frac_tail.bytes().take_while(u8::is_ascii_digit).count();
        let capped = frac_len.min(9);
        if capped > 0 {
            let digits = &frac_tail[..capped];
            let denom = 10_f64.powi(capped as i32);
            if let Ok(frac) = digits.parse::<f64>() {
                total += frac / denom;
            }
        }
        tail = &frac_tail[frac_len..];
    }
    if tail.len() >= 6 && (tail.starts_with('+') || tail.starts_with('-')) {
        let sign = if tail.starts_with('+') { 1.0 } else { -1.0 };
        if let (Ok(oh), Ok(om)) = (tail[1..3].parse::<i64>(), tail[4..6].parse::<i64>()) {
            total -= sign * ((oh * 3600 + om * 60) as f64);
        }
    }
    Some(total)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_temp_transcript(tag: &str, lines: &[&str]) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("agy_statusline_{tag}_{nanos}.jsonl"));
        fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        path
    }

    #[test]
    fn detects_post_compact_state_across_full_and_tail_parsers() {
        let path = write_temp_transcript(
            "post_compact",
            &[
                r#"{"step_index":87,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-neon-medium","input_tokens":5406,"cache_read_tokens":182085}"#,
                r#"{"step_index":88,"type":"USER_INPUT","status":"DONE"}"#,
                r#"{"step_index":89,"type":"CHECKPOINT","status":"DONE","input_tokens":188616,"cache_read_tokens":0,"output_tokens":3778}"#,
            ],
        );

        let full = parse_transcript_file(&path, "idle", 100.0);
        let tail = read_transcript_tail_state_file(&path);
        for s in [&full, &tail] {
            assert!(s.is_post_compact());
            assert_eq!(s.last_planner_step, Some(87));
            assert_eq!(s.last_checkpoint_step, Some(89));
            assert_eq!(s.last_checkpoint_output_tokens, Some(3778));
            assert_eq!(s.last_planner_model.as_deref(), Some("gemini-4-neon-medium"));
        }

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn clears_post_compact_state_after_next_planner_turn_and_ignores_incomplete_checkpoint() {
        let incomplete = write_temp_transcript(
            "incomplete_compact",
            &[
                r#"{"step_index":87,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-neon-medium"}"#,
                r#"{"step_index":89,"type":"CHECKPOINT","status":"RUNNING","output_tokens":0}"#,
            ],
        );
        assert!(!parse_transcript_file(&incomplete, "working", 100.0).is_post_compact());
        assert!(!read_transcript_tail_state_file(&incomplete).is_post_compact());
        let _ = fs::remove_file(&incomplete);

        let resumed = write_temp_transcript(
            "resumed_after_compact",
            &[
                r#"{"step_index":87,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-neon-medium"}"#,
                r#"{"step_index":89,"type":"CHECKPOINT","status":"DONE","output_tokens":3778}"#,
                r#"{"step_index":90,"type":"USER_INPUT","status":"DONE"}"#,
                r#"{"step_index":91,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-neon-medium","input_tokens":32026}"#,
            ],
        );
        let full = parse_transcript_file(&resumed, "idle", 100.0);
        let tail = read_transcript_tail_state_file(&resumed);
        assert!(!full.is_post_compact());
        assert!(!tail.is_post_compact());
        assert_eq!(full.last_planner_step, Some(91));
        assert_eq!(tail.last_planner_step, Some(91));
        let _ = fs::remove_file(&resumed);
    }
}
