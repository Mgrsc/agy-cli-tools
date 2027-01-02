use crate::fs_atomic::{config_mutex, read_to_string_bounded, write_atomic_private};
use crate::paths::AppPaths;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local, Offset};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const WARMUP_CONFIG_VERSION: u32 = 1;
const MAX_WARMUP_CONFIG_BYTES: u64 = 64 * 1024;

pub const MIN_LOOKBACK_DAYS: u32 = 7;
pub const MAX_LOOKBACK_DAYS: u32 = 90;
pub const MAX_DAY_BOUNDARY_HOUR: u8 = 8;
pub const MAX_MINUTE_OF_DAY: u16 = 1439;
pub const MIN_LEAD_MINUTES: u16 = 30;
pub const MAX_LEAD_MINUTES: u16 = 270;
pub const MIN_STAGGER_STEP_MINUTES: u16 = 15;
pub const MAX_STAGGER_STEP_MINUTES: u16 = 180;
pub const MAX_IDLE_PAUSE_DAYS: u16 = 30;
pub const MIN_TZ_OFFSET_MINUTES: i32 = -720;
pub const MAX_TZ_OFFSET_MINUTES: i32 = 840;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WarmupMode {
    Immediate,
    #[default]
    Adaptive,
    Scheduled,
}

impl WarmupMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Immediate => "immediate",
            Self::Adaptive => "adaptive",
            Self::Scheduled => "scheduled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "immediate" => Some(Self::Immediate),
            "adaptive" => Some(Self::Adaptive),
            "scheduled" => Some(Self::Scheduled),
            _ => None,
        }
    }
}

fn default_version() -> u32 {
    WARMUP_CONFIG_VERSION
}
fn default_lookback_days() -> u32 {
    30
}
fn default_day_boundary_hour() -> u8 {
    5
}
fn default_work_start_min() -> u16 {
    9 * 60
}
fn default_work_end_min() -> u16 {
    23 * 60
}
fn default_lead_minutes() -> u16 {
    180
}
fn default_true() -> bool {
    true
}
fn default_idle_pause_days() -> u16 {
    3
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmupConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub mode: WarmupMode,
    #[serde(default = "default_lookback_days")]
    pub lookback_days: u32,
    #[serde(default = "default_day_boundary_hour")]
    pub day_boundary_hour: u8,
    #[serde(default = "default_work_start_min")]
    pub default_work_start_min: u16,
    #[serde(default = "default_work_end_min")]
    pub default_work_end_min: u16,
    #[serde(default = "default_lead_minutes")]
    pub lead_minutes: u16,
    #[serde(default = "default_true")]
    pub adaptive_use_measured_burn: bool,
    #[serde(default = "default_true")]
    pub split_weekday_weekend: bool,
    #[serde(default = "default_true")]
    pub stagger_accounts: bool,
    #[serde(default)]
    pub stagger_step_minutes: Option<u16>,
    #[serde(default = "default_idle_pause_days")]
    pub idle_pause_days: u16,
    #[serde(default)]
    pub timezone_offset_minutes: Option<i32>,
}

impl Default for WarmupConfig {
    fn default() -> Self {
        Self {
            version: WARMUP_CONFIG_VERSION,
            mode: WarmupMode::Adaptive,
            lookback_days: default_lookback_days(),
            day_boundary_hour: default_day_boundary_hour(),
            default_work_start_min: default_work_start_min(),
            default_work_end_min: default_work_end_min(),
            lead_minutes: default_lead_minutes(),
            adaptive_use_measured_burn: true,
            split_weekday_weekend: true,
            stagger_accounts: true,
            stagger_step_minutes: None,
            idle_pause_days: default_idle_pause_days(),
            timezone_offset_minutes: None,
        }
    }
}

impl WarmupConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != WARMUP_CONFIG_VERSION {
            return Err(format!(
                "unsupported warmup config version {}, expected {}",
                self.version, WARMUP_CONFIG_VERSION
            ));
        }
        if !(MIN_LOOKBACK_DAYS..=MAX_LOOKBACK_DAYS).contains(&self.lookback_days) {
            return Err(format!(
                "lookback_days must be between {MIN_LOOKBACK_DAYS} and {MAX_LOOKBACK_DAYS}"
            ));
        }
        if self.day_boundary_hour > MAX_DAY_BOUNDARY_HOUR {
            return Err(format!(
                "day_boundary_hour must be between 0 and {MAX_DAY_BOUNDARY_HOUR}"
            ));
        }
        if self.default_work_start_min > MAX_MINUTE_OF_DAY {
            return Err(format!(
                "default_work_start_min must be between 0 and {MAX_MINUTE_OF_DAY}"
            ));
        }
        if self.default_work_end_min > MAX_MINUTE_OF_DAY {
            return Err(format!(
                "default_work_end_min must be between 0 and {MAX_MINUTE_OF_DAY}"
            ));
        }
        if !(MIN_LEAD_MINUTES..=MAX_LEAD_MINUTES).contains(&self.lead_minutes) {
            return Err(format!(
                "lead_minutes must be between {MIN_LEAD_MINUTES} and {MAX_LEAD_MINUTES}"
            ));
        }
        if let Some(step) = self.stagger_step_minutes {
            if !(MIN_STAGGER_STEP_MINUTES..=MAX_STAGGER_STEP_MINUTES).contains(&step) {
                return Err(format!(
                    "stagger_step_minutes must be between {MIN_STAGGER_STEP_MINUTES} and {MAX_STAGGER_STEP_MINUTES}"
                ));
            }
        }
        if self.idle_pause_days > MAX_IDLE_PAUSE_DAYS {
            return Err(format!(
                "idle_pause_days must be between 0 and {MAX_IDLE_PAUSE_DAYS}"
            ));
        }
        if let Some(offset) = self.timezone_offset_minutes {
            if !(MIN_TZ_OFFSET_MINUTES..=MAX_TZ_OFFSET_MINUTES).contains(&offset) {
                return Err(format!(
                    "timezone_offset_minutes must be between {MIN_TZ_OFFSET_MINUTES} and {MAX_TZ_OFFSET_MINUTES}"
                ));
            }
        }
        Ok(())
    }

    pub fn effective_timezone_offset_minutes(&self, now_utc: i64) -> i32 {
        if let Some(offset) = self.timezone_offset_minutes {
            return offset.clamp(MIN_TZ_OFFSET_MINUTES, MAX_TZ_OFFSET_MINUTES);
        }
        DateTime::from_timestamp(now_utc, 0)
            .map(|dt| dt.with_timezone(&Local).offset().fix().local_minus_utc() / 60)
            .unwrap_or_else(|| Local::now().offset().fix().local_minus_utc() / 60)
    }
}

pub fn load_warmup_config_from_path(path: &Path) -> WarmupConfig {
    let _guard = config_mutex().lock().unwrap_or_else(|e| e.into_inner());
    if !path.exists() {
        return WarmupConfig::default();
    }
    let Ok(raw) = read_to_string_bounded(path, MAX_WARMUP_CONFIG_BYTES) else {
        return WarmupConfig::default();
    };
    let Ok(cfg) = serde_json::from_str::<WarmupConfig>(&raw) else {
        return WarmupConfig::default();
    };
    if cfg.validate().is_err() {
        return WarmupConfig::default();
    }
    cfg
}

pub fn save_warmup_config_to_path(path: &Path, config: &WarmupConfig) -> Result<()> {
    let mut normalized = config.clone();
    normalized.version = WARMUP_CONFIG_VERSION;
    if let Err(msg) = normalized.validate() {
        bail!("{msg}");
    }
    let _guard = config_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let serialized =
        serde_json::to_string_pretty(&normalized).context("failed to serialize warmup config")?;
    write_atomic_private(path, serialized.as_bytes())
        .with_context(|| format!("failed to write warmup config {}", path.display()))
}

pub fn load_warmup_config(paths: &AppPaths) -> WarmupConfig {
    load_warmup_config_from_path(&paths.warmup_config)
}

pub fn save_warmup_config(paths: &AppPaths, config: &WarmupConfig) -> Result<()> {
    save_warmup_config_to_path(&paths.warmup_config, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_config_path() -> std::path::PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "agy-warmup-cfg-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("agy-tools-warmup.json")
    }

    #[test]
    fn default_config_is_valid_and_round_trips() {
        let path = temp_config_path();
        let def = WarmupConfig::default();
        assert_eq!(def.mode, WarmupMode::Adaptive);
        assert!(def.stagger_accounts);
        assert!(def.validate().is_ok());
        assert_eq!(load_warmup_config_from_path(&path), def);

        let custom = WarmupConfig {
            mode: WarmupMode::Scheduled,
            lookback_days: 14,
            day_boundary_hour: 4,
            default_work_start_min: 8 * 60 + 30,
            default_work_end_min: 22 * 60,
            lead_minutes: 150,
            adaptive_use_measured_burn: false,
            split_weekday_weekend: false,
            stagger_accounts: true,
            stagger_step_minutes: Some(90),
            idle_pause_days: 0,
            timezone_offset_minutes: Some(480),
            ..WarmupConfig::default()
        };
        save_warmup_config_to_path(&path, &custom).unwrap();
        assert_eq!(load_warmup_config_from_path(&path), custom);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn partial_json_fills_defaults_and_corrupt_falls_back() {
        let path = temp_config_path();
        write_atomic_private(&path, br#"{"mode":"immediate"}"#).unwrap();
        let loaded = load_warmup_config_from_path(&path);
        assert_eq!(loaded.mode, WarmupMode::Immediate);
        assert_eq!(loaded.lookback_days, 30);
        assert_eq!(loaded.lead_minutes, 180);

        write_atomic_private(&path, b"{not json").unwrap();
        assert_eq!(load_warmup_config_from_path(&path), WarmupConfig::default());

        write_atomic_private(&path, br#"{"lead_minutes":999}"#).unwrap();
        assert_eq!(load_warmup_config_from_path(&path), WarmupConfig::default());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn validation_rejects_out_of_range_fields() {
        let mut c = WarmupConfig::default();
        c.lookback_days = 6;
        assert!(c.validate().is_err());
        c.lookback_days = 91;
        assert!(c.validate().is_err());
        c.lookback_days = 30;

        c.day_boundary_hour = 9;
        assert!(c.validate().is_err());
        c.day_boundary_hour = 5;

        c.lead_minutes = 29;
        assert!(c.validate().is_err());
        c.lead_minutes = 271;
        assert!(c.validate().is_err());
        c.lead_minutes = 180;

        c.stagger_step_minutes = Some(14);
        assert!(c.validate().is_err());
        c.stagger_step_minutes = Some(181);
        assert!(c.validate().is_err());
        c.stagger_step_minutes = Some(60);
        assert!(c.validate().is_ok());

        c.idle_pause_days = 31;
        assert!(c.validate().is_err());
        c.idle_pause_days = 0;
        assert!(c.validate().is_ok());

        c.timezone_offset_minutes = Some(-721);
        assert!(c.validate().is_err());
        c.timezone_offset_minutes = Some(841);
        assert!(c.validate().is_err());
        c.timezone_offset_minutes = Some(480);
        assert!(c.validate().is_ok());
    }
}
