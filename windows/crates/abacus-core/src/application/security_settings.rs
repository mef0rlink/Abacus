use serde::{Deserialize, Serialize};

use crate::application::view_state::ThemeMode;
use crate::domain::date::LedgerDate;
use crate::errors::{codes, CoreError};

const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const SHANGHAI_OFFSET_SECONDS: i64 = 8 * 3_600;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoLockInterval {
    #[serde(rename = "immediate")]
    Immediate = 0,
    #[serde(rename = "one_minute")]
    OneMinute = 1,
    #[default]
    #[serde(rename = "five_minutes")]
    FiveMinutes = 5,
    #[serde(rename = "fifteen_minutes")]
    FifteenMinutes = 15,
    #[serde(rename = "thirty_minutes")]
    ThirtyMinutes = 30,
    #[serde(rename = "never")]
    Never = -1,
}

impl AutoLockInterval {
    pub const fn from_minutes(minutes: i32) -> Option<Self> {
        match minutes {
            0 => Some(Self::Immediate),
            1 => Some(Self::OneMinute),
            5 => Some(Self::FiveMinutes),
            15 => Some(Self::FifteenMinutes),
            30 => Some(Self::ThirtyMinutes),
            -1 => Some(Self::Never),
            _ => None,
        }
    }

    pub const fn minutes(self) -> i32 {
        match self {
            Self::Immediate => 0,
            Self::OneMinute => 1,
            Self::FiveMinutes => 5,
            Self::FifteenMinutes => 15,
            Self::ThirtyMinutes => 30,
            Self::Never => -1,
        }
    }

    pub const fn seconds(self) -> Option<i64> {
        match self {
            Self::Immediate => Some(0),
            Self::OneMinute => Some(60),
            Self::FiveMinutes => Some(5 * 60),
            Self::FifteenMinutes => Some(15 * 60),
            Self::ThirtyMinutes => Some(30 * 60),
            Self::Never => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupFrequency {
    #[default]
    Daily,
    Weekly,
}

impl BackupFrequency {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw {
            "daily" => Ok(Self::Daily),
            "weekly" => Ok(Self::Weekly),
            other => Err(CoreError::validation(
                codes::INVALID_BACKUP,
                format!("unsupported backup frequency '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecuritySettings {
    pub require_authentication_at_launch: bool,
    pub auto_lock: AutoLockInterval,
    pub windows_hello_enabled: bool,
    pub automatic_backup: bool,
    pub backup_frequency: BackupFrequency,
    pub backup_hour: u8,
    pub backup_minute: u8,
    pub backup_directory: Option<String>,
    pub last_backup_at: Option<i64>,
    pub automatic_backup_enabled_at: Option<i64>,
    pub appearance_theme: ThemeMode,
    pub daily_reminder_enabled: bool,
    pub empty_day_reminder_enabled: bool,
    pub reminder_hour: u8,
    pub reminder_minute: u8,
    #[serde(default = "default_true")]
    pub global_hotkey_enabled: bool,
    #[serde(default)]
    pub minimize_to_tray_on_close: bool,
}

fn default_true() -> bool {
    true
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            require_authentication_at_launch: true,
            auto_lock: AutoLockInterval::FiveMinutes,
            windows_hello_enabled: false,
            automatic_backup: false,
            backup_frequency: BackupFrequency::Daily,
            backup_hour: 22,
            backup_minute: 0,
            backup_directory: None,
            last_backup_at: None,
            automatic_backup_enabled_at: None,
            appearance_theme: ThemeMode::System,
            daily_reminder_enabled: false,
            empty_day_reminder_enabled: false,
            reminder_hour: 21,
            reminder_minute: 0,
            global_hotkey_enabled: true,
            minimize_to_tray_on_close: false,
        }
    }
}

impl SecuritySettings {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.backup_hour > 23 {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("backup_hour {} must be in 0..=23", self.backup_hour),
            ));
        }
        if self.backup_minute > 59 {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("backup_minute {} must be in 0..=59", self.backup_minute),
            ));
        }
        if self.reminder_hour > 23 {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("reminder_hour {} must be in 0..=23", self.reminder_hour),
            ));
        }
        if self.reminder_minute > 59 {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("reminder_minute {} must be in 0..=59", self.reminder_minute),
            ));
        }
        Ok(())
    }

    /// Pure integer Asia/Shanghai (`+08:00`) automatic backup due check.
    pub fn backup_is_due(&self, now_unix: i64) -> Result<bool, CoreError> {
        self.validate()?;
        if !self.automatic_backup {
            return Ok(false);
        }
        let has_dir = self
            .backup_directory
            .as_deref()
            .is_some_and(|d| !d.trim().is_empty());
        if !has_dir {
            return Ok(false);
        }

        let today = LedgerDate::from_unix_timestamp_shanghai(now_unix)?;
        let today_slot = shanghai_slot_unix(today, self.backup_hour, self.backup_minute)?;
        let most_recent_slot = match self.backup_frequency {
            BackupFrequency::Daily => {
                if now_unix >= today_slot {
                    today_slot
                } else {
                    shanghai_slot_unix(today.add_days(-1)?, self.backup_hour, self.backup_minute)?
                }
            }
            BackupFrequency::Weekly => {
                let week_start = today.week_range()?.start();
                let this_week_slot =
                    shanghai_slot_unix(week_start, self.backup_hour, self.backup_minute)?;
                if now_unix >= this_week_slot {
                    this_week_slot
                } else {
                    shanghai_slot_unix(
                        week_start.add_days(-7)?,
                        self.backup_hour,
                        self.backup_minute,
                    )?
                }
            }
        };

        let baseline = match (self.last_backup_at, self.automatic_backup_enabled_at) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        match baseline {
            Some(ts) => Ok(ts < most_recent_slot),
            None => Ok(now_unix >= today_slot),
        }
    }
}

pub(crate) fn shanghai_slot_unix(date: LedgerDate, hour: u8, minute: u8) -> Result<i64, CoreError> {
    date.to_epoch_days()
        .checked_mul(SECONDS_PER_DAY)
        .and_then(|d| d.checked_add(i64::from(hour) * SECONDS_PER_HOUR))
        .and_then(|d| d.checked_add(i64::from(minute) * SECONDS_PER_MINUTE))
        .and_then(|d| d.checked_sub(SHANGHAI_OFFSET_SECONDS))
        .ok_or_else(|| {
            CoreError::validation(codes::INVALID_DATE, "backup schedule timestamp overflow")
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSummary {
    pub created_at: i64,
    pub schema_version: i32,
    pub transaction_count: u64,
    pub budget_count: u64,
    pub category_count: u64,
    pub revision: u64,
}
