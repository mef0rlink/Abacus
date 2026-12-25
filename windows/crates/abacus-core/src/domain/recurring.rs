use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::domain::date::{days_in_month, LedgerDate};
use crate::domain::money::Money;
use crate::errors::{codes, CoreError};

pub const MAX_RECURRING_NOTE_CHARS: usize = 120;
pub const MAX_RECURRING_CATCHUP_DAYS: i64 = 366;
pub const MAX_RECURRING_OCCURRENCES_PER_RUN: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RecurringCadence {
    Daily,
    Weekly { weekday_iso: u8 },
    Monthly { day_of_month: u8 },
}

impl RecurringCadence {
    pub const fn kind_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly { .. } => "weekly",
            Self::Monthly { .. } => "monthly",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecurringExecutionMode {
    #[default]
    Automatic,
    Confirmation,
}

impl RecurringExecutionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Confirmation => "confirmation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecurringOccurrenceStatus {
    Pending,
    Recorded,
    Skipped,
    Failed,
}

impl RecurringOccurrenceStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Recorded => "recorded",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw.trim() {
            "pending" => Ok(Self::Pending),
            "recorded" => Ok(Self::Recorded),
            "skipped" => Ok(Self::Skipped),
            "failed" => Ok(Self::Failed),
            other => Err(CoreError::validation(
                codes::INVALID_RECURRING_RULE,
                format!("unknown recurring occurrence status '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringRuleTemplate {
    pub amount_cents: i64,
    pub cadence: RecurringCadence,
    #[serde(default)]
    pub execution_mode: RecurringExecutionMode,
    pub start_date: LedgerDate,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub budget_ids: Vec<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringRule {
    pub id: String,
    pub name: String,
    pub template: RecurringRuleTemplate,
    pub is_enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringOccurrence {
    pub id: String,
    pub rule_id: String,
    pub occurrence_key: String,
    pub due_date: LedgerDate,
    pub status: RecurringOccurrenceStatus,
    pub transaction_id: Option<String>,
    pub created_at: i64,
}

pub fn validate_recurring_rule(
    name: &str,
    template: &RecurringRuleTemplate,
) -> Result<(), CoreError> {
    if name.trim().is_empty() {
        return Err(CoreError::validation(
            codes::EMPTY_NAME,
            "recurring rule name must not be empty",
        ));
    }
    let amt = Money::from_positive_cents(template.amount_cents)?;
    if amt.cents() > Money::MAX_BUSINESS_AMOUNT_CENTS {
        return Err(CoreError::coded(
            crate::errors::ErrorCode::AmountOverflow,
            format!(
                "recurring rule amount exceeds business limit: {}",
                amt.cents()
            ),
        ));
    }
    match template.cadence {
        RecurringCadence::Daily => {}
        RecurringCadence::Weekly { weekday_iso } => {
            if !(1..=7).contains(&weekday_iso) {
                return Err(CoreError::validation(
                    codes::INVALID_RECURRING_RULE,
                    format!("weekly weekday_iso must be in 1..=7, got {weekday_iso}"),
                ));
            }
        }
        RecurringCadence::Monthly { day_of_month } => {
            if !(1..=31).contains(&day_of_month) {
                return Err(CoreError::validation(
                    codes::INVALID_RECURRING_RULE,
                    format!("monthly day_of_month must be in 1..=31, got {day_of_month}"),
                ));
            }
        }
    }
    let mut seen_budgets = HashSet::new();
    for bid in &template.budget_ids {
        let trimmed = bid.trim();
        if trimmed.is_empty() {
            return Err(CoreError::validation(
                codes::INVALID_RECURRING_RULE,
                "recurring rule budget_id must not be empty",
            ));
        }
        if !seen_budgets.insert(trimmed.to_owned()) {
            return Err(CoreError::validation(
                codes::DUPLICATE_BUDGET_LINK,
                format!("duplicate budget_id '{trimmed}' in recurring rule"),
            ));
        }
    }
    if template.note.chars().count() > MAX_RECURRING_NOTE_CHARS {
        return Err(CoreError::validation(
            codes::INVALID_RECURRING_RULE,
            format!("recurring rule note exceeds {MAX_RECURRING_NOTE_CHARS} characters"),
        ));
    }
    Ok(())
}

/// Resolves the actual due date for a monthly recurring rule (`IMP-001`).
/// Short months clamp 29/30/31 to the last day of that month without altering future months.
pub fn monthly_due_date(year: i32, month: u8, configured_day: u8) -> Result<LedgerDate, CoreError> {
    if !(1..=31).contains(&configured_day) {
        return Err(CoreError::validation(
            codes::INVALID_RECURRING_RULE,
            format!("monthly day_of_month must be in 1..=31, got {configured_day}"),
        ));
    }
    let max_day = days_in_month(year, month);
    if max_day == 0 {
        return Err(CoreError::validation(
            codes::INVALID_DATE,
            format!("month out of range: {year}-{month:02}"),
        ));
    }
    LedgerDate::new(year, month, configured_day.min(max_day))
}

fn next_month_ym(year: i32, month: u8) -> Result<(i32, u8), CoreError> {
    if month == 12 {
        let next_y = year.checked_add(1).ok_or_else(|| {
            CoreError::validation(codes::INVALID_DATE, "year overflow computing next month")
        })?;
        Ok((next_y, 1))
    } else {
        Ok((year, month + 1))
    }
}

/// Lists all due dates in `[effective_from, to_inclusive]` in ascending order.
/// Applies a bounded lookback (`MAX_RECURRING_CATCHUP_DAYS`) and count cap to prevent unbounded loops.
pub fn due_dates_in_range(
    template: &RecurringRuleTemplate,
    from_inclusive: LedgerDate,
    to_inclusive: LedgerDate,
) -> Result<Vec<LedgerDate>, CoreError> {
    if from_inclusive > to_inclusive {
        return Ok(Vec::new());
    }
    let lookback_floor = to_inclusive.add_days(-MAX_RECURRING_CATCHUP_DAYS)?;
    let effective_from = from_inclusive.max(template.start_date).max(lookback_floor);
    if effective_from > to_inclusive {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    match template.cadence {
        RecurringCadence::Daily => {
            let mut cursor = effective_from;
            while cursor <= to_inclusive && out.len() < MAX_RECURRING_OCCURRENCES_PER_RUN {
                out.push(cursor);
                cursor = cursor.next_day()?;
            }
        }
        RecurringCadence::Weekly { weekday_iso } => {
            if !(1..=7).contains(&weekday_iso) {
                return Err(CoreError::validation(
                    codes::INVALID_RECURRING_RULE,
                    format!("weekly weekday_iso must be in 1..=7, got {weekday_iso}"),
                ));
            }
            let current_wd = i64::from(effective_from.weekday_iso());
            let target_wd = i64::from(weekday_iso);
            let offset = (target_wd - current_wd).rem_euclid(7);
            let mut cursor = effective_from.add_days(offset)?;
            while cursor <= to_inclusive && out.len() < MAX_RECURRING_OCCURRENCES_PER_RUN {
                out.push(cursor);
                cursor = cursor.add_days(7)?;
            }
        }
        RecurringCadence::Monthly { day_of_month } => {
            let mut year = effective_from.year();
            let mut month = effective_from.month();
            loop {
                let candidate = monthly_due_date(year, month, day_of_month)?;
                if candidate > to_inclusive {
                    break;
                }
                if candidate >= effective_from {
                    out.push(candidate);
                    if out.len() >= MAX_RECURRING_OCCURRENCES_PER_RUN {
                        break;
                    }
                }
                let (ny, nm) = next_month_ym(year, month)?;
                year = ny;
                month = nm;
            }
        }
    }
    Ok(out)
}

/// Computes the next due date on or after `from_date` (respecting `template.start_date`).
pub fn next_due_date_on_or_after(
    template: &RecurringRuleTemplate,
    from_date: LedgerDate,
) -> Result<LedgerDate, CoreError> {
    let base = from_date.max(template.start_date);
    match template.cadence {
        RecurringCadence::Daily => Ok(base),
        RecurringCadence::Weekly { weekday_iso } => {
            if !(1..=7).contains(&weekday_iso) {
                return Err(CoreError::validation(
                    codes::INVALID_RECURRING_RULE,
                    format!("weekly weekday_iso must be in 1..=7, got {weekday_iso}"),
                ));
            }
            let offset = (i64::from(weekday_iso) - i64::from(base.weekday_iso())).rem_euclid(7);
            base.add_days(offset)
        }
        RecurringCadence::Monthly { day_of_month } => {
            let this_month = monthly_due_date(base.year(), base.month(), day_of_month)?;
            if this_month >= base {
                Ok(this_month)
            } else {
                let (ny, nm) = next_month_ym(base.year(), base.month())?;
                monthly_due_date(ny, nm, day_of_month)
            }
        }
    }
}
