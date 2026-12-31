use crate::paths::AppPaths;
use crate::pricing::normalize_model_family;
use agy_statusline::variant::{extract_model_variant, providers_compatible};
use anyhow::Result;
use chrono::{DateTime, Local, TimeZone, Utc};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_JSONL_LINE_BYTES: usize = 8 * 1024 * 1024;

fn file_inode(meta: &fs::Metadata) -> i64 {
    #[cfg(unix)]
    {
        meta.ino() as i64
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

fn read_line_bounded<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>, max_bytes: usize) -> std::io::Result<usize> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take_len = match newline_pos {
            Some(pos) => pos + 1,
            None => available.len(),
        };
        if total + take_len > max_bytes {
            let room = max_bytes.saturating_sub(total);
            buf.extend_from_slice(&available[..room]);
            reader.consume(take_len);
            total += take_len;
            if newline_pos.is_some() {
                return Ok(total);
            }
            loop {
                let rest = reader.fill_buf()?;
                if rest.is_empty() {
                    return Ok(total);
                }
                if let Some(pos) = rest.iter().position(|&b| b == b'\n') {
                    reader.consume(pos + 1);
                    total += pos + 1;
                    return Ok(total);
                }
                let n = rest.len();
                reader.consume(n);
                total += n;
            }
        }
        buf.extend_from_slice(&available[..take_len]);
        reader.consume(take_len);
        total += take_len;
        if newline_pos.is_some() {
            return Ok(total);
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncReport {
    pub scanned_files: usize,
    pub updated_files: usize,
    pub new_requests: usize,
    pub sessions_synced: usize,
    pub quota_rows_added: usize,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
struct FileState {
    inode: i64,
    file_size: i64,
    mtime_ns: i64,
    byte_offset: i64,
}

pub fn sync_all(conn: &mut Connection, paths: &AppPaths) -> Result<SyncReport> {
    let started = Instant::now();
    let mut report = SyncReport::default();

    report.sessions_synced = sync_sessions_metadata(conn, paths).unwrap_or(0);
    let (scanned, updated, new_reqs) = sync_transcripts(conn, paths)?;
    report.scanned_files = scanned;
    report.updated_files = updated;
    report.new_requests = new_reqs;
    let _ = sync_conversation_variants(conn, paths);
    report.quota_rows_added = sync_telemetry(conn, paths).unwrap_or(0);
    let _ = backfill_request_accounts(conn);
    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

fn sync_sessions_metadata(conn: &mut Connection, paths: &AppPaths) -> Result<usize> {
    if !paths.summaries_db.exists() {
        return Ok(0);
    }
    let db_meta = fs::metadata(&paths.summaries_db)?;
    let wal_path = PathBuf::from(format!("{}-wal", paths.summaries_db.display()));
    let wal_meta = fs::metadata(&wal_path).ok();
    let db_mtime = db_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let wal_mtime = wal_meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let combined_size = (db_meta.len() as i64).saturating_add(wal_meta.map(|m| m.len() as i64).unwrap_or(0));
    let combined_mtime = db_mtime.max(wal_mtime);
    let db_inode = file_inode(&db_meta);
    let key = paths.summaries_db.to_string_lossy().to_string();
    let prev_states = load_indexed_states(conn, "summaries_db")?;
    if let Some(st) = prev_states.get(&key) {
        if st.inode == db_inode && st.file_size == combined_size && st.mtime_ns == combined_mtime {
            return Ok(0);
        }
    }
    let src = Connection::open_with_flags(
        &paths.summaries_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let mut stmt = src.prepare(
        "SELECT conversation_id, title, workspace_uris, agent_name, parent_conversation_id, nesting_depth, status, step_count, last_modified_time FROM conversation_summaries",
    )?;

    struct RawSession {
        conversation_id: String,
        title: String,
        workspace_path: String,
        project_name: String,
        agent_name: String,
        parent_conversation_id: String,
        nesting_depth: i64,
        status: String,
        step_count: i64,
        last_modified_ts: i64,
    }

    let mut rows_vec = Vec::new();
    let mut parent_map: HashMap<String, String> = HashMap::new();

    let iter = stmt.query_map([], |row| {
        let cid: String = row.get(0)?;
        let title: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let ws_raw: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        let agent_name: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
        let parent_id: String = row.get::<_, Option<String>>(4)?.unwrap_or_default();
        let nesting_depth: i64 = row.get::<_, Option<i64>>(5)?.unwrap_or(0);
        let status: String = row.get::<_, Option<String>>(6)?.unwrap_or_default();
        let step_count: i64 = row.get::<_, Option<i64>>(7)?.unwrap_or(0);
        let lm_raw: String = row.get::<_, Option<String>>(8)?.unwrap_or_default();
        Ok((
            cid,
            title,
            ws_raw,
            agent_name,
            parent_id,
            nesting_depth,
            status,
            step_count,
            lm_raw,
        ))
    })?;

    for item in iter.flatten() {
        let (cid, title, ws_raw, agent_name, parent_id, nesting_depth, status, step_count, lm_raw) =
            item;
        let (workspace_path, project_name) = parse_workspace_uris(&ws_raw);
        let last_modified_ts = parse_timestamp_str(&lm_raw).unwrap_or(0);
        if !parent_id.is_empty() {
            parent_map.insert(cid.clone(), parent_id.clone());
        }
        rows_vec.push(RawSession {
            conversation_id: cid,
            title,
            workspace_path,
            project_name,
            agent_name,
            parent_conversation_id: parent_id,
            nesting_depth,
            status,
            step_count,
            last_modified_ts,
        });
    }

    let tx = conn.transaction()?;
    {
        let mut upsert = tx.prepare(
            "INSERT INTO sessions (
                conversation_id, title, workspace_path, project_name, agent_name,
                parent_conversation_id, root_conversation_id, nesting_depth, status, step_count, last_modified_ts
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(conversation_id) DO UPDATE SET
                title = excluded.title,
                workspace_path = excluded.workspace_path,
                project_name = excluded.project_name,
                agent_name = excluded.agent_name,
                parent_conversation_id = excluded.parent_conversation_id,
                root_conversation_id = excluded.root_conversation_id,
                nesting_depth = excluded.nesting_depth,
                status = excluded.status,
                step_count = excluded.step_count,
                last_modified_ts = excluded.last_modified_ts",
        )?;

        for s in &rows_vec {
            let root_id = resolve_root(&s.conversation_id, &parent_map);
            upsert.execute(params![
                s.conversation_id,
                s.title,
                s.workspace_path,
                s.project_name,
                s.agent_name,
                s.parent_conversation_id,
                root_id,
                s.nesting_depth,
                s.status,
                s.step_count,
                s.last_modified_ts,
            ])?;
        }
        tx.execute(
            "INSERT INTO indexed_files (path, kind, inode, file_size, mtime_ns, byte_offset, updated_at)
             VALUES (?1, 'summaries_db', ?2, ?3, ?4, 0, ?5)
             ON CONFLICT(path) DO UPDATE SET
                inode = excluded.inode,
                file_size = excluded.file_size,
                mtime_ns = excluded.mtime_ns,
                updated_at = excluded.updated_at",
            params![key, db_inode, combined_size, combined_mtime, now_unix_secs()],
        )?;
    }
    tx.commit()?;
    Ok(rows_vec.len())
}

fn resolve_root(cid: &str, parent_map: &HashMap<String, String>) -> String {
    let mut cur = cid;
    for _ in 0..16 {
        match parent_map.get(cur) {
            Some(p) if !p.is_empty() && p != cur => cur = p.as_str(),
            _ => break,
        }
    }
    cur.to_string()
}

fn parse_workspace_uris(raw: &str) -> (String, String) {
    let first_uri = serde_json::from_str::<Vec<String>>(raw)
        .ok()
        .and_then(|v| v.into_iter().next())
        .unwrap_or_else(|| raw.trim().to_string());

    let cleaned = first_uri
        .strip_prefix("file://")
        .unwrap_or(&first_uri)
        .trim_end_matches('/')
        .to_string();

    if cleaned.is_empty() {
        return (String::new(), "(unassigned)".to_string());
    }

    let project_name = Path::new(&cleaned)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&cleaned)
        .to_string();

    (cleaned, project_name)
}

fn sync_transcripts(conn: &mut Connection, paths: &AppPaths) -> Result<(usize, usize, usize)> {
    if !paths.brain_dir.exists() {
        return Ok((0, 0, 0));
    }

    let existing_states = load_indexed_states(conn, "transcript")?;
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();

    if let Ok(entries) = fs::read_dir(&paths.brain_dir) {
        for entry in entries.flatten() {
            let conv_id = entry.file_name().to_string_lossy().to_string();
            let transcript_path = entry
                .path()
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            if transcript_path.is_file() {
                candidates.push((conv_id, transcript_path));
            }
        }
    }

    let scanned = candidates.len();
    let mut updated_files = 0usize;
    let mut new_requests = 0usize;
    let now_unix = now_unix_secs();

    for (conv_id, file_path) in candidates {
        let Ok(mut file) = File::open(&file_path) else {
            continue;
        };
        let Ok(meta) = file.metadata() else {
            continue;
        };
        let inode = file_inode(&meta);
        let file_size = meta.len() as i64;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);

        let path_str = file_path.to_string_lossy().to_string();
        let prev = existing_states.get(&path_str);

        if let Some(st) = prev {
            if st.inode == inode && st.file_size == file_size && st.mtime_ns == mtime_ns {
                continue;
            }
        }

        let mut start_offset = prev
            .filter(|st| st.inode == inode && st.byte_offset <= file_size)
            .map(|st| st.byte_offset)
            .unwrap_or(0);

        if start_offset > 0 && file.seek(SeekFrom::Start(start_offset as u64)).is_err() {
            start_offset = 0;
            let _ = file.seek(SeekFrom::Start(0));
        }

        let mut reader = BufReader::new(file);
        let mut raw_buf = Vec::new();
        let mut cursor = start_offset as u64;
        let mut parsed_reqs = Vec::new();
        let mut parsed_tools = Vec::new();
        let mut failed_after_step: Vec<(i64, usize)> = Vec::new();
        let mut last_planner_step: Option<(i64, usize)> = None;
        let mut pending_tool_idx = 0usize;

        while let Ok(bytes_read) =
            read_line_bounded(&mut reader, &mut raw_buf, MAX_JSONL_LINE_BYTES)
        {
            if bytes_read == 0 {
                break;
            }
            let ends_with_nl = raw_buf.ends_with(b"\n");
            let line = String::from_utf8_lossy(&raw_buf);
            let trimmed = line.trim();
            if trimmed.is_empty() {
                if ends_with_nl {
                    cursor += bytes_read as u64;
                }
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
                if !ends_with_nl {
                    break;
                }
                cursor += bytes_read as u64;
                continue;
            };
            cursor += bytes_read as u64;

            let entry_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
            if entry_type == "PLANNER_RESPONSE" {
                let step_index = obj.get("step_index").and_then(Value::as_i64).unwrap_or(-1);
                if step_index < 0 {
                    continue;
                }
                let created_at = obj
                    .get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let created_ts = parse_timestamp_str(&created_at).unwrap_or(0);
                let (day_key, hour_key) = local_date_keys(created_ts);

                let model = obj
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let model_family = if model.is_empty() {
                    String::new()
                } else {
                    normalize_model_family(&model)
                };

                let input_tokens = obj
                    .get("input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let cache_read_tokens = obj
                    .get("cache_read_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let output_tokens = obj
                    .get("output_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let total_tokens = input_tokens
                    .saturating_add(cache_read_tokens)
                    .saturating_add(output_tokens);
                let has_tokens = i64::from(total_tokens > 0);

                let status = obj
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let error_text = obj
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(240)
                    .collect::<String>();
                let has_thinking = i64::from(
                    obj.get("thinking")
                        .and_then(Value::as_str)
                        .map(|s| !s.is_empty())
                        .unwrap_or(false),
                );

                let mut tool_names: Vec<String> = Vec::new();
                if let Some(tcs) = obj.get("tool_calls").and_then(Value::as_array) {
                    for (idx, tc) in tcs.iter().enumerate() {
                        let name = tc
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_string();
                        let args_preview = tc
                            .get("args")
                            .map(|v| {
                                let raw = v.to_string();
                                raw.chars().take(160).collect::<String>()
                            })
                            .unwrap_or_default();
                        tool_names.push(name.clone());
                        parsed_tools.push((step_index, idx as i64, created_ts, name, args_preview));
                    }
                }
                let tool_count = tool_names.len() as i64;
                let tools_json =
                    serde_json::to_string(&tool_names).unwrap_or_else(|_| "[]".to_string());

                last_planner_step = if tool_count > 0 {
                    Some((step_index, tool_count as usize))
                } else {
                    None
                };
                pending_tool_idx = 0;

                parsed_reqs.push((
                    step_index,
                    created_at,
                    created_ts,
                    day_key,
                    hour_key,
                    model,
                    model_family,
                    input_tokens,
                    cache_read_tokens,
                    output_tokens,
                    total_tokens,
                    has_tokens,
                    tool_count,
                    tools_json,
                    has_thinking,
                    status,
                    error_text,
                ));
            } else if entry_type == "GENERIC" {
                if let Some((p_step, total_tc)) = last_planner_step {
                    if pending_tool_idx < total_tc {
                        let exit_nonzero = obj
                            .get("exit_code")
                            .and_then(Value::as_i64)
                            .map(|c| c != 0)
                            .unwrap_or(false);
                        let has_err = obj
                            .get("error")
                            .and_then(Value::as_str)
                            .map(|s| !s.trim().is_empty())
                            .unwrap_or(false);
                        if exit_nonzero || has_err {
                            failed_after_step.push((p_step, pending_tool_idx));
                        }
                        pending_tool_idx += 1;
                    }
                }
            }
        }

        let tx = conn.transaction()?;
        {
            if start_offset == 0 && prev.is_some() {
                tx.execute(
                    "DELETE FROM requests WHERE conversation_id = ?1",
                    params![conv_id],
                )?;
                tx.execute(
                    "DELETE FROM request_tools WHERE conversation_id = ?1",
                    params![conv_id],
                )?;
            }

            let mut req_stmt = tx.prepare(
                "INSERT INTO requests (
                    conversation_id, step_index, created_at, created_ts, day_key, hour_key,
                    model, model_family, input_tokens, cache_read_tokens, output_tokens,
                    total_tokens, has_tokens, tool_count, tools_json, has_thinking, status, error_text
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
                ON CONFLICT(conversation_id, step_index) DO UPDATE SET
                    created_at = excluded.created_at,
                    created_ts = excluded.created_ts,
                    day_key = excluded.day_key,
                    hour_key = excluded.hour_key,
                    model = CASE WHEN excluded.model != '' THEN excluded.model ELSE requests.model END,
                    model_family = CASE WHEN excluded.model_family != '' THEN excluded.model_family ELSE requests.model_family END,
                    input_tokens = MAX(excluded.input_tokens, requests.input_tokens),
                    cache_read_tokens = MAX(excluded.cache_read_tokens, requests.cache_read_tokens),
                    output_tokens = MAX(excluded.output_tokens, requests.output_tokens),
                    total_tokens = MAX(excluded.total_tokens, requests.total_tokens),
                    has_tokens = MAX(excluded.has_tokens, requests.has_tokens),
                    tool_count = excluded.tool_count,
                    tools_json = excluded.tools_json,
                    has_thinking = excluded.has_thinking,
                    status = excluded.status,
                    error_text = excluded.error_text",
            )?;

            for r in &parsed_reqs {
                req_stmt.execute(params![
                    conv_id, r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9, r.10, r.11, r.12,
                    r.13, r.14, r.15, r.16
                ])?;
            }

            let mut tool_stmt = tx.prepare(
                "INSERT INTO request_tools (
                    conversation_id, step_index, tool_idx, created_ts, tool_name, args_preview, is_error
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)
                ON CONFLICT(conversation_id, step_index, tool_idx) DO UPDATE SET
                    tool_name = excluded.tool_name,
                    args_preview = excluded.args_preview",
            )?;

            for t in &parsed_tools {
                tool_stmt.execute(params![conv_id, t.0, t.1, t.2, t.3, t.4])?;
            }

            if !failed_after_step.is_empty() {
                let mut err_stmt = tx.prepare(
                    "UPDATE request_tools SET is_error = 1 WHERE conversation_id = ?1 AND step_index = ?2 AND tool_idx = ?3",
                )?;
                for (p_step, t_idx) in failed_after_step {
                    err_stmt.execute(params![conv_id, p_step, t_idx as i64])?;
                }
            }

            tx.execute(
                "INSERT OR IGNORE INTO sessions (conversation_id, title, workspace_path, project_name, root_conversation_id)
                 VALUES (?1, '', '', '(unassigned)', ?1)",
                params![conv_id],
            )?;

            tx.execute(
                "INSERT INTO indexed_files (path, kind, inode, file_size, mtime_ns, byte_offset, updated_at)
                 VALUES (?1, 'transcript', ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(path) DO UPDATE SET
                    inode = excluded.inode,
                    file_size = excluded.file_size,
                    mtime_ns = excluded.mtime_ns,
                    byte_offset = excluded.byte_offset,
                    updated_at = excluded.updated_at",
                params![path_str, inode, file_size, mtime_ns, cursor as i64, now_unix],
            )?;
        }
        tx.commit()?;

        updated_files += 1;
        new_requests += parsed_reqs.len();
    }

    Ok((scanned, updated_files, new_requests))
}

fn sync_telemetry(conn: &mut Connection, paths: &AppPaths) -> Result<usize> {
    if !paths.telemetry_log.is_file() {
        return Ok(0);
    }
    let mut file = File::open(&paths.telemetry_log)?;
    let meta = file.metadata()?;
    let inode = file_inode(&meta);
    let file_size = meta.len() as i64;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);

    let path_str = paths.telemetry_log.to_string_lossy().to_string();
    let states = load_indexed_states(conn, "telemetry")?;
    let prev = states.get(&path_str);
    if let Some(st) = prev {
        if st.inode == inode && st.file_size == file_size && st.mtime_ns == mtime_ns {
            return Ok(0);
        }
    }

    let start_offset = prev
        .filter(|st| st.inode == inode && st.byte_offset <= file_size)
        .map(|st| st.byte_offset)
        .unwrap_or(0);

    file.seek(SeekFrom::Start(start_offset as u64))?;
    let mut reader = BufReader::new(file);
    let mut raw_buf = Vec::new();
    let mut cursor = start_offset as u64;
    let mut rows = Vec::new();
    let mut account_rows = Vec::new();

    loop {
        let bytes_read = read_line_bounded(&mut reader, &mut raw_buf, MAX_JSONL_LINE_BYTES)?;
        if bytes_read == 0 {
            break;
        }
        let ends_with_nl = raw_buf.ends_with(b"\n");
        let line = String::from_utf8_lossy(&raw_buf);
        let Ok(obj) = serde_json::from_str::<Value>(line.trim()) else {
            if !ends_with_nl {
                break;
            }
            cursor += bytes_read as u64;
            continue;
        };
        cursor += bytes_read as u64;
        let ts = obj.get("ts").and_then(Value::as_i64).unwrap_or(0);
        let conv_id = obj
            .get("conversation_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let email = obj
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let plan_tier = obj
            .get("plan_tier")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let cc = obj
            .get("cache_creation_input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0);

        if !email.is_empty() && ts > 0 {
            account_rows.push((ts, conv_id.clone(), email.clone(), plan_tier.clone()));
        }

        if let Some(qmap) = obj.get("quota").and_then(Value::as_object) {
            for (pool, item) in qmap {
                let Some(frac) = item.get("remaining_fraction").and_then(Value::as_f64) else {
                    continue;
                };
                let reset_time = item
                    .get("reset_time")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let reset_in = item
                    .get("reset_in_seconds")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                rows.push((
                    ts,
                    conv_id.clone(),
                    email.clone(),
                    model.clone(),
                    plan_tier.clone(),
                    cc,
                    pool.clone(),
                    frac,
                    reset_time,
                    reset_in,
                ));
            }
        }
    }

    let now_unix = now_unix_secs();
    let tx = conn.transaction()?;
    {
        let mut ins = tx.prepare(
            "INSERT OR IGNORE INTO quota_snapshots (
                ts, conversation_id, account_email, model, plan_tier, cache_creation_input_tokens,
                pool, remaining_fraction, reset_time, reset_in_seconds
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for r in &rows {
            ins.execute(params![r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9])?;
        }
        let mut acc_ins = tx.prepare(
            "INSERT OR IGNORE INTO account_events (ts, conversation_id, account_email, plan_tier)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for a in &account_rows {
            acc_ins.execute(params![a.0, a.1, a.2, a.3])?;
        }
        tx.execute(
            "INSERT INTO indexed_files (path, kind, inode, file_size, mtime_ns, byte_offset, updated_at)
             VALUES (?1, 'telemetry', ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET
                inode = excluded.inode,
                file_size = excluded.file_size,
                mtime_ns = excluded.mtime_ns,
                byte_offset = excluded.byte_offset,
                updated_at = excluded.updated_at",
            params![path_str, inode, file_size, mtime_ns, cursor as i64, now_unix],
        )?;
    }
    tx.commit()?;
    Ok(rows.len())
}

fn backfill_request_accounts(conn: &mut Connection) -> Result<usize> {
    let min_ts: Option<i64> = conn
        .query_row("SELECT MIN(ts) FROM account_events", [], |r| r.get(0))
        .ok()
        .flatten();
    let Some(first_event_ts) = min_ts else {
        return Ok(0);
    };

    let updated = conn.execute(
        "UPDATE requests
         SET account_email = COALESCE(
             (SELECT ae.account_email
              FROM account_events ae
              WHERE ae.conversation_id = requests.conversation_id
                AND ae.ts <= requests.created_ts + 30
              ORDER BY ae.ts DESC, ae.id DESC
              LIMIT 1),
             (SELECT ae.account_email
              FROM account_events ae
              WHERE ae.ts <= requests.created_ts + 30
              ORDER BY ae.ts DESC, ae.id DESC
              LIMIT 1),
             ''
         )
         WHERE account_email = '' AND created_ts >= ?1 - 30",
        params![first_event_ts],
    )?;
    Ok(updated)
}

fn load_indexed_states(conn: &Connection, kind: &str) -> Result<HashMap<String, FileState>> {
    let mut stmt = conn.prepare(
        "SELECT path, inode, file_size, mtime_ns, byte_offset FROM indexed_files WHERE kind = ?1",
    )?;
    let mut map = HashMap::new();
    let rows = stmt.query_map(params![kind], |row| {
        Ok((
            row.get::<_, String>(0)?,
            FileState {
                inode: row.get(1)?,
                file_size: row.get(2)?,
                mtime_ns: row.get(3)?,
                byte_offset: row.get(4)?,
            },
        ))
    })?;
    for item in rows.flatten() {
        map.insert(item.0, item.1);
    }
    Ok(map)
}

pub fn parse_timestamp_str(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(Utc.from_utc_datetime(&naive).timestamp());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(Utc.from_utc_datetime(&naive).timestamp());
    }
    None
}

fn local_date_keys(ts: i64) -> (String, String) {
    if ts <= 0 {
        return (String::new(), String::new());
    }
    let dt = Local
        .timestamp_opt(ts, 0)
        .single()
        .unwrap_or_else(Local::now);
    (
        dt.format("%Y-%m-%d").to_string(),
        dt.format("%Y-%m-%d %H:00").to_string(),
    )
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn sync_conversation_variants(conn: &mut Connection, paths: &AppPaths) -> Result<usize> {
    if !paths.conversations_dir.exists() {
        return Ok(0);
    }

    let existing_states = load_indexed_states(conn, "conv_db")?;
    let mut tracked_cids: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT DISTINCT conversation_id FROM requests")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for cid in rows.flatten() {
            tracked_cids.insert(cid);
        }
    }
    if tracked_cids.is_empty() {
        return Ok(0);
    }

    let mut pending_updates: Vec<(String, i64, String, String)> = Vec::new();
    let mut updated_states: Vec<(String, i64, i64, i64)> = Vec::new();

    for cid in &tracked_cids {
        let db_path = paths.conversations_dir.join(format!("{cid}.db"));
        let Ok(db_meta) = fs::metadata(&db_path) else {
            continue;
        };
        let inode = file_inode(&db_meta);
        let mut combined_size = db_meta.len() as i64;
        let mut combined_mtime = db_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);

        let wal_path = paths.conversations_dir.join(format!("{cid}.db-wal"));
        if let Ok(wal_meta) = fs::metadata(&wal_path) {
            combined_size = combined_size.saturating_add(wal_meta.len() as i64);
            let wal_mtime = wal_meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            combined_mtime = combined_mtime.max(wal_mtime);
        }

        let path_str = db_path.to_string_lossy().to_string();
        if let Some(st) = existing_states.get(&path_str) {
            if st.inode == inode && st.file_size == combined_size && st.mtime_ns == combined_mtime {
                continue;
            }
        }

        let Some((step_versions, fallback_version, has_multiple_versions)) =
            read_conv_db_model_versions(&db_path)
        else {
            updated_states.push((path_str, inode, combined_size, combined_mtime));
            continue;
        };

        let mut req_rows: Vec<(i64, String)> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT step_index, model FROM requests WHERE conversation_id = ?1 ORDER BY step_index ASC",
            )?;
            let iter = stmt.query_map(params![cid], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for item in iter.flatten() {
                req_rows.push(item);
            }
        }

        for (step_idx, model) in req_rows {
            let exact_mv = step_versions
                .get(&step_idx)
                .filter(|mv| providers_compatible(&model, mv))
                .or_else(|| {
                    step_versions
                        .get(&(step_idx - 1))
                        .filter(|mv| providers_compatible(&model, mv))
                })
                .or_else(|| {
                    step_versions
                        .get(&(step_idx + 1))
                        .filter(|mv| providers_compatible(&model, mv))
                });

            let (model_version, variant) = if let Some(mv) = exact_mv {
                let var = extract_model_variant(&model, mv)
                    .filter(|v| !v.is_reroute || !has_multiple_versions)
                    .map(|v| v.variant)
                    .unwrap_or_default();
                (mv.clone(), var)
            } else if !has_multiple_versions {
                let Some(mv) = fallback_version
                    .as_ref()
                    .filter(|mv| providers_compatible(&model, mv))
                else {
                    continue;
                };
                let var = extract_model_variant(&model, mv)
                    .filter(|v| !v.is_reroute)
                    .map(|v| v.variant)
                    .unwrap_or_default();
                (mv.clone(), var)
            } else {
                continue;
            };
            pending_updates.push((cid.clone(), step_idx, model_version, variant));
        }

        updated_states.push((path_str, inode, combined_size, combined_mtime));
    }

    if pending_updates.is_empty() && updated_states.is_empty() {
        return Ok(0);
    }

    let now_unix = now_unix_secs();
    let tx = conn.transaction()?;
    {
        let mut upd = tx.prepare(
            "UPDATE requests SET model_version = ?1, model_variant = ?2
             WHERE conversation_id = ?3 AND step_index = ?4",
        )?;
        for (cid, step_idx, mv, variant) in &pending_updates {
            upd.execute(params![mv, variant, cid, step_idx])?;
        }

        let mut idx_upd = tx.prepare(
            "INSERT INTO indexed_files (path, kind, inode, file_size, mtime_ns, byte_offset, updated_at)
             VALUES (?1, 'conv_db', ?2, ?3, ?4, 0, ?5)
             ON CONFLICT(path) DO UPDATE SET
                inode = excluded.inode,
                file_size = excluded.file_size,
                mtime_ns = excluded.mtime_ns,
                updated_at = excluded.updated_at",
        )?;
        for (path_str, inode, size, mtime) in &updated_states {
            idx_upd.execute(params![path_str, inode, size, mtime, now_unix])?;
        }
    }
    tx.commit()?;
    Ok(pending_updates.len())
}

fn read_conv_db_model_versions(
    db_path: &Path,
) -> Option<(HashMap<i64, String>, Option<String>, bool)> {
    let conv_conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conv_conn.busy_timeout(Duration::from_millis(200));
    let mut stmt = conv_conn
        .prepare("SELECT data FROM gen_metadata ORDER BY idx ASC")
        .ok()?;
    let rows = stmt.query_map([], |r| r.get::<_, Vec<u8>>(0)).ok()?;

    let mut by_step: HashMap<i64, String> = HashMap::new();
    let mut latest: Option<String> = None;
    let mut distinct_versions: HashSet<String> = HashSet::new();

    for blob in rows.flatten() {
        let (mv, step_idx) = parse_gen_metadata_blob(&blob);
        if let Some(version) = mv {
            distinct_versions.insert(version.clone());
            if let Some(step) = step_idx {
                by_step.insert(step, version.clone());
            }
            latest = Some(version);
        }
    }

    if latest.is_none() && by_step.is_empty() {
        None
    } else {
        Some((by_step, latest, distinct_versions.len() > 1))
    }
}

pub fn parse_gen_metadata_blob(blob: &[u8]) -> (Option<String>, Option<i64>) {
    let mut pos = 0usize;
    while pos < blob.len() {
        let Some((tag, next_pos)) = decode_pb_varint(blob, pos) else {
            break;
        };
        pos = next_pos;
        let field = tag >> 3;
        let wt = tag & 7;
        match wt {
            0 => {
                let Some((_, np)) = decode_pb_varint(blob, pos) else {
                    break;
                };
                pos = np;
            }
            1 => {
                if pos + 8 > blob.len() {
                    break;
                }
                pos += 8;
            }
            2 => {
                let Some((len, np)) = decode_pb_varint(blob, pos) else {
                    break;
                };
                let end = np.saturating_add(len as usize);
                if end > blob.len() {
                    break;
                }
                if field == 1 {
                    return parse_gen_metadata_inner(&blob[np..end]);
                }
                pos = end;
            }
            5 => {
                if pos + 4 > blob.len() {
                    break;
                }
                pos += 4;
            }
            _ => break,
        }
    }
    (None, None)
}

fn parse_gen_metadata_inner(buf: &[u8]) -> (Option<String>, Option<i64>) {
    let mut pos = 0usize;
    let mut model_version: Option<String> = None;
    let mut last_step_index: Option<i64> = None;

    while pos < buf.len() {
        let Some((tag, next_pos)) = decode_pb_varint(buf, pos) else {
            break;
        };
        pos = next_pos;
        let field = tag >> 3;
        let wt = tag & 7;
        match wt {
            0 => {
                let Some((_, np)) = decode_pb_varint(buf, pos) else {
                    break;
                };
                pos = np;
            }
            1 => {
                if pos + 8 > buf.len() {
                    break;
                }
                pos += 8;
            }
            2 => {
                let Some((len, np)) = decode_pb_varint(buf, pos) else {
                    break;
                };
                let end = np.saturating_add(len as usize);
                if end > buf.len() {
                    break;
                }
                let slice = &buf[np..end];
                if field == 19 {
                    if let Ok(s) = std::str::from_utf8(slice) {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            model_version = Some(trimmed.to_string());
                        }
                    }
                } else if field == 20 {
                    if let Some((k, v)) = parse_pb_string_pair(slice) {
                        if k == "last_step_index" {
                            if let Ok(idx) = v.parse::<i64>() {
                                last_step_index = Some(idx);
                            }
                        }
                    }
                }
                pos = end;
            }
            5 => {
                if pos + 4 > buf.len() {
                    break;
                }
                pos += 4;
            }
            _ => break,
        }
    }

    (model_version, last_step_index)
}

fn parse_pb_string_pair(buf: &[u8]) -> Option<(&str, &str)> {
    let mut pos = 0usize;
    let mut key: Option<&str> = None;
    let mut val: Option<&str> = None;
    while pos < buf.len() {
        let (tag, np) = decode_pb_varint(buf, pos)?;
        pos = np;
        let field = tag >> 3;
        let wt = tag & 7;
        if wt != 2 {
            return None;
        }
        let (len, np2) = decode_pb_varint(buf, pos)?;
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

fn decode_pb_varint(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_ld(field: u64, data: &[u8], out: &mut Vec<u8>) {
        encode_varint((field << 3) | 2, out);
        encode_varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    #[test]
    fn parses_gen_metadata_model_version_and_step_index() {
        let mut kv = Vec::new();
        encode_ld(1, b"last_step_index", &mut kv);
        encode_ld(2, b"42", &mut kv);

        let mut inner = Vec::new();
        encode_ld(19, b"gemini-4-neon-control", &mut inner);
        encode_ld(20, &kv, &mut inner);

        let mut outer = Vec::new();
        encode_ld(1, &inner, &mut outer);

        let (mv, step) = parse_gen_metadata_blob(&outer);
        assert_eq!(mv.as_deref(), Some("gemini-4-neon-control"));
        assert_eq!(step, Some(42));
    }
}
