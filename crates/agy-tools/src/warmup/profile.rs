use crate::warmup::config::WarmupConfig;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, FixedOffset, NaiveDate, Timelike, Weekday};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

const FIVE_HOUR_MINUTES: u16 = 300;
const MIN_ACTIVE_DAY_REQUESTS: usize = 3;
const CLUSTER_WINDOW_SECS: i64 = 15 * 60;
const RECENCY_HALF_LIFE_DAYS: f64 = 14.0;
const HIGH_CONFIDENCE_DAYS: usize = 10;
const MEDIUM_CONFIDENCE_DAYS: usize = 4;
const LOW_CONFIDENCE_DAYS: usize = 3;
const WORK_START_QUANTILE: f64 = 0.35;
const WORK_END_QUANTILE: f64 = 0.80;

const BURN_START_MIN_FRAC: f64 = 0.80;
const BURN_START_MAX_FRAC: f64 = 0.999;
const BURN_RESET_JUMP_MIN: f64 = 0.30;
const BURN_EXHAUSTED_MAX_FRAC: f64 = 0.05;
const BURN_MAX_EPISODE_SECS: i64 = 330 * 60;
const BURN_MIN_DURATION_MIN: u16 = 15;
const BURN_MAX_DURATION_MIN: u16 = 285;
const MIN_BURN_EPISODES: usize = 3;
const CLAMP_BURN_MIN: u16 = 90;
const CLAMP_BURN_MAX: u16 = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileConfidence {
    High,
    Medium,
    Low,
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayBucketStats {
    pub sample_days: usize,
    pub work_start_min: u16,
    pub work_end_min: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkProfile {
    pub lookback_days: u32,
    pub total_active_days: usize,
    pub weekday: Option<DayBucketStats>,
    pub weekend: Option<DayBucketStats>,
    pub all_days: Option<DayBucketStats>,
    pub weekday_confidence: ProfileConfidence,
    pub weekend_confidence: ProfileConfidence,
    pub measured_burn_minutes: Option<u16>,
    pub clamped_burn_minutes: Option<u16>,
    pub burn_episodes: usize,
    pub effective_lead_minutes: u16,
    pub last_activity_ts: Option<i64>,
    pub idle_days: Option<f64>,
    pub hourly_requests: [u64; 24],
}

impl WorkProfile {
    pub fn fallback(config: &WarmupConfig) -> Self {
        Self {
            lookback_days: config.lookback_days,
            total_active_days: 0,
            weekday: None,
            weekend: None,
            all_days: None,
            weekday_confidence: ProfileConfidence::Fallback,
            weekend_confidence: ProfileConfidence::Fallback,
            measured_burn_minutes: None,
            clamped_burn_minutes: None,
            burn_episodes: 0,
            effective_lead_minutes: config.lead_minutes,
            last_activity_ts: None,
            idle_days: None,
            hourly_requests: [0; 24],
        }
    }

    pub fn resolve_day_window(
        &self,
        is_weekend: bool,
        config: &WarmupConfig,
    ) -> (u16, u16, ProfileConfidence) {
        if config.split_weekday_weekend {
            let bucket = if is_weekend {
                &self.weekend
            } else {
                &self.weekday
            };
            if let Some(stats) = bucket {
                if stats.sample_days >= MEDIUM_CONFIDENCE_DAYS {
                    let conf = if stats.sample_days >= HIGH_CONFIDENCE_DAYS {
                        ProfileConfidence::High
                    } else {
                        ProfileConfidence::Medium
                    };
                    return (stats.work_start_min, stats.work_end_min, conf);
                }
            }
        }
        if let Some(ref stats) = self.all_days {
            if stats.sample_days >= LOW_CONFIDENCE_DAYS {
                let conf = if !config.split_weekday_weekend {
                    if stats.sample_days >= HIGH_CONFIDENCE_DAYS {
                        ProfileConfidence::High
                    } else if stats.sample_days >= MEDIUM_CONFIDENCE_DAYS {
                        ProfileConfidence::Medium
                    } else {
                        ProfileConfidence::Low
                    }
                } else {
                    ProfileConfidence::Low
                };
                return (stats.work_start_min, stats.work_end_min, conf);
            }
        }
        (
            config.default_work_start_min,
            config.default_work_end_min,
            ProfileConfidence::Fallback,
        )
    }
}

pub(crate) fn is_weekend_date(date: NaiveDate) -> bool {
    matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}

pub(crate) fn to_logical_day_and_offset(
    ts: i64,
    tz: FixedOffset,
    boundary_hour: u8,
) -> Option<(NaiveDate, u16, u8)> {
    let dt = DateTime::from_timestamp(ts, 0)?.with_timezone(&tz);
    let hour = dt.hour() as u8;
    let local_min = (dt.hour() * 60 + dt.minute()) as u16;
    let boundary_min = (boundary_hour as u16) * 60;
    let (logical_date, offset_m) = if local_min < boundary_min {
        (
            dt.date_naive() - ChronoDuration::days(1),
            local_min + 1440 - boundary_min,
        )
    } else {
        (dt.date_naive(), local_min - boundary_min)
    };
    Some((logical_date, offset_m, hour))
}

fn offset_to_wall_min(offset_m: u16, boundary_hour: u8) -> u16 {
    (offset_m + (boundary_hour as u16) * 60) % 1440
}

fn recency_weight(age_days: f64) -> f64 {
    0.5_f64.powf(age_days.max(0.0) / RECENCY_HALF_LIFE_DAYS)
}

fn weighted_quantile(samples: &[(u16, f64)], quantile: f64) -> Option<u16> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by_key(|(v, _)| *v);
    let total_w: f64 = sorted.iter().map(|(_, w)| *w).sum();
    if total_w <= 0.0 {
        return Some(sorted[sorted.len() / 2].0);
    }
    let threshold = total_w * quantile.clamp(0.0, 1.0);
    let mut acc = 0.0;
    for (v, w) in &sorted {
        acc += *w;
        if acc >= threshold {
            return Some(*v);
        }
    }
    sorted.last().map(|(v, _)| *v)
}

fn build_bucket_stats(
    entries: &[(u16, u16, f64)],
    boundary_hour: u8,
) -> Option<DayBucketStats> {
    if entries.is_empty() {
        return None;
    }
    let starts: Vec<(u16, f64)> = entries.iter().map(|(s, _, w)| (*s, *w)).collect();
    let ends: Vec<(u16, f64)> = entries.iter().map(|(_, e, w)| (*e, *w)).collect();
    let start_offset = weighted_quantile(&starts, WORK_START_QUANTILE)?;
    let end_offset = weighted_quantile(&ends, WORK_END_QUANTILE)?;
    Some(DayBucketStats {
        sample_days: entries.len(),
        work_start_min: offset_to_wall_min(start_offset, boundary_hour),
        work_end_min: offset_to_wall_min(end_offset, boundary_hour),
    })
}

fn extract_day_start_offset(day_points: &[(i64, u16)]) -> u16 {
    for idx in 0..day_points.len().saturating_sub(1) {
        if day_points[idx + 1].0 - day_points[idx].0 <= CLUSTER_WINDOW_SECS {
            return day_points[idx].1;
        }
    }
    day_points[0].1
}

fn extract_burn_episodes(rows: &[(String, i64, f64)]) -> Vec<(u16, i64)> {
    let mut episodes = Vec::new();
    let mut current_email: Option<&str> = None;
    let mut start_ts: Option<i64> = None;
    let mut prev_rem: Option<f64> = None;

    for (email, ts, rem) in rows {
        if current_email != Some(email.as_str()) {
            current_email = Some(email.as_str());
            start_ts = None;
            prev_rem = None;
        }

        if let Some(s_ts) = start_ts {
            if let Some(p_rem) = prev_rem {
                if *rem - p_rem > BURN_RESET_JUMP_MIN && *rem >= BURN_START_MIN_FRAC {
                    start_ts = if *rem < BURN_START_MAX_FRAC {
                        Some(*ts)
                    } else {
                        None
                    };
                    prev_rem = Some(*rem);
                    continue;
                }
            }
            if *ts - s_ts > BURN_MAX_EPISODE_SECS {
                start_ts = None;
            } else if *rem <= BURN_EXHAUSTED_MAX_FRAC {
                let dur_min = ((*ts - s_ts) / 60).clamp(0, u16::MAX as i64) as u16;
                if (BURN_MIN_DURATION_MIN..=BURN_MAX_DURATION_MIN).contains(&dur_min) {
                    episodes.push((dur_min, *ts));
                }
                start_ts = None;
                prev_rem = Some(*rem);
                continue;
            }
        }

        if start_ts.is_none() && *rem >= BURN_START_MIN_FRAC && *rem < BURN_START_MAX_FRAC {
            start_ts = Some(*ts);
        }
        prev_rem = Some(*rem);
    }

    episodes
}

fn query_quota_pool_rows(
    conn: &Connection,
    pool: &str,
    since_ts: i64,
    now_ts: i64,
) -> Vec<(String, i64, f64)> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT account_email, ts, remaining_fraction \
         FROM quota_snapshots \
         WHERE pool = ?1 AND ts >= ?2 AND ts <= ?3 \
         ORDER BY account_email ASC, ts ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(rusqlite::params![pool, since_ts, now_ts], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?))
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

pub fn analyze_work_profile_from_conn(
    conn: &Connection,
    config: &WarmupConfig,
    now_ts: i64,
    tz_offset_minutes: i32,
) -> WorkProfile {
    let Some(tz) = FixedOffset::east_opt(tz_offset_minutes * 60) else {
        return WorkProfile::fallback(config);
    };
    let since_ts = now_ts.saturating_sub((config.lookback_days as i64) * 86_400);

    let last_activity_ts: Option<i64> = conn
        .query_row(
            "SELECT MAX(created_ts) FROM requests WHERE created_ts > 0",
            [],
            |r| r.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten();

    let idle_days = last_activity_ts
        .map(|ts| ((now_ts - ts).max(0) as f64) / 86_400.0);

    let mut hourly_requests = [0u64; 24];
    let mut by_day: BTreeMap<NaiveDate, Vec<(i64, u16)>> = BTreeMap::new();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT created_ts FROM requests \
         WHERE created_ts >= ?1 AND created_ts <= ?2 \
         ORDER BY created_ts ASC",
    ) {
        if let Ok(rows) = stmt.query_map(rusqlite::params![since_ts, now_ts], |r| r.get::<_, i64>(0))
        {
            for ts in rows.filter_map(Result::ok) {
                if let Some((logical_day, offset_m, hour)) =
                    to_logical_day_and_offset(ts, tz, config.day_boundary_hour)
                {
                    hourly_requests[hour as usize] += 1;
                    by_day.entry(logical_day).or_default().push((ts, offset_m));
                }
            }
        }
    }

    let today_logical = to_logical_day_and_offset(now_ts, tz, config.day_boundary_hour)
        .map(|(d, _, _)| d)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap());

    let mut weekday_entries: Vec<(u16, u16, f64)> = Vec::new();
    let mut weekend_entries: Vec<(u16, u16, f64)> = Vec::new();
    let mut all_entries: Vec<(u16, u16, f64)> = Vec::new();

    for (logical_day, points) in &by_day {
        if points.len() < MIN_ACTIVE_DAY_REQUESTS {
            continue;
        }
        let first_m = extract_day_start_offset(points);
        let last_m = points.last().map(|(_, m)| *m).unwrap_or(first_m);
        let age_days = (today_logical - *logical_day).num_days().max(0) as f64;
        let weight = recency_weight(age_days);
        let entry = (first_m, last_m, weight);
        all_entries.push(entry);
        if is_weekend_date(*logical_day) {
            weekend_entries.push(entry);
        } else {
            weekday_entries.push(entry);
        }
    }

    let weekday = build_bucket_stats(&weekday_entries, config.day_boundary_hour);
    let weekend = build_bucket_stats(&weekend_entries, config.day_boundary_hour);
    let all_days = build_bucket_stats(&all_entries, config.day_boundary_hour);

    let mut episodes =
        extract_burn_episodes(&query_quota_pool_rows(conn, "gemini-5h", since_ts, now_ts));
    if episodes.len() < MIN_BURN_EPISODES {
        episodes.extend(extract_burn_episodes(&query_quota_pool_rows(
            conn, "3p-5h", since_ts, now_ts,
        )));
    }

    let burn_episodes = episodes.len();
    let (measured_burn_minutes, clamped_burn_minutes) = if burn_episodes >= MIN_BURN_EPISODES {
        let weighted: Vec<(u16, f64)> = episodes
            .iter()
            .map(|(dur, end_ts)| {
                let age_days = ((now_ts - *end_ts).max(0) as f64) / 86_400.0;
                (*dur, recency_weight(age_days))
            })
            .collect();
        let raw = weighted_quantile(&weighted, 0.50);
        let clamped = raw.map(|v| v.clamp(CLAMP_BURN_MIN, CLAMP_BURN_MAX));
        (raw, clamped)
    } else {
        (None, None)
    };

    let effective_lead_minutes = if config.adaptive_use_measured_burn {
        clamped_burn_minutes
            .map(|b| FIVE_HOUR_MINUTES.saturating_sub(b))
            .unwrap_or(config.lead_minutes)
    } else {
        config.lead_minutes
    };

    let mut profile = WorkProfile {
        lookback_days: config.lookback_days,
        total_active_days: all_entries.len(),
        weekday,
        weekend,
        all_days,
        weekday_confidence: ProfileConfidence::Fallback,
        weekend_confidence: ProfileConfidence::Fallback,
        measured_burn_minutes,
        clamped_burn_minutes,
        burn_episodes,
        effective_lead_minutes,
        last_activity_ts,
        idle_days,
        hourly_requests,
    };

    profile.weekday_confidence = profile.resolve_day_window(false, config).2;
    profile.weekend_confidence = profile.resolve_day_window(true, config).2;
    profile
}

pub fn analyze_work_profile(
    db_path: &Path,
    config: &WarmupConfig,
    now_ts: i64,
    tz_offset_minutes: i32,
) -> WorkProfile {
    if !db_path.exists() {
        return WorkProfile::fallback(config);
    }
    let Ok(conn) = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return WorkProfile::fallback(config);
    };
    let _ = conn.busy_timeout(Duration::from_secs(2));
    analyze_work_profile_from_conn(&conn, config, now_ts, tz_offset_minutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_stats_db;
    use chrono::TimeZone;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_db_path() -> std::path::PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "agy-warmup-profile-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("stats.db")
    }

    fn cst_ts(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        tz.with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .unwrap()
            .timestamp()
    }

    fn insert_day_requests(conn: &Connection, day_idx: usize, y: i32, m: u32, d: u32, hours: &[(u32, u32)]) {
        for (i, (h, min)) in hours.iter().enumerate() {
            let ts = cst_ts(y, m, d, *h, *min);
            conn.execute(
                "INSERT INTO requests (conversation_id, step_index, created_ts) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("conv-{day_idx}"), i as i64, ts],
            )
            .unwrap();
        }
    }

    #[test]
    fn profile_queries_use_indexes_and_learn_work_hours_and_burn() {
        let db_path = temp_db_path();
        let conn = open_stats_db(&db_path).unwrap();

        let plan_req: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT created_ts FROM requests WHERE created_ts >= 1 AND created_ts <= 9999999999 ORDER BY created_ts ASC",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan_req.contains("idx_requests_ts"),
            "expected idx_requests_ts, got: {plan_req}"
        );

        let plan_max: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT MAX(created_ts) FROM requests WHERE created_ts > 0",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan_max.contains("idx_requests_ts"),
            "expected idx_requests_ts for MAX, got: {plan_max}"
        );

        let plan_quota: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT account_email, ts, remaining_fraction FROM quota_snapshots WHERE pool = 'gemini-5h' AND ts >= 1 AND ts <= 9999999999 ORDER BY account_email ASC, ts ASC",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan_quota.contains("idx_quota_pool_ts"),
            "expected idx_quota_pool_ts, got: {plan_quota}"
        );

        let weekdays = [
            (2026, 12, 14),
            (2026, 12, 15),
            (2026, 12, 16),
            (2026, 12, 17),
            (2026, 12, 18),
            (2026, 12, 21),
            (2026, 12, 22),
            (2026, 12, 23),
            (2026, 12, 24),
            (2026, 12, 25),
        ];
        for (idx, (y, m, d)) in weekdays.iter().enumerate() {
            insert_day_requests(&conn, idx, *y, *m, *d, &[(9, 30), (9, 35), (14, 0), (22, 30)]);
        }
        insert_day_requests(&conn, 99, 2026, 12, 19, &[(1, 30)]);

        for ep in 0..3 {
            let base = cst_ts(2026, 12, 20 + ep as u32, 10, 0);
            let samples = [
                (base, 0.95),
                (base + 30 * 60, 0.60),
                (base + 110 * 60, 0.0),
            ];
            for (i, (ts, rem)) in samples.iter().enumerate() {
                conn.execute(
                    "INSERT INTO quota_snapshots (ts, conversation_id, account_email, pool, remaining_fraction) VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![ts, format!("c-{ep}-{i}"), "a@example.com", "gemini-5h", rem],
                )
                .unwrap();
            }
        }

        let cfg = WarmupConfig::default();
        let now_ts = cst_ts(2026, 12, 26, 12, 0);
        let profile = analyze_work_profile_from_conn(&conn, &cfg, now_ts, 480);

        assert_eq!(profile.total_active_days, 10);
        assert_eq!(profile.weekday_confidence, ProfileConfidence::High);
        assert_eq!(profile.weekend_confidence, ProfileConfidence::Low);
        let wd = profile.weekday.as_ref().unwrap();
        assert_eq!(wd.work_start_min, 9 * 60 + 30);
        assert_eq!(wd.work_end_min, 22 * 60 + 30);
        assert_eq!(profile.burn_episodes, 3);
        assert_eq!(profile.measured_burn_minutes, Some(110));
        assert_eq!(profile.clamped_burn_minutes, Some(110));
        assert_eq!(profile.effective_lead_minutes, 190);
        assert_eq!(profile.hourly_requests[9], 20);

        let _ = fs::remove_dir_all(db_path.parent().unwrap());
    }

    #[test]
    fn sample_confidence_tiers_and_burn_clamping() {
        let db_path = temp_db_path();
        let conn = open_stats_db(&db_path).unwrap();
        let cfg = WarmupConfig::default();
        let now_ts = cst_ts(2026, 12, 26, 12, 0);

        let p0 = analyze_work_profile_from_conn(&conn, &cfg, now_ts, 480);
        assert_eq!(p0.total_active_days, 0);
        assert_eq!(p0.weekday_confidence, ProfileConfidence::Fallback);
        assert_eq!(p0.effective_lead_minutes, 180);

        for (i, d) in [21u32, 22].iter().enumerate() {
            insert_day_requests(&conn, i, 2026, 12, *d, &[(10, 0), (10, 5), (19, 0)]);
        }
        let p2 = analyze_work_profile_from_conn(&conn, &cfg, now_ts, 480);
        assert_eq!(p2.total_active_days, 2);
        assert_eq!(p2.weekday_confidence, ProfileConfidence::Fallback);

        insert_day_requests(&conn, 2, 2026, 12, 23, &[(10, 0), (10, 5), (19, 0)]);
        let p3 = analyze_work_profile_from_conn(&conn, &cfg, now_ts, 480);
        assert_eq!(p3.total_active_days, 3);
        assert_eq!(p3.weekday_confidence, ProfileConfidence::Low);

        insert_day_requests(&conn, 3, 2026, 12, 24, &[(10, 0), (10, 5), (19, 0)]);
        let p4 = analyze_work_profile_from_conn(&conn, &cfg, now_ts, 480);
        assert_eq!(p4.weekday_confidence, ProfileConfidence::Medium);

        for ep in 0..3 {
            let base = cst_ts(2026, 12, 21 + ep as u32, 10, 0);
            conn.execute(
                "INSERT INTO quota_snapshots (ts, conversation_id, account_email, pool, remaining_fraction) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![base, format!("short-{ep}-0"), "a@example.com", "gemini-5h", 0.90],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO quota_snapshots (ts, conversation_id, account_email, pool, remaining_fraction) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![base + 30 * 60, format!("short-{ep}-1"), "a@example.com", "gemini-5h", 0.0],
            )
            .unwrap();
        }
        let p_clamped = analyze_work_profile_from_conn(&conn, &cfg, now_ts, 480);
        assert_eq!(p_clamped.measured_burn_minutes, Some(30));
        assert_eq!(p_clamped.clamped_burn_minutes, Some(CLAMP_BURN_MIN));
        assert_eq!(p_clamped.effective_lead_minutes, 300 - CLAMP_BURN_MIN);

        let _ = fs::remove_dir_all(db_path.parent().unwrap());
    }
}
