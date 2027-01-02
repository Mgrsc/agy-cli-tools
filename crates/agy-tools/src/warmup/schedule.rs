use crate::warmup::config::{WarmupConfig, WarmupMode};
use crate::warmup::profile::{is_weekend_date, to_logical_day_and_offset, WorkProfile};
use chrono::{Duration as ChronoDuration, FixedOffset, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::HashMap;

const FIVE_HOUR_SECS: i64 = 5 * 3600;
const MIN_ACTIVE_WINDOW_SECS: i64 = 4 * 3600;
const MAX_HOLD_WINDOW_SECS: i64 = 24 * 3600 - MIN_ACTIVE_WINDOW_SECS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlobalWarmupState {
    Immediate,
    Active,
    IdlePaused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountWarmupStatus {
    Disabled,
    IdlePaused,
    Holding,
    Ready,
    AlreadyRunning,
    WeeklyExhausted,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountQuotaState {
    Ready,
    AlreadyRunning { earliest_reset_ts: Option<i64> },
    WeeklyExhausted,
    Error,
}

#[derive(Debug, Clone)]
pub struct AccountScheduleInput {
    pub account_id: String,
    pub email: String,
    pub alias: Option<String>,
    pub is_active: bool,
    pub auto_warmup: bool,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub quota_state: AccountQuotaState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountWarmupPlan {
    pub account_id: String,
    pub email: String,
    pub alias: Option<String>,
    pub is_active: bool,
    pub auto_warmup: bool,
    pub slot: Option<usize>,
    pub stagger_offset_minutes: u16,
    pub status: AccountWarmupStatus,
    pub next_warmup_ts: Option<i64>,
    pub expected_reset_ts: Option<i64>,
    pub hold_start_ts: Option<i64>,
    pub hold_until_ts: Option<i64>,
    pub work_start_min: u16,
    pub work_end_min: u16,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarmupPlan {
    pub evaluated_at: i64,
    pub mode: WarmupMode,
    pub timezone_offset_minutes: i32,
    pub global_state: GlobalWarmupState,
    pub profile: WorkProfile,
    pub accounts: Vec<AccountWarmupPlan>,
}

fn stagger_offset_minutes(slot: usize, total: usize, config: &WarmupConfig) -> u16 {
    if !config.stagger_accounts || total < 2 {
        return 0;
    }
    if let Some(step) = config.stagger_step_minutes {
        let clamped = step.clamp(15, 180) as usize;
        return ((slot * clamped) % 300) as u16;
    }
    if total <= 4 {
        let step = (300 / total).clamp(60, 120);
        return (slot * step) as u16;
    }
    ((slot * 300) / total) as u16
}

fn resolve_work_window(
    config: &WarmupConfig,
    profile: &WorkProfile,
    logical_date: NaiveDate,
) -> (u16, u16) {
    match config.mode {
        WarmupMode::Scheduled | WarmupMode::Immediate => {
            (config.default_work_start_min, config.default_work_end_min)
        }
        WarmupMode::Adaptive => {
            let (start, end, _) = profile.resolve_day_window(is_weekend_date(logical_date), config);
            (start, end)
        }
    }
}

fn logical_day_wall_ts(
    logical_date: NaiveDate,
    wall_min: u16,
    boundary_hour: u8,
    tz: FixedOffset,
) -> i64 {
    let boundary_min = (boundary_hour as u16) * 60;
    let calendar_date = if wall_min < boundary_min {
        logical_date + ChronoDuration::days(1)
    } else {
        logical_date
    };
    let h = (wall_min / 60) as u32;
    let m = (wall_min % 60) as u32;
    tz.with_ymd_and_hms(
        calendar_date.year(),
        calendar_date.month(),
        calendar_date.day(),
        h,
        m,
        0,
    )
    .single()
    .map(|dt| dt.timestamp())
    .unwrap_or(0)
}

use chrono::Datelike;

struct DayCycle {
    hold_start_ts: i64,
    warmup_ts: i64,
}

fn compute_day_cycle(
    logical_date: NaiveDate,
    stagger_min: u16,
    effective_lead_min: u16,
    config: &WarmupConfig,
    profile: &WorkProfile,
    tz: FixedOffset,
) -> DayCycle {
    let (work_start_min, _) = resolve_work_window(config, profile, logical_date);
    let (_, prev_work_end_min) =
        resolve_work_window(config, profile, logical_date - ChronoDuration::days(1));

    let work_start_ts =
        logical_day_wall_ts(logical_date, work_start_min, config.day_boundary_hour, tz);
    let prev_work_end_ts = logical_day_wall_ts(
        logical_date - ChronoDuration::days(1),
        prev_work_end_min,
        config.day_boundary_hour,
        tz,
    );

    let warmup_ts =
        work_start_ts - (effective_lead_min as i64) * 60 + (stagger_min as i64) * 60;
    let mandatory_hold_start = warmup_ts - FIVE_HOUR_SECS;
    let raw_hold_start = mandatory_hold_start.min(prev_work_end_ts);
    let hold_start_ts = raw_hold_start.max(warmup_ts - MAX_HOLD_WINDOW_SECS);

    DayCycle {
        hold_start_ts,
        warmup_ts,
    }
}

fn effective_lead_for_mode(config: &WarmupConfig, profile: &WorkProfile) -> u16 {
    match config.mode {
        WarmupMode::Adaptive => profile.effective_lead_minutes,
        WarmupMode::Scheduled | WarmupMode::Immediate => config.lead_minutes,
    }
}

fn map_active_quota_status(
    quota_state: AccountQuotaState,
    now_ts: i64,
    next_cycle_warmup_ts: Option<i64>,
) -> (AccountWarmupStatus, Option<i64>, Option<i64>, String) {
    match quota_state {
        AccountQuotaState::Error => (
            AccountWarmupStatus::Error,
            next_cycle_warmup_ts,
            None,
            "quota unavailable or last refresh failed".to_string(),
        ),
        AccountQuotaState::WeeklyExhausted => (
            AccountWarmupStatus::WeeklyExhausted,
            next_cycle_warmup_ts,
            None,
            "7d weekly quota exhausted".to_string(),
        ),
        AccountQuotaState::AlreadyRunning { earliest_reset_ts } => (
            AccountWarmupStatus::AlreadyRunning,
            next_cycle_warmup_ts,
            earliest_reset_ts,
            "5h timer already running".to_string(),
        ),
        AccountQuotaState::Ready => (
            AccountWarmupStatus::Ready,
            Some(now_ts),
            Some(now_ts + FIVE_HOUR_SECS),
            "ready to trigger warmup".to_string(),
        ),
    }
}

pub fn compute_warmup_plan(
    config: &WarmupConfig,
    profile: &WorkProfile,
    accounts: &[AccountScheduleInput],
    now_ts: i64,
    tz_offset_minutes: i32,
) -> WarmupPlan {
    let tz = FixedOffset::east_opt(tz_offset_minutes * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());

    let is_idle_paused = config.mode == WarmupMode::Adaptive
        && config.idle_pause_days > 0
        && profile
            .last_activity_ts
            .map(|last| now_ts.saturating_sub(last) >= (config.idle_pause_days as i64) * 86_400)
            .unwrap_or(false);

    let global_state = match config.mode {
        WarmupMode::Immediate => GlobalWarmupState::Immediate,
        WarmupMode::Adaptive if is_idle_paused => GlobalWarmupState::IdlePaused,
        WarmupMode::Adaptive | WarmupMode::Scheduled => GlobalWarmupState::Active,
    };

    let mut eligible_indices: Vec<usize> = accounts
        .iter()
        .enumerate()
        .filter(|(_, a)| a.auto_warmup)
        .map(|(i, _)| i)
        .collect();

    eligible_indices.sort_by_key(|&i| {
        let a = &accounts[i];
        (
            !a.is_active,
            Reverse(a.last_used_at.unwrap_or(i64::MIN)),
            a.created_at,
            a.account_id.as_str(),
        )
    });

    let total_eligible = eligible_indices.len();
    let mut slot_by_idx: HashMap<usize, usize> = HashMap::with_capacity(total_eligible);
    for (slot, idx) in eligible_indices.iter().enumerate() {
        slot_by_idx.insert(*idx, slot);
    }

    let today_logical = to_logical_day_and_offset(now_ts, tz, config.day_boundary_hour)
        .map(|(d, _, _)| d)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap());
    let (today_work_start, today_work_end) = resolve_work_window(config, profile, today_logical);
    let effective_lead = effective_lead_for_mode(config, profile);

    let mut planned = Vec::with_capacity(accounts.len());
    for (idx, acc) in accounts.iter().enumerate() {
        let slot = slot_by_idx.get(&idx).copied();
        let stagger = slot
            .map(|s| stagger_offset_minutes(s, total_eligible, config))
            .unwrap_or(0);

        if !acc.auto_warmup {
            planned.push(AccountWarmupPlan {
                account_id: acc.account_id.clone(),
                email: acc.email.clone(),
                alias: acc.alias.clone(),
                is_active: acc.is_active,
                auto_warmup: false,
                slot: None,
                stagger_offset_minutes: 0,
                status: AccountWarmupStatus::Disabled,
                next_warmup_ts: None,
                expected_reset_ts: None,
                hold_start_ts: None,
                hold_until_ts: None,
                work_start_min: today_work_start,
                work_end_min: today_work_end,
                reason: "auto warmup disabled".to_string(),
            });
            continue;
        }

        if config.mode == WarmupMode::Immediate {
            let (status, next_ts, reset_ts, reason) =
                map_active_quota_status(acc.quota_state, now_ts, None);
            planned.push(AccountWarmupPlan {
                account_id: acc.account_id.clone(),
                email: acc.email.clone(),
                alias: acc.alias.clone(),
                is_active: acc.is_active,
                auto_warmup: true,
                slot,
                stagger_offset_minutes: 0,
                status,
                next_warmup_ts: next_ts,
                expected_reset_ts: reset_ts,
                hold_start_ts: None,
                hold_until_ts: None,
                work_start_min: today_work_start,
                work_end_min: today_work_end,
                reason,
            });
            continue;
        }

        if is_idle_paused {
            planned.push(AccountWarmupPlan {
                account_id: acc.account_id.clone(),
                email: acc.email.clone(),
                alias: acc.alias.clone(),
                is_active: acc.is_active,
                auto_warmup: true,
                slot,
                stagger_offset_minutes: stagger,
                status: AccountWarmupStatus::IdlePaused,
                next_warmup_ts: None,
                expected_reset_ts: None,
                hold_start_ts: None,
                hold_until_ts: None,
                work_start_min: today_work_start,
                work_end_min: today_work_end,
                reason: format!("paused after {}d inactivity", config.idle_pause_days),
            });
            continue;
        }

        let cycles = [
            compute_day_cycle(today_logical, stagger, effective_lead, config, profile, tz),
            compute_day_cycle(
                today_logical + ChronoDuration::days(1),
                stagger,
                effective_lead,
                config,
                profile,
                tz,
            ),
        ];

        let active_hold = cycles
            .iter()
            .find(|c| now_ts >= c.hold_start_ts && now_ts < c.warmup_ts);

        if let Some(hold) = active_hold {
            planned.push(AccountWarmupPlan {
                account_id: acc.account_id.clone(),
                email: acc.email.clone(),
                alias: acc.alias.clone(),
                is_active: acc.is_active,
                auto_warmup: true,
                slot,
                stagger_offset_minutes: stagger,
                status: AccountWarmupStatus::Holding,
                next_warmup_ts: Some(hold.warmup_ts),
                expected_reset_ts: Some(hold.warmup_ts + FIVE_HOUR_SECS),
                hold_start_ts: Some(hold.hold_start_ts),
                hold_until_ts: Some(hold.warmup_ts),
                work_start_min: today_work_start,
                work_end_min: today_work_end,
                reason: "phase-lock hold before scheduled warmup".to_string(),
            });
        } else {
            let next_cycle_warmup = cycles
                .iter()
                .map(|c| c.warmup_ts)
                .find(|&t| t > now_ts);
            let (status, next_ts, reset_ts, reason) =
                map_active_quota_status(acc.quota_state, now_ts, next_cycle_warmup);
            planned.push(AccountWarmupPlan {
                account_id: acc.account_id.clone(),
                email: acc.email.clone(),
                alias: acc.alias.clone(),
                is_active: acc.is_active,
                auto_warmup: true,
                slot,
                stagger_offset_minutes: stagger,
                status,
                next_warmup_ts: next_ts,
                expected_reset_ts: reset_ts,
                hold_start_ts: None,
                hold_until_ts: None,
                work_start_min: today_work_start,
                work_end_min: today_work_end,
                reason,
            });
        }
    }

    WarmupPlan {
        evaluated_at: now_ts,
        mode: config.mode,
        timezone_offset_minutes: tz_offset_minutes,
        global_state,
        profile: profile.clone(),
        accounts: planned,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warmup::profile::{DayBucketStats, ProfileConfidence};

    fn cst_ts(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        tz.with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .unwrap()
            .timestamp()
    }

    fn make_acc(id: &str, active: bool, auto: bool, last_used: Option<i64>) -> AccountScheduleInput {
        AccountScheduleInput {
            account_id: id.to_string(),
            email: format!("{id}@example.com"),
            alias: None,
            is_active: active,
            auto_warmup: auto,
            created_at: 100,
            last_used_at: last_used,
            quota_state: AccountQuotaState::Ready,
        }
    }

    #[test]
    fn hold_window_blocks_before_warmup_and_opens_at_warmup() {
        let cfg = WarmupConfig {
            mode: WarmupMode::Scheduled,
            default_work_start_min: 9 * 60,
            default_work_end_min: 18 * 60,
            lead_minutes: 180,
            stagger_accounts: false,
            ..WarmupConfig::default()
        };
        let profile = WorkProfile::fallback(&cfg);
        let accounts = vec![make_acc("a1", true, true, Some(1000))];

        let t_hold = cst_ts(2027, 1, 2, 5, 59);
        let plan_hold = compute_warmup_plan(&cfg, &profile, &accounts, t_hold, 480);
        assert_eq!(plan_hold.accounts[0].status, AccountWarmupStatus::Holding);
        assert_eq!(
            plan_hold.accounts[0].hold_until_ts,
            Some(cst_ts(2027, 1, 2, 6, 0))
        );
        assert_eq!(
            plan_hold.accounts[0].expected_reset_ts,
            Some(cst_ts(2027, 1, 2, 11, 0))
        );

        let t_fire = cst_ts(2027, 1, 2, 6, 0);
        let plan_fire = compute_warmup_plan(&cfg, &profile, &accounts, t_fire, 480);
        assert_eq!(plan_fire.accounts[0].status, AccountWarmupStatus::Ready);

        let t_night_hold = cst_ts(2027, 1, 2, 18, 0);
        let plan_night = compute_warmup_plan(&cfg, &profile, &accounts, t_night_hold, 480);
        assert_eq!(plan_night.accounts[0].status, AccountWarmupStatus::Holding);
        assert_eq!(
            plan_night.accounts[0].hold_until_ts,
            Some(cst_ts(2027, 1, 3, 6, 0))
        );
    }

    #[test]
    fn late_night_work_end_still_enforces_mandatory_5h_hold() {
        let cfg = WarmupConfig {
            mode: WarmupMode::Scheduled,
            default_work_start_min: 9 * 60,
            default_work_end_min: 2 * 60,
            lead_minutes: 180,
            stagger_accounts: false,
            ..WarmupConfig::default()
        };
        let profile = WorkProfile::fallback(&cfg);
        let accounts = vec![make_acc("a1", true, true, Some(1000))];

        let t_before_hold = cst_ts(2027, 1, 2, 0, 59);
        let p1 = compute_warmup_plan(&cfg, &profile, &accounts, t_before_hold, 480);
        assert_eq!(p1.accounts[0].status, AccountWarmupStatus::Ready);

        let t_in_hold = cst_ts(2027, 1, 2, 1, 0);
        let p2 = compute_warmup_plan(&cfg, &profile, &accounts, t_in_hold, 480);
        assert_eq!(p2.accounts[0].status, AccountWarmupStatus::Holding);
        assert_eq!(
            p2.accounts[0].hold_until_ts,
            Some(cst_ts(2027, 1, 2, 6, 0))
        );
    }

    #[test]
    fn midnight_wrap_and_friday_to_saturday_transition() {
        let cfg = WarmupConfig {
            mode: WarmupMode::Adaptive,
            day_boundary_hour: 5,
            split_weekday_weekend: true,
            stagger_accounts: false,
            idle_pause_days: 0,
            ..WarmupConfig::default()
        };
        let mut profile = WorkProfile::fallback(&cfg);
        profile.weekday = Some(DayBucketStats {
            sample_days: 10,
            work_start_min: 9 * 60,
            work_end_min: 22 * 60,
        });
        profile.weekend = Some(DayBucketStats {
            sample_days: 6,
            work_start_min: 11 * 60,
            work_end_min: 23 * 60,
        });
        profile.weekday_confidence = ProfileConfidence::High;
        profile.weekend_confidence = ProfileConfidence::Medium;
        profile.effective_lead_minutes = 180;

        let accounts = vec![make_acc("a1", true, true, Some(1000))];
        let friday_night = cst_ts(2027, 1, 1, 23, 0);
        let plan = compute_warmup_plan(&cfg, &profile, &accounts, friday_night, 480);
        assert_eq!(plan.accounts[0].status, AccountWarmupStatus::Holding);
        assert_eq!(
            plan.accounts[0].hold_until_ts,
            Some(cst_ts(2027, 1, 2, 8, 0))
        );
    }

    #[test]
    fn multi_account_stagger_pins_active_to_slot_zero_and_covers_all_counts() {
        let cfg = WarmupConfig {
            mode: WarmupMode::Scheduled,
            stagger_accounts: true,
            stagger_step_minutes: None,
            ..WarmupConfig::default()
        };
        let profile = WorkProfile::fallback(&cfg);
        let now = cst_ts(2027, 1, 2, 12, 0);

        for count in 0usize..=6 {
            let accounts: Vec<AccountScheduleInput> = (0..count)
                .map(|i| make_acc(&format!("acc-{i}"), i == count.saturating_sub(1), true, Some(i as i64 * 10)))
                .collect();
            let plan = compute_warmup_plan(&cfg, &profile, &accounts, now, 480);
            assert_eq!(plan.accounts.len(), count);
            if count > 0 {
                let active_plan = plan.accounts.iter().find(|a| a.is_active).unwrap();
                assert_eq!(active_plan.slot, Some(0));
                assert_eq!(active_plan.stagger_offset_minutes, 0);
            }
            if count == 3 {
                let mut offsets: Vec<u16> =
                    plan.accounts.iter().map(|a| a.stagger_offset_minutes).collect();
                offsets.sort();
                assert_eq!(offsets, vec![0, 100, 200]);
            }
            if count == 5 {
                let mut offsets: Vec<u16> =
                    plan.accounts.iter().map(|a| a.stagger_offset_minutes).collect();
                offsets.sort();
                assert_eq!(offsets, vec![0, 60, 120, 180, 240]);
            }
        }
    }

    #[test]
    fn idle_pause_boundaries() {
        let mut cfg = WarmupConfig {
            mode: WarmupMode::Adaptive,
            idle_pause_days: 3,
            ..WarmupConfig::default()
        };
        let mut profile = WorkProfile::fallback(&cfg);
        let accounts = vec![make_acc("a1", true, true, Some(1000))];
        let now = cst_ts(2027, 1, 10, 12, 0);

        let p_empty = compute_warmup_plan(&cfg, &profile, &accounts, now, 480);
        assert_eq!(p_empty.global_state, GlobalWarmupState::Active);

        profile.last_activity_ts = Some(now - (3 * 86_400 - 1));
        let p_just_under = compute_warmup_plan(&cfg, &profile, &accounts, now, 480);
        assert_eq!(p_just_under.global_state, GlobalWarmupState::Active);

        profile.last_activity_ts = Some(now - 3 * 86_400);
        let p_exact = compute_warmup_plan(&cfg, &profile, &accounts, now, 480);
        assert_eq!(p_exact.global_state, GlobalWarmupState::IdlePaused);
        assert_eq!(p_exact.accounts[0].status, AccountWarmupStatus::IdlePaused);

        cfg.idle_pause_days = 0;
        let p_disabled = compute_warmup_plan(&cfg, &profile, &accounts, now, 480);
        assert_eq!(p_disabled.global_state, GlobalWarmupState::Active);
    }
}
