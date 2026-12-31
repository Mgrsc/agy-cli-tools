use crate::payload::Payload;
use serde_json::{json, Map, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

const STATE_FILE: &str = "agy-stats-telemetry.state";
const LOG_FILE: &str = "agy-stats-telemetry.jsonl";
const MAX_TELEMETRY_LOG_BYTES: u64 = 32 * 1024 * 1024;

pub fn record_if_changed(payload: &Payload, cli_dir: &Path, now_ts: f64) {
    let Some(snapshot) = extract_snapshot(payload) else {
        return;
    };

    let state_path = cli_dir.join(STATE_FILE);
    if let Ok(prev) = fs::read_to_string(&state_path) {
        if prev.trim() == snapshot.fingerprint {
            return;
        }
    }

    let log_path = cli_dir.join(LOG_FILE);
    if fs::metadata(&log_path)
        .map(|m| m.len() >= MAX_TELEMETRY_LOG_BYTES)
        .unwrap_or(false)
    {
        let rotated = cli_dir.join(format!("{LOG_FILE}.1"));
        let _ = fs::rename(&log_path, &rotated);
    }

    let fingerprint = snapshot.fingerprint.clone();
    let record = snapshot.into_record(payload, now_ts);
    let Ok(line) = serde_json::to_string(&record) else {
        return;
    };
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let Ok(mut file) = opts.open(&log_path) else {
        return;
    };
    if writeln!(file, "{line}").is_ok() {
        let _ = fs::write(&state_path, fingerprint);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&state_path, fs::Permissions::from_mode(0o600));
        }
    }
}

struct TelemetrySnapshot<'a> {
    fingerprint: String,
    conv_id: &'a str,
    email: &'a str,
    cache_creation: u64,
    quota_entries: Vec<(String, f64, Option<String>, Option<u64>)>,
}

impl<'a> TelemetrySnapshot<'a> {
    fn into_record(self, payload: &Payload, now_ts: f64) -> Value {
        let mut quota_json = Map::new();
        for (key, frac, rt, rs) in self.quota_entries {
            let mut obj = Map::new();
            obj.insert("remaining_fraction".to_string(), json!(frac));
            if let Some(rt) = rt {
                obj.insert("reset_time".to_string(), json!(rt));
            }
            if let Some(rs) = rs {
                obj.insert("reset_in_seconds".to_string(), json!(rs));
            }
            quota_json.insert(key, Value::Object(obj));
        }
        let model_id = payload
            .model
            .as_ref()
            .and_then(|m| {
                m.as_str()
                    .or_else(|| m.get("id").and_then(Value::as_str))
                    .or_else(|| m.get("display_name").and_then(Value::as_str))
            })
            .unwrap_or("");
        json!({
            "ts": now_ts as i64,
            "conversation_id": self.conv_id,
            "email": self.email,
            "model": model_id,
            "plan_tier": payload.plan_tier,
            "cache_creation_input_tokens": self.cache_creation,
            "quota": Value::Object(quota_json),
        })
    }
}

fn extract_snapshot<'a>(payload: &'a Payload) -> Option<TelemetrySnapshot<'a>> {
    let mut quota_entries: Vec<(String, f64, Option<String>, Option<u64>)> = Vec::new();
    let mut fp_entries: Vec<(String, i64, Option<&str>)> = Vec::new();

    if let Some(quota) = &payload.quota {
        let mut keys: Vec<&String> = quota.keys().collect();
        keys.sort();
        for key in keys {
            let item = &quota[key];
            if item.disabled.unwrap_or(false) {
                continue;
            }
            if let Some(frac) = item.remaining_fraction {
                let scaled = (frac * 10000.0).round() as i64;
                fp_entries.push((key.clone(), scaled, item.reset_time.as_deref()));
                quota_entries.push((
                    key.clone(),
                    frac,
                    item.reset_time.clone(),
                    item.reset_in_seconds,
                ));
            }
        }
    }

    let cache_creation = payload
        .context_window
        .as_ref()
        .and_then(|cw| cw.current_usage.as_ref())
        .and_then(|u| u.cache_creation_input_tokens)
        .unwrap_or(0);

    let email = payload.email.as_deref().map(str::trim).unwrap_or("");

    if quota_entries.is_empty() && cache_creation == 0 && email.is_empty() {
        return None;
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
        })
        .unwrap_or("");

    let mut fp_parts: Vec<String> = Vec::with_capacity(fp_entries.len() + 5);
    fp_parts.push("v2".to_string());
    fp_parts.push(format!("e:{email}"));
    fp_parts.push(format!("c:{conv_id}"));
    for (k, scaled, rt) in &fp_entries {
        fp_parts.push(format!("{k}:{scaled}:{}", rt.unwrap_or("")));
    }
    if cache_creation > 0 {
        fp_parts.push(format!("cc:{cache_creation}"));
    }

    Some(TelemetrySnapshot {
        fingerprint: fp_parts.join("|"),
        conv_id,
        email,
        cache_creation,
        quota_entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn deduplicates_identical_snapshots_and_tracks_account_switch() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("agy_statusline_telemetry_{nanos}"));
        fs::create_dir_all(&dir).unwrap();

        let p1: Payload = serde_json::from_str(
            r#"{"conversation_id":"c1","email":"a@example.com","model":{"id":"gemini-4-neon-medium"},"quota":{"gemini-5h":{"remaining_fraction":0.85,"reset_time":"2026-12-18T12:00:00Z","reset_in_seconds":3600},"3p-5h":{"remaining_fraction":1.0,"disabled":true}}}"#,
        )
        .unwrap();

        record_if_changed(&p1, &dir, 1700000000.0);
        record_if_changed(&p1, &dir, 1700000010.0);
        assert_eq!(
            fs::read_to_string(dir.join(LOG_FILE))
                .unwrap()
                .lines()
                .count(),
            1
        );

        let p2: Payload = serde_json::from_str(
            r#"{"conversation_id":"c1","email":"b@example.com","model":{"id":"gemini-4-neon-medium"},"quota":{"gemini-5h":{"remaining_fraction":0.85,"reset_time":"2026-12-18T12:00:00Z","reset_in_seconds":3590}}}"#,
        )
        .unwrap();
        record_if_changed(&p2, &dir, 1700000020.0);
        assert_eq!(
            fs::read_to_string(dir.join(LOG_FILE))
                .unwrap()
                .lines()
                .count(),
            2
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
