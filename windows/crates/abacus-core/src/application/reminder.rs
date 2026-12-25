use serde::{Deserialize, Serialize};

use crate::application::security_settings::{shanghai_slot_unix, SecuritySettings};
use crate::domain::date::LedgerDate;
use crate::errors::CoreError;

pub const DAILY_REMINDER_TITLE: &str = "Abacus 每日记账提醒";
pub const DAILY_REMINDER_BODY: &str = "记得记录今天的收支，让账本保持清晰完整。";
pub const EMPTY_DAY_REMINDER_TITLE: &str = "Abacus 今日尚未记账";
pub const EMPTY_DAY_REMINDER_BODY: &str = "今天还没有新的记账记录，花一分钟记一笔吧。";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderKind {
    DailyFixed,
    EmptyDayOnly,
}

impl ReminderKind {
    pub const fn title(self) -> &'static str {
        match self {
            Self::DailyFixed => DAILY_REMINDER_TITLE,
            Self::EmptyDayOnly => EMPTY_DAY_REMINDER_TITLE,
        }
    }

    pub const fn body(self) -> &'static str {
        match self {
            Self::DailyFixed => DAILY_REMINDER_BODY,
            Self::EmptyDayOnly => EMPTY_DAY_REMINDER_BODY,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledReminder {
    pub kind: ReminderKind,
    pub target_date: LedgerDate,
    pub fire_at_unix: i64,
    pub title: String,
    pub body: String,
}

impl ScheduledReminder {
    fn new(kind: ReminderKind, target_date: LedgerDate, fire_at_unix: i64) -> Self {
        Self {
            kind,
            target_date,
            fire_at_unix,
            title: kind.title().to_owned(),
            body: kind.body().to_owned(),
        }
    }
}

/// Computes the next generic (zero-amount) local reminder across the two independent switches.
///
/// - `daily_reminder_enabled`: fires daily at `reminder_hour:reminder_minute` (+08:00),
///   regardless of whether transactions were recorded today.
/// - `empty_day_reminder_enabled`: fires at `reminder_hour:reminder_minute` (+08:00) only if
///   no active transaction exists for `target_date`.
pub fn compute_next_reminder(
    settings: &SecuritySettings,
    now_unix: i64,
    has_record_today: bool,
    last_fired_daily_date: Option<LedgerDate>,
    last_fired_empty_date: Option<LedgerDate>,
) -> Result<Option<ScheduledReminder>, CoreError> {
    settings.validate()?;
    if !settings.daily_reminder_enabled && !settings.empty_day_reminder_enabled {
        return Ok(None);
    }

    let today = LedgerDate::from_unix_timestamp_shanghai(now_unix)?;
    let tomorrow = today.next_day()?;
    let today_slot = shanghai_slot_unix(today, settings.reminder_hour, settings.reminder_minute)?;
    let tomorrow_slot =
        shanghai_slot_unix(tomorrow, settings.reminder_hour, settings.reminder_minute)?;

    let mut candidates: Vec<ScheduledReminder> = Vec::with_capacity(2);

    if settings.daily_reminder_enabled {
        let already_fired_today = last_fired_daily_date == Some(today);
        if !already_fired_today && today_slot >= now_unix {
            candidates.push(ScheduledReminder::new(
                ReminderKind::DailyFixed,
                today,
                today_slot,
            ));
        } else {
            candidates.push(ScheduledReminder::new(
                ReminderKind::DailyFixed,
                tomorrow,
                tomorrow_slot,
            ));
        }
    }

    if settings.empty_day_reminder_enabled {
        let already_fired_today = last_fired_empty_date == Some(today);
        if !already_fired_today && !has_record_today && today_slot >= now_unix {
            candidates.push(ScheduledReminder::new(
                ReminderKind::EmptyDayOnly,
                today,
                today_slot,
            ));
        } else {
            candidates.push(ScheduledReminder::new(
                ReminderKind::EmptyDayOnly,
                tomorrow,
                tomorrow_slot,
            ));
        }
    }

    candidates.sort_by_key(|item| {
        let tie_breaker = match item.kind {
            ReminderKind::EmptyDayOnly => 0_u8,
            ReminderKind::DailyFixed => 1_u8,
        };
        (item.fire_at_unix, tie_breaker)
    });

    Ok(candidates.into_iter().next())
}

/// Evaluates whether a reminder slot has reached or passed `now_unix` for `today`
/// without firing a duplicate notification on the same day.
pub fn due_reminders_now(
    settings: &SecuritySettings,
    now_unix: i64,
    has_record_today: bool,
    last_fired_daily_date: Option<LedgerDate>,
    last_fired_empty_date: Option<LedgerDate>,
) -> Result<Vec<ScheduledReminder>, CoreError> {
    settings.validate()?;
    let today = LedgerDate::from_unix_timestamp_shanghai(now_unix)?;
    let today_slot = shanghai_slot_unix(today, settings.reminder_hour, settings.reminder_minute)?;
    if now_unix < today_slot {
        return Ok(Vec::new());
    }
    let mut due = Vec::new();
    if settings.empty_day_reminder_enabled
        && !has_record_today
        && last_fired_empty_date != Some(today)
    {
        due.push(ScheduledReminder::new(
            ReminderKind::EmptyDayOnly,
            today,
            today_slot,
        ));
    }
    if settings.daily_reminder_enabled && last_fired_daily_date != Some(today) {
        due.push(ScheduledReminder::new(
            ReminderKind::DailyFixed,
            today,
            today_slot,
        ));
    }
    Ok(due)
}
