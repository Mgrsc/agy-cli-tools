use crate::payload::Payload;
use crate::transcript::{read_last_planner_turn, TranscriptSummary};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const WAL_HEADER_SIZE: usize = 32;
const WAL_FRAME_HEADER_SIZE: usize = 24;
const WAL_MAGIC_LE: u32 = 0x377f_0682;
const WAL_MAGIC_BE: u32 = 0x377f_0683;
const MIN_SQLITE_PAGE_SIZE: usize = 512;
const MAX_SQLITE_PAGE_SIZE: usize = 65_536;
const WAL_FULL_SCAN_LIMIT: u64 = 4 * 1024 * 1024;
const WAL_TAIL_BYTES: u64 = 1024 * 1024;
const DB_TAIL_BYTES: u64 = 512 * 1024;
const DB_FULL_SCAN_LIMIT: u64 = 4 * 1024 * 1024;
const MIN_MODEL_VERSION_LEN: usize = 6;
const MAX_MODEL_VERSION_LEN: usize = 64;
const STEP_INDEX_LOOKAHEAD_BYTES: usize = 1024;
const MAX_PROTO_LOOKAHEAD_FIELDS: usize = 24;

const EFFORT_SUFFIXES: &[&str] = &[
    "-xhigh",
    "-high",
    "-medium",
    "-med",
    "-low",
    "-minimal",
    "-max",
    "-thinking",
    "-auto",
];

const KNOWN_MODEL_PREFIXES: &[&str] = &[
    "gemini-", "claude-", "gpt-", "o1-", "o3-", "o4-", "imagen-", "veo-",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelVariantInfo {
    pub model_version: String,
    pub variant: String,
    pub is_reroute: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelProvider {
    Google,
    Anthropic,
    OpenAi,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariantKind {
    Control,
    Experimental,
    Tiered,
    Reroute,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DetectedModelRecord {
    model_version: String,
    step_index: Option<i64>,
}

impl ModelVariantInfo {
    pub fn kind(&self) -> VariantKind {
        if self.is_reroute {
            return VariantKind::Reroute;
        }
        let lower = self.variant.to_lowercase();
        if lower == "control" || lower.starts_with("control-") {
            VariantKind::Control
        } else if lower == "tiered" || lower.starts_with("tiered-") {
            VariantKind::Tiered
        } else {
            VariantKind::Experimental
        }
    }
}

pub fn detect_model_provider(model: &str) -> ModelProvider {
    let base = normalize_selected_base(model);
    provider_from_slug(&base)
}

pub fn providers_compatible(selected_model: &str, actual_model_version: &str) -> bool {
    let selected_provider = detect_model_provider(selected_model);
    let actual_lower = actual_model_version.trim().to_lowercase();
    let actual_provider = provider_from_slug(strip_effort_suffix(&actual_lower));
    selected_provider == ModelProvider::Unknown
        || actual_provider == ModelProvider::Unknown
        || selected_provider == actual_provider
}

pub fn detect_live_variant(payload: &Payload, cli_dir: &Path) -> Option<ModelVariantInfo> {
    detect_live_variant_with_transcript(payload, cli_dir, None)
}

pub fn detect_live_variant_with_transcript(
    payload: &Payload,
    cli_dir: &Path,
    transcript: Option<&TranscriptSummary>,
) -> Option<ModelVariantInfo> {
    let selected = selected_model_raw(payload)?;
    let detected = detect_conversation_model_record(payload, cli_dir)?;
    let info = extract_model_variant(&selected, &detected.model_version)?;
    if info.is_reroute {
        let (last_model, last_step) = match transcript {
            Some(t) if t.last_planner_model.is_some() || t.last_planner_step.is_some() => {
                (t.last_planner_model.clone(), t.last_planner_step)
            }
            _ => read_last_planner_turn(payload),
        };
        if is_stale_after_model_switch(
            &selected,
            detected.step_index,
            last_model.as_deref(),
            last_step,
        ) {
            return None;
        }
    }
    Some(info)
}

fn is_stale_after_model_switch(
    selected_model: &str,
    detected_step: Option<i64>,
    last_planner_model: Option<&str>,
    last_planner_step: Option<i64>,
) -> bool {
    let Some(last_model) = last_planner_model else {
        return false;
    };
    if same_selected_model(selected_model, last_model) {
        return false;
    }
    match (detected_step, last_planner_step) {
        (Some(det), Some(last)) => det <= last,
        _ => true,
    }
}

pub fn detect_conversation_model_version(payload: &Payload, cli_dir: &Path) -> Option<String> {
    detect_conversation_model_record(payload, cli_dir).map(|r| r.model_version)
}

fn detect_conversation_model_record(
    payload: &Payload,
    cli_dir: &Path,
) -> Option<DetectedModelRecord> {
    let conv_id = resolve_conversation_id(payload)?;
    if !is_safe_conversation_id(&conv_id) {
        return None;
    }

    let conv_dir = resolve_conversations_dir(payload, cli_dir);
    let wal_path = conv_dir.join(format!("{conv_id}.db-wal"));
    if let Some(found) = scan_wal_for_model_record(&wal_path) {
        return Some(found);
    }

    let db_path = conv_dir.join(format!("{conv_id}.db"));
    scan_db_for_model_record(&db_path)
}

pub fn extract_model_variant(
    selected_model: &str,
    actual_model_version: &str,
) -> Option<ModelVariantInfo> {
    let actual_raw = actual_model_version.trim();
    if actual_raw.is_empty() {
        return None;
    }
    let actual_lower = actual_raw.to_lowercase();
    let actual_base = strip_effort_suffix(&actual_lower);

    let selected_base = normalize_selected_base(selected_model);
    if selected_base.is_empty() || selected_base.starts_with("model-placeholder") {
        return None;
    }

    if let Some(matched) = compare_base_and_actual(&selected_base, actual_base, &actual_lower) {
        return matched;
    }

    if !has_gemini_version_token(&selected_base) {
        if let Some(act_nv) = strip_gemini_version_token(actual_base) {
            if let Some(matched) = compare_base_and_actual(&selected_base, &act_nv, &actual_lower) {
                return matched;
            }
        }
    }

    let selected_provider = provider_from_slug(&selected_base);
    let actual_provider = provider_from_slug(actual_base);
    if selected_provider != ModelProvider::Unknown
        && actual_provider != ModelProvider::Unknown
        && selected_provider != actual_provider
    {
        return None;
    }

    Some(ModelVariantInfo {
        model_version: actual_lower.clone(),
        variant: actual_lower,
        is_reroute: true,
    })
}

fn provider_from_slug(slug: &str) -> ModelProvider {
    if slug == "gemini"
        || slug.starts_with("gemini-")
        || slug.starts_with("imagen-")
        || slug.starts_with("veo-")
    {
        ModelProvider::Google
    } else if slug == "claude" || slug.starts_with("claude-") {
        ModelProvider::Anthropic
    } else if slug.starts_with("gpt-")
        || slug.starts_with("o1-")
        || slug.starts_with("o3-")
        || slug.starts_with("o4-")
    {
        ModelProvider::OpenAi
    } else {
        ModelProvider::Unknown
    }
}

fn same_selected_model(a: &str, b: &str) -> bool {
    let base_a = normalize_selected_base(a);
    let base_b = normalize_selected_base(b);
    if base_a.is_empty() || base_b.is_empty() {
        return false;
    }
    if base_a == base_b {
        return true;
    }
    if !has_gemini_version_token(&base_a) && has_gemini_version_token(&base_b) {
        if let Some(stripped) = strip_gemini_version_token(&base_b) {
            return base_a == stripped;
        }
    }
    if has_gemini_version_token(&base_a) && !has_gemini_version_token(&base_b) {
        if let Some(stripped) = strip_gemini_version_token(&base_a) {
            return stripped == base_b;
        }
    }
    false
}

fn compare_base_and_actual(
    selected_base: &str,
    actual_base: &str,
    actual_full: &str,
) -> Option<Option<ModelVariantInfo>> {
    if actual_base == selected_base {
        return Some(None);
    }
    if let Some(rest) = actual_base.strip_prefix(selected_base) {
        if let Some(suffix) = rest.strip_prefix('-') {
            let clean_suffix = strip_effort_suffix(suffix).trim_matches('-');
            if !clean_suffix.is_empty() {
                return Some(Some(ModelVariantInfo {
                    model_version: actual_full.to_string(),
                    variant: clean_suffix.to_string(),
                    is_reroute: false,
                }));
            }
            return Some(None);
        }
    }
    None
}

fn normalize_selected_base(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    if let (Some(open), Some(close)) = (text.rfind('('), text.rfind(')')) {
        if open < close {
            let tag = text[open + 1..close].trim().to_lowercase();
            if matches!(
                tag.as_str(),
                "xhigh"
                    | "high"
                    | "medium"
                    | "med"
                    | "low"
                    | "minimal"
                    | "thinking"
                    | "max"
                    | "auto"
            ) {
                text = format!(
                    "{}{}",
                    text[..open].trim_end(),
                    text[close + 1..].trim_start()
                );
            }
        }
    }

    let mut slug = String::with_capacity(text.len());
    let mut prev_dash = false;
    for ch in text.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '.' {
            slug.push(lower);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.starts_with("claude-") {
        slug = replace_digit_dots_with_dashes(&slug);
    }

    strip_effort_suffix(&slug).to_string()
}

fn replace_digit_dots_with_dashes(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    for i in 0..bytes.len() {
        if bytes[i] == b'.'
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            out.push('-');
        } else {
            out.push(bytes[i] as char);
        }
    }
    out
}

fn strip_effort_suffix(mut s: &str) -> &str {
    loop {
        let mut changed = false;
        for suffix in EFFORT_SUFFIXES {
            if let Some(stripped) = s.strip_suffix(suffix) {
                if !stripped.is_empty() {
                    s = stripped;
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return s;
        }
    }
}

fn has_gemini_version_token(slug: &str) -> bool {
    let Some(rest) = slug.strip_prefix("gemini-") else {
        return false;
    };
    let first = rest.split('-').next().unwrap_or("");
    !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && first.bytes().any(|b| b.is_ascii_digit())
}

fn strip_gemini_version_token(slug: &str) -> Option<String> {
    let rest = slug.strip_prefix("gemini-")?;
    let mut parts = rest.splitn(2, '-');
    let first = parts.next()?;
    let tail = parts.next();
    let is_version = !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && first.bytes().any(|b| b.is_ascii_digit());
    if is_version {
        tail.map(|t| format!("gemini-{t}"))
    } else {
        Some(slug.to_string())
    }
}

fn selected_model_raw(payload: &Payload) -> Option<String> {
    match &payload.model {
        Some(Value::Object(map)) => map
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                map.get("display_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            })
            .map(ToString::to_string),
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn resolve_conversation_id(payload: &Payload) -> Option<String> {
    if let Some(cid) = payload.conversation_id.as_deref() {
        let trimmed = cid.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let tp = payload.transcript_path.as_deref()?;
    let normalized = tp.replace('\\', "/");
    let after_brain = normalized.split("/brain/").nth(1)?;
    let cid = after_brain.split('/').next()?.trim();
    if cid.is_empty() || cid == ".system_generated" {
        return None;
    }
    Some(cid.to_string())
}

fn resolve_conversations_dir(payload: &Payload, cli_dir: &Path) -> PathBuf {
    if let Some(tp) = payload.transcript_path.as_deref() {
        let norm = tp.replace('\\', "/");
        if let Some((prefix, _)) = norm.split_once("/brain/") {
            let candidate = PathBuf::from(prefix).join("conversations");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    cli_dir.join("conversations")
}

fn is_safe_conversation_id(cid: &str) -> bool {
    !cid.is_empty()
        && cid.len() <= 128
        && cid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn scan_wal_for_model_record(path: &Path) -> Option<DetectedModelRecord> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len < WAL_HEADER_SIZE as u64 {
        return None;
    }
    if len <= WAL_FULL_SCAN_LIMIT {
        let mut buf = Vec::with_capacity(len as usize);
        file.read_to_end(&mut buf).ok()?;
        return scan_wal_bytes_for_model_record(&buf);
    }

    let mut header = [0u8; WAL_HEADER_SIZE];
    file.read_exact(&mut header).ok()?;
    let (page_size, salt1, salt2) = parse_wal_header(&header)?;
    let frame_stride = (WAL_FRAME_HEADER_SIZE + page_size) as u64;
    let total_frames = (len - WAL_HEADER_SIZE as u64) / frame_stride;
    if total_frames == 0 {
        return None;
    }

    let mut frame_matches = |idx: u64| -> bool {
        let mut frame_hdr = [0u8; WAL_FRAME_HEADER_SIZE];
        let pos = WAL_HEADER_SIZE as u64 + idx * frame_stride;
        if file.seek(SeekFrom::Start(pos)).is_err() || file.read_exact(&mut frame_hdr).is_err() {
            return false;
        }
        let fs1 = u32::from_be_bytes([frame_hdr[8], frame_hdr[9], frame_hdr[10], frame_hdr[11]]);
        let fs2 = u32::from_be_bytes([frame_hdr[12], frame_hdr[13], frame_hdr[14], frame_hdr[15]]);
        fs1 == salt1 && fs2 == salt2
    };

    let valid_frames = if frame_matches(total_frames - 1) {
        total_frames
    } else {
        let mut lo = 0u64;
        let mut hi = total_frames - 1;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if frame_matches(mid) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };

    if valid_frames == 0 {
        return None;
    }
    let offset = WAL_HEADER_SIZE as u64 + valid_frames * frame_stride;
    let valid_data_len = offset - WAL_HEADER_SIZE as u64;
    let tail_frames = (WAL_TAIL_BYTES / frame_stride).max(1);
    let tail_span = (tail_frames * frame_stride).min(valid_data_len);
    let start = offset - tail_span;

    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0u8; tail_span as usize];
    file.read_exact(&mut buf).ok()?;

    let mut best: Option<DetectedModelRecord> = None;
    let stride = WAL_FRAME_HEADER_SIZE + page_size;
    for chunk in buf.chunks_exact(stride) {
        let payload = &chunk[WAL_FRAME_HEADER_SIZE..];
        update_best_from_buffer(payload, &mut best);
    }
    best
}

fn scan_wal_bytes_for_model_record(buf: &[u8]) -> Option<DetectedModelRecord> {
    if buf.len() < WAL_HEADER_SIZE {
        return None;
    }
    let (page_size, salt1, salt2) = parse_wal_header(&buf[..WAL_HEADER_SIZE])?;
    let stride = WAL_FRAME_HEADER_SIZE + page_size;
    let mut offset = WAL_HEADER_SIZE;
    let mut best: Option<DetectedModelRecord> = None;

    while offset + stride <= buf.len() {
        let hdr = &buf[offset..offset + WAL_FRAME_HEADER_SIZE];
        let fs1 = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
        let fs2 = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        if fs1 != salt1 || fs2 != salt2 {
            break;
        }
        let payload = &buf[offset + WAL_FRAME_HEADER_SIZE..offset + stride];
        update_best_from_buffer(payload, &mut best);
        offset += stride;
    }
    best
}

fn parse_wal_header(header: &[u8]) -> Option<(usize, u32, u32)> {
    if header.len() < WAL_HEADER_SIZE {
        return None;
    }
    let magic = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    if magic != WAL_MAGIC_LE && magic != WAL_MAGIC_BE {
        return None;
    }
    let page_size = u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as usize;
    if !(MIN_SQLITE_PAGE_SIZE..=MAX_SQLITE_PAGE_SIZE).contains(&page_size)
        || !page_size.is_power_of_two()
    {
        return None;
    }
    let salt1 = u32::from_be_bytes([header[16], header[17], header[18], header[19]]);
    let salt2 = u32::from_be_bytes([header[20], header[21], header[22], header[23]]);
    Some((page_size, salt1, salt2))
}

fn scan_db_for_model_record(path: &Path) -> Option<DetectedModelRecord> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let start = if len <= DB_FULL_SCAN_LIMIT {
        0
    } else {
        len.saturating_sub(DB_TAIL_BYTES)
    };
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return None;
    }
    let read_len = (len - start) as usize;
    let mut buf = Vec::with_capacity(read_len);
    file.read_to_end(&mut buf).ok()?;
    scan_buffer_for_model_record(&buf)
}

pub fn scan_buffer_for_model_version(buf: &[u8]) -> Option<String> {
    scan_buffer_for_model_record(buf).map(|r| r.model_version)
}

fn scan_buffer_for_model_record(buf: &[u8]) -> Option<DetectedModelRecord> {
    let mut best: Option<DetectedModelRecord> = None;
    update_best_from_buffer(buf, &mut best);
    best
}

fn update_best_from_buffer(buf: &[u8], best: &mut Option<DetectedModelRecord>) {
    if buf.len() < MIN_MODEL_VERSION_LEN + 5 {
        return;
    }
    let max_start = buf.len().saturating_sub(MIN_MODEL_VERSION_LEN + 5);
    let mut idx = 0usize;
    while idx <= max_start {
        if buf[idx] == 0x9a && buf[idx + 1] == 0x01 {
            let slen = buf[idx + 2] as usize;
            let end = idx + 3 + slen;
            if (MIN_MODEL_VERSION_LEN..=MAX_MODEL_VERSION_LEN).contains(&slen)
                && end + 2 <= buf.len()
            {
                let next_tag = &buf[end..end + 2];
                if next_tag == [0xa2, 0x01] || next_tag == [0xaa, 0x01] {
                    let cand = &buf[idx + 3..end];
                    if is_valid_model_version_bytes(cand) {
                        if let Ok(s) = std::str::from_utf8(cand) {
                            if has_known_model_prefix(s) {
                                let step_index = extract_trailing_step_index(&buf[end..]);
                                let rec = DetectedModelRecord {
                                    model_version: s.to_string(),
                                    step_index,
                                };
                                let replace = match best {
                                    None => true,
                                    Some(cur) => is_newer_detection(&rec, cur),
                                };
                                if replace {
                                    *best = Some(rec);
                                }
                                idx = end;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        idx += 1;
    }
}

fn is_newer_detection(candidate: &DetectedModelRecord, current: &DetectedModelRecord) -> bool {
    match (candidate.step_index, current.step_index) {
        (Some(c), Some(cur)) => c >= cur,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (None, None) => true,
    }
}

fn extract_trailing_step_index(buf: &[u8]) -> Option<i64> {
    let limit = buf.len().min(STEP_INDEX_LOOKAHEAD_BYTES);
    let slice = &buf[..limit];
    let mut pos = 0usize;
    let mut fields_seen = 0usize;
    while pos < slice.len() && fields_seen < MAX_PROTO_LOOKAHEAD_FIELDS {
        let (tag, next_pos) = decode_varint(slice, pos)?;
        pos = next_pos;
        let field = tag >> 3;
        let wt = tag & 7;
        if field == 0 || field == 19 {
            break;
        }
        fields_seen += 1;
        match wt {
            0 => {
                let (_, np) = decode_varint(slice, pos)?;
                pos = np;
            }
            1 => {
                pos = pos.checked_add(8)?;
                if pos > slice.len() {
                    break;
                }
            }
            2 => {
                let (len, np) = decode_varint(slice, pos)?;
                let end = np.checked_add(len as usize)?;
                if end > slice.len() {
                    break;
                }
                if field == 20 {
                    if let Some((k, v)) = parse_pb_string_pair(&slice[np..end]) {
                        if k == "last_step_index" {
                            if let Ok(idx) = v.parse::<i64>() {
                                return Some(idx);
                            }
                        }
                    }
                }
                pos = end;
            }
            5 => {
                pos = pos.checked_add(4)?;
                if pos > slice.len() {
                    break;
                }
            }
            _ => break,
        }
    }
    None
}

fn parse_pb_string_pair(buf: &[u8]) -> Option<(&str, &str)> {
    let mut pos = 0usize;
    let mut key: Option<&str> = None;
    let mut val: Option<&str> = None;
    while pos < buf.len() {
        let (tag, np) = decode_varint(buf, pos)?;
        pos = np;
        let field = tag >> 3;
        let wt = tag & 7;
        if wt != 2 {
            return None;
        }
        let (len, np2) = decode_varint(buf, pos)?;
        let end = np2.checked_add(len as usize)?;
        if end > buf.len() {
            return None;
        }
        let s = std::str::from_utf8(&buf[np2..end]).ok()?;
        if field == 1 {
            key = Some(s);
        } else if field == 2 {
            val = Some(s);
        }
        pos = end;
    }
    Some((key?, val?))
}

fn decode_varint(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut res = 0u64;
    let mut shift = 0u32;
    while pos < buf.len() && shift < 64 {
        let b = buf[pos];
        pos += 1;
        res |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some((res, pos));
        }
        shift += 7;
    }
    None
}

fn is_valid_model_version_bytes(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b':' | b'@' | b'/'))
}

fn has_known_model_prefix(s: &str) -> bool {
    let lower = s.to_lowercase();
    KNOWN_MODEL_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_standard_and_variant_models() {
        assert_eq!(
            extract_model_variant("Gemini Neon (Medium)", "gemini-4-neon"),
            None
        );
        assert_eq!(
            extract_model_variant("gemini-4-neon-medium", "gemini-4-neon"),
            None
        );
        assert_eq!(
            extract_model_variant("Gemini 4 Neon (Medium)", "gemini-4-neon-control"),
            Some(ModelVariantInfo {
                model_version: "gemini-4-neon-control".to_string(),
                variant: "control".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("Gemini Neon (High)", "gemini-4-neon-t1"),
            Some(ModelVariantInfo {
                model_version: "gemini-4-neon-t1".to_string(),
                variant: "t1".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("Gemini Carbon (High)", "gemini-4-carbon-t2"),
            Some(ModelVariantInfo {
                model_version: "gemini-4-carbon-t2".to_string(),
                variant: "t2".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("Gemini 3.7 Flash (High)", "gemini-3.7-flash-control"),
            Some(ModelVariantInfo {
                model_version: "gemini-3.7-flash-control".to_string(),
                variant: "control".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("gemini-3.8-flash-high", "gemini-3.8-flash-n"),
            Some(ModelVariantInfo {
                model_version: "gemini-3.8-flash-n".to_string(),
                variant: "n".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("Gemini 4 Argon (High)", "gemini-4-argon-trial"),
            Some(ModelVariantInfo {
                model_version: "gemini-4-argon-trial".to_string(),
                variant: "trial".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("gemini-4-hydrogen-high", "gemini-4-hydrogen-tiered-high"),
            Some(ModelVariantInfo {
                model_version: "gemini-4-hydrogen-tiered-high".to_string(),
                variant: "tiered".to_string(),
                is_reroute: false,
            })
        );
        assert_eq!(
            extract_model_variant("Claude Opus 5.5 (High)", "claude-opus-5-5-high"),
            None
        );
        assert_eq!(
            extract_model_variant("Gemini 3.5 Flash (High)", "gemini-3-flash-a"),
            Some(ModelVariantInfo {
                model_version: "gemini-3-flash-a".to_string(),
                variant: "gemini-3-flash-a".to_string(),
                is_reroute: true,
            })
        );
        assert_eq!(
            extract_model_variant("Gemini Neon (Medium)", "claude-opus-5-5-high"),
            None
        );
        assert_eq!(
            extract_model_variant("Claude Opus 5.5 (High)", "gemini-4-neon-control"),
            None
        );
    }

    fn build_pb_record(model_version: &str, step_index: Option<i64>) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x9a, 0x01, model_version.len() as u8]);
        out.extend_from_slice(model_version.as_bytes());
        if let Some(step) = step_index {
            let val = step.to_string();
            let mut kv = Vec::new();
            kv.push(0x0a);
            kv.push(b"last_step_index".len() as u8);
            kv.extend_from_slice(b"last_step_index");
            kv.push(0x12);
            kv.push(val.len() as u8);
            kv.extend_from_slice(val.as_bytes());
            out.extend_from_slice(&[0xa2, 0x01, kv.len() as u8]);
            out.extend_from_slice(&kv);
        } else {
            out.extend_from_slice(&[0xaa, 0x01, 0x04, b'N', b'e', b'o', b'n']);
        }
        out
    }

    fn build_wal_frame(page_size: usize, salt1: u32, salt2: u32, body: &[u8]) -> Vec<u8> {
        let mut frame = vec![0u8; WAL_FRAME_HEADER_SIZE + page_size];
        frame[8..12].copy_from_slice(&salt1.to_be_bytes());
        frame[12..16].copy_from_slice(&salt2.to_be_bytes());
        let copy_len = body.len().min(page_size);
        frame[WAL_FRAME_HEADER_SIZE..WAL_FRAME_HEADER_SIZE + copy_len]
            .copy_from_slice(&body[..copy_len]);
        frame
    }

    #[test]
    fn wal_scanner_ignores_stale_post_checkpoint_frames_with_old_salt() {
        let page_size = 512usize;
        let mut wal = vec![0u8; WAL_HEADER_SIZE];
        wal[0..4].copy_from_slice(&WAL_MAGIC_LE.to_be_bytes());
        wal[8..12].copy_from_slice(&(page_size as u32).to_be_bytes());
        wal[16..20].copy_from_slice(&2u32.to_be_bytes());
        wal[20..24].copy_from_slice(&99u32.to_be_bytes());

        let fresh = build_pb_record("gemini-4-neon-t1", Some(12));
        let stale = build_pb_record("claude-opus-5-5-high", Some(8));
        wal.extend_from_slice(&build_wal_frame(page_size, 2, 99, &fresh));
        wal.extend_from_slice(&build_wal_frame(page_size, 1, 88, &stale));

        let rec = scan_wal_bytes_for_model_record(&wal).unwrap();
        assert_eq!(rec.model_version, "gemini-4-neon-t1");
        assert_eq!(rec.step_index, Some(12));
    }

    #[test]
    fn picks_highest_step_index_regardless_of_btree_page_order() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&build_pb_record("gemini-4-neon-control", Some(42)));
        buf.extend_from_slice(b"---later-page-with-older-step---");
        buf.extend_from_slice(&build_pb_record("claude-opus-5-5-high", Some(10)));

        let rec = scan_buffer_for_model_record(&buf).unwrap();
        assert_eq!(rec.model_version, "gemini-4-neon-control");
        assert_eq!(rec.step_index, Some(42));
    }

    #[test]
    fn suppresses_stale_same_provider_reroute_after_model_switch() {
        assert!(is_stale_after_model_switch(
            "Gemini Neon (Medium)",
            Some(10),
            Some("Gemini Carbon (High)"),
            Some(10),
        ));
        assert!(!is_stale_after_model_switch(
            "Gemini Neon (Medium)",
            Some(11),
            Some("Gemini Carbon (High)"),
            Some(10),
        ));
        assert!(!is_stale_after_model_switch(
            "Gemini Neon (Medium)",
            Some(10),
            Some("Gemini 4 Neon (Medium)"),
            Some(10),
        ));
    }

    #[test]
    fn rejects_invalid_wal_headers_and_truncated_frames() {
        assert_eq!(scan_wal_bytes_for_model_record(b""), None);
        let mut bad_magic = vec![0u8; WAL_HEADER_SIZE + WAL_FRAME_HEADER_SIZE + 512];
        bad_magic[0..4].copy_from_slice(&0xdead_beefu32.to_be_bytes());
        assert_eq!(scan_wal_bytes_for_model_record(&bad_magic), None);
    }

    #[test]
    fn scans_latest_protobuf_model_version_in_buffer() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"junk");
        buf.extend_from_slice(&[0x9a, 0x01, 13]);
        buf.extend_from_slice(b"gemini-4-neon");
        buf.extend_from_slice(&[0xa2, 0x01, 0x04, b't', b'e', b's', b't']);
        buf.extend_from_slice(b"more-wal-frames");
        buf.extend_from_slice(&[0x9a, 0x01, 21]);
        buf.extend_from_slice(b"gemini-4-neon-control");
        buf.extend_from_slice(&[0xaa, 0x01, 0x04, b'N', b'e', b'o', b'n']);

        assert_eq!(
            scan_buffer_for_model_version(&buf).as_deref(),
            Some("gemini-4-neon-control")
        );
    }

    #[test]
    fn rejects_corrupt_or_unrecognized_buffers() {
        assert_eq!(scan_buffer_for_model_version(b""), None);
        assert_eq!(scan_buffer_for_model_version(&[0x9a, 0x01, 99, b'a']), None);
        let mut bogus = vec![0x9a, 0x01, 10];
        bogus.extend_from_slice(b"notamodel!");
        bogus.extend_from_slice(&[0xa2, 0x01]);
        assert_eq!(scan_buffer_for_model_version(&bogus), None);
    }
}
