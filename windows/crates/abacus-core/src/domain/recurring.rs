use std::collections::{BTreeMap, HashSet};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringPauseInterval {
    /// Inclusive Shanghai local date when the rule was paused/disabled.
    pub paused_from: LedgerDate,
    /// Exclusive Shanghai local date when the rule was re-enabled (`None` while paused).
    #[serde(default)]
    pub paused_until: Option<LedgerDate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringTemplateSnapshot {
    pub amount_cents: i64,
    pub cadence: RecurringCadence,
    #[serde(default)]
    pub execution_mode: RecurringExecutionMode,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub budget_ids: Vec<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringHistorySegment {
    pub from_date: LedgerDate,
    pub to_date: LedgerDate,
    pub amount_cents: i64,
    pub cadence: RecurringCadence,
    #[serde(default)]
    pub execution_mode: RecurringExecutionMode,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub budget_ids: Vec<String>,
    #[serde(default)]
    pub note: String,
}

impl RecurringHistorySegment {
    pub fn to_snapshot(&self) -> RecurringTemplateSnapshot {
        RecurringTemplateSnapshot {
            amount_cents: self.amount_cents,
            cadence: self.cadence,
            execution_mode: self.execution_mode,
            category_id: self.category_id.clone(),
            budget_ids: self.budget_ids.clone(),
            note: self.note.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringDatedOccurrence {
    pub due_date: LedgerDate,
    pub snapshot: RecurringTemplateSnapshot,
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
    #[serde(default)]
    pub paused_intervals: Vec<RecurringPauseInterval>,
    /// Optional effective floor date for schedule generation (N3).
    /// When editing a rule without explicit historical backfill, set to `today + 1`
    /// so past due dates are not silently rewritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_effective_from: Option<LedgerDate>,
    /// Archived historical active segments before prospective template edits (F02/F03).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history_segments: Vec<RecurringHistorySegment>,
    /// Frozen snapshots for rare overlapping pending occurrences whose `due_date >= effective_start_date` (F03).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_snapshots: BTreeMap<String, RecurringTemplateSnapshot>,
}

impl RecurringRuleTemplate {
    /// Returns the effective inclusive start date for schedule generation and lookback.
    pub fn effective_start_date(&self) -> LedgerDate {
        match self.schedule_effective_from {
            Some(eff) => self.start_date.max(eff),
            None => self.start_date,
        }
    }

    /// Returns a snapshot of the current active template fields.
    pub fn current_snapshot(&self) -> RecurringTemplateSnapshot {
        RecurringTemplateSnapshot {
            amount_cents: self.amount_cents,
            cadence: self.cadence,
            execution_mode: self.execution_mode,
            category_id: self.category_id.clone(),
            budget_ids: self.budget_ids.clone(),
            note: self.note.clone(),
        }
    }

    /// Returns the earliest inclusive active date across archived history segments and current segment.
    pub fn earliest_active_start_date(&self) -> LedgerDate {
        self.history_segments
            .iter()
            .map(|s| s.from_date)
            .fold(self.effective_start_date(), |acc, d| acc.min(d))
    }

    /// Resolves the frozen template snapshot governing `due_date` (F03 Option A).
    pub fn resolve_occurrence_snapshot(&self, due_date: LedgerDate) -> RecurringTemplateSnapshot {
        let key = due_date.to_iso_string();
        if let Some(snap) = self.pending_snapshots.get(&key) {
            return snap.clone();
        }
        if due_date < self.effective_start_date() {
            if let Some(seg) = self
                .history_segments
                .iter()
                .rev()
                .find(|s| s.from_date <= due_date && due_date <= s.to_date)
            {
                return seg.to_snapshot();
            }
        }
        self.current_snapshot()
    }

    /// Prunes processed occurrence keys and freezes any pending occurrence whose resolved snapshot
    /// would change between `previous` and `self` (F03 Option A).
    pub fn prune_and_freeze_pending_snapshots(
        &mut self,
        previous: &RecurringRuleTemplate,
        pending_keys: &HashSet<String>,
    ) {
        self.pending_snapshots
            .retain(|key, _| pending_keys.contains(key));
        for key in pending_keys {
            let Ok(due_date) = LedgerDate::parse(key) else {
                continue;
            };
            let old_snap = previous.resolve_occurrence_snapshot(due_date);
            let new_snap = self.resolve_occurrence_snapshot(due_date);
            if old_snap != new_snap {
                self.pending_snapshots.insert(key.clone(), old_snap);
            }
        }
    }

    /// Records that the rule was disabled starting on `date` (inclusive).
    pub fn record_disabled_on(&mut self, date: LedgerDate) {
        if self
            .paused_intervals
            .last()
            .is_some_and(|iv| iv.paused_until.is_none())
        {
            return;
        }
        self.paused_intervals.push(RecurringPauseInterval {
            paused_from: date,
            paused_until: None,
        });
    }

    /// Closes any open pause interval on `date` (exclusive), removing empty same-day pauses.
    pub fn record_enabled_on(&mut self, date: LedgerDate) {
        if let Some(last) = self.paused_intervals.last_mut() {
            if last.paused_until.is_none() {
                if date <= last.paused_from {
                    self.paused_intervals.pop();
                } else {
                    last.paused_until = Some(date);
                }
            }
        }
    }

    /// Returns `true` if `date` falls within any half-open pause interval `[paused_from, paused_until)`.
    pub fn is_date_paused(&self, date: LedgerDate) -> bool {
        self.paused_intervals
            .iter()
            .any(|iv| date >= iv.paused_from && iv.paused_until.is_none_or(|until| date < until))
    }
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

pub fn recurring_rule_create_fingerprint_preimage(
    name: &str,
    template: &RecurringRuleTemplate,
    is_enabled: bool,
) -> String {
    let mut parts = Vec::with_capacity(12 + template.budget_ids.len());
    let push_str = |buf: &mut Vec<String>, label: &str, value: &str| {
        buf.push(format!("{label}={}:{}", value.len(), value));
    };
    parts.push("cmd=create_recurring_rule".to_owned());
    push_str(&mut parts, "name", name.trim());
    parts.push(format!("amount={}", template.amount_cents));
    match template.cadence {
        RecurringCadence::Daily => parts.push("cadence=daily".to_owned()),
        RecurringCadence::Weekly { weekday_iso } => {
            parts.push(format!("cadence=weekly:{weekday_iso}"));
        }
        RecurringCadence::Monthly { day_of_month } => {
            parts.push(format!("cadence=monthly:{day_of_month}"));
        }
    }
    push_str(&mut parts, "mode", template.execution_mode.as_str());
    push_str(&mut parts, "start", &template.start_date.to_iso_string());
    match template.category_id.as_deref() {
        Some(cid) => push_str(&mut parts, "cat", cid),
        None => parts.push("cat=none".to_owned()),
    }
    parts.push(format!("budgets_len={}", template.budget_ids.len()));
    for (idx, bid) in template.budget_ids.iter().enumerate() {
        parts.push(format!("b{idx}={}:{}", bid.len(), bid));
    }
    push_str(&mut parts, "note", &template.note);
    parts.push(format!("enabled={}", i64::from(is_enabled)));
    parts.join("|")
}

pub fn recurring_rule_state_fingerprint(rule: &RecurringRule) -> String {
    let mut parts = Vec::with_capacity(
        16 + rule.template.budget_ids.len()
            + rule.template.paused_intervals.len()
            + rule.template.history_segments.len()
            + rule.template.pending_snapshots.len(),
    );
    let push_str = |buf: &mut Vec<String>, label: &str, value: &str| {
        buf.push(format!("{label}={}:{}", value.len(), value));
    };

    push_str(&mut parts, "id", &rule.id);
    push_str(&mut parts, "name", rule.name.trim());
    parts.push(format!("enabled={}", i64::from(rule.is_enabled)));
    parts.push(format!("updated_at={}", rule.updated_at));
    parts.push(format!("amount={}", rule.template.amount_cents));
    match rule.template.cadence {
        RecurringCadence::Daily => parts.push("cadence=daily".to_owned()),
        RecurringCadence::Weekly { weekday_iso } => {
            parts.push(format!("cadence=weekly:{weekday_iso}"));
        }
        RecurringCadence::Monthly { day_of_month } => {
            parts.push(format!("cadence=monthly:{day_of_month}"));
        }
    }
    push_str(&mut parts, "mode", rule.template.execution_mode.as_str());
    push_str(
        &mut parts,
        "start",
        &rule.template.start_date.to_iso_string(),
    );
    match rule.template.schedule_effective_from {
        Some(eff) => push_str(&mut parts, "eff", &eff.to_iso_string()),
        None => parts.push("eff=none".to_owned()),
    }
    match rule.template.category_id.as_deref() {
        Some(cid) => push_str(&mut parts, "cat", cid),
        None => parts.push("cat=none".to_owned()),
    }
    parts.push(format!("budgets_len={}", rule.template.budget_ids.len()));
    for (idx, bid) in rule.template.budget_ids.iter().enumerate() {
        parts.push(format!("b{idx}={}:{}", bid.len(), bid));
    }
    push_str(&mut parts, "note", &rule.template.note);
    parts.push(format!(
        "pauses_len={}",
        rule.template.paused_intervals.len()
    ));
    for (idx, iv) in rule.template.paused_intervals.iter().enumerate() {
        let until = iv
            .paused_until
            .map(|d| d.to_iso_string())
            .unwrap_or_else(|| "open".to_owned());
        parts.push(format!(
            "p{idx}={}..{}",
            iv.paused_from.to_iso_string(),
            until
        ));
    }
    parts.push(format!("hist_len={}", rule.template.history_segments.len()));
    for (idx, seg) in rule.template.history_segments.iter().enumerate() {
        let cad = match seg.cadence {
            RecurringCadence::Daily => "daily".to_owned(),
            RecurringCadence::Weekly { weekday_iso } => format!("weekly:{weekday_iso}"),
            RecurringCadence::Monthly { day_of_month } => format!("monthly:{day_of_month}"),
        };
        let cat = seg.category_id.as_deref().unwrap_or("");
        let budgets = seg.budget_ids.join(",");
        parts.push(format!(
            "h{idx}={}..{}|{}|{cad}|{}|{}:{cat}|{}:{budgets}|{}:{}",
            seg.from_date.to_iso_string(),
            seg.to_date.to_iso_string(),
            seg.amount_cents,
            seg.execution_mode.as_str(),
            cat.len(),
            budgets.len(),
            seg.note.len(),
            seg.note
        ));
    }
    parts.push(format!(
        "psnap_len={}",
        rule.template.pending_snapshots.len()
    ));
    for (key, snap) in &rule.template.pending_snapshots {
        let cad = match snap.cadence {
            RecurringCadence::Daily => "daily".to_owned(),
            RecurringCadence::Weekly { weekday_iso } => format!("weekly:{weekday_iso}"),
            RecurringCadence::Monthly { day_of_month } => format!("monthly:{day_of_month}"),
        };
        let cat = snap.category_id.as_deref().unwrap_or("");
        let budgets = snap.budget_ids.join(",");
        parts.push(format!(
            "ps={}:{key}|{}|{cad}|{}|{}:{cat}|{}:{budgets}|{}:{}",
            key.len(),
            snap.amount_cents,
            snap.execution_mode.as_str(),
            cat.len(),
            budgets.len(),
            snap.note.len(),
            snap.note
        ));
    }
    parts.join("|")
}

fn validate_snapshot_fields(
    amount_cents: i64,
    cadence: RecurringCadence,
    budget_ids: &[String],
    note: &str,
) -> Result<(), CoreError> {
    let amt = Money::from_positive_cents(amount_cents)?;
    if amt.cents() > Money::MAX_BUSINESS_AMOUNT_CENTS {
        return Err(CoreError::coded(
            crate::errors::ErrorCode::AmountOverflow,
            format!(
                "recurring rule amount exceeds business limit: {}",
                amt.cents()
            ),
        ));
    }
    match cadence {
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
    for bid in budget_ids {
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
    if note.chars().count() > MAX_RECURRING_NOTE_CHARS {
        return Err(CoreError::validation(
            codes::INVALID_RECURRING_RULE,
            format!("recurring rule note exceeds {MAX_RECURRING_NOTE_CHARS} characters"),
        ));
    }
    Ok(())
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
    validate_snapshot_fields(
        template.amount_cents,
        template.cadence,
        &template.budget_ids,
        &template.note,
    )?;
    for seg in &template.history_segments {
        if seg.from_date > seg.to_date {
            return Err(CoreError::validation(
                codes::INVALID_DATE_RANGE,
                "recurring rule history segment from_date must not exceed to_date",
            ));
        }
        validate_snapshot_fields(seg.amount_cents, seg.cadence, &seg.budget_ids, &seg.note)?;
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

/// Describes recurring due dates earlier than the bounded `MAX_RECURRING_CATCHUP_DAYS` window
/// that have not been recorded/skipped/pending yet (R22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecurringLookbackTruncation {
    pub skipped_start_date: LedgerDate,
    pub skipped_end_date: LedgerDate,
    pub skipped_count: u64,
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
    let effective_from = from_inclusive
        .max(template.effective_start_date())
        .max(lookback_floor);
    due_dates_in_explicit_range(
        template,
        effective_from,
        to_inclusive,
        MAX_RECURRING_OCCURRENCES_PER_RUN,
    )
}

/// Lists all due dates in `[max(from_inclusive, template.start_date), to_inclusive]` in ascending
/// order without clamping to the `MAX_RECURRING_CATCHUP_DAYS` window (R22). Respects pause
/// intervals and caps output at `max_count`.
pub fn due_dates_in_explicit_range(
    template: &RecurringRuleTemplate,
    from_inclusive: LedgerDate,
    to_inclusive: LedgerDate,
    max_count: usize,
) -> Result<Vec<LedgerDate>, CoreError> {
    if max_count == 0 || from_inclusive > to_inclusive {
        return Ok(Vec::new());
    }
    let effective_from = from_inclusive.max(template.effective_start_date());
    if effective_from > to_inclusive {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    match template.cadence {
        RecurringCadence::Daily => {
            let mut cursor = effective_from;
            while cursor <= to_inclusive && out.len() < max_count {
                if !template.is_date_paused(cursor) {
                    out.push(cursor);
                }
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
            while cursor <= to_inclusive && out.len() < max_count {
                if !template.is_date_paused(cursor) {
                    out.push(cursor);
                }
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
                if candidate >= effective_from && !template.is_date_paused(candidate) {
                    out.push(candidate);
                    if out.len() >= max_count {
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

fn visit_segment_dates(
    template: &RecurringRuleTemplate,
    cadence: RecurringCadence,
    seg_from: LedgerDate,
    seg_to: LedgerDate,
    mut on_date: impl FnMut(LedgerDate),
) -> Result<(), CoreError> {
    if seg_from > seg_to {
        return Ok(());
    }
    match cadence {
        RecurringCadence::Daily => {
            let mut cursor = seg_from;
            while cursor <= seg_to {
                if !template.is_date_paused(cursor) {
                    on_date(cursor);
                }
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
            let current_wd = i64::from(seg_from.weekday_iso());
            let target_wd = i64::from(weekday_iso);
            let offset = (target_wd - current_wd).rem_euclid(7);
            let mut cursor = seg_from.add_days(offset)?;
            while cursor <= seg_to {
                if !template.is_date_paused(cursor) {
                    on_date(cursor);
                }
                cursor = cursor.add_days(7)?;
            }
        }
        RecurringCadence::Monthly { day_of_month } => {
            let mut year = seg_from.year();
            let mut month = seg_from.month();
            loop {
                let candidate = monthly_due_date(year, month, day_of_month)?;
                if candidate > seg_to {
                    break;
                }
                if candidate >= seg_from && !template.is_date_paused(candidate) {
                    on_date(candidate);
                }
                let (ny, nm) = next_month_ym(year, month)?;
                year = ny;
                month = nm;
            }
        }
    }
    Ok(())
}

/// Evaluates all uncreated due dates strictly before `today - MAX_RECURRING_CATCHUP_DAYS`
/// across both archived `history_segments` and the current active segment (F02/R22).
fn visit_uncreated_before_lookback(
    template: &RecurringRuleTemplate,
    today: LedgerDate,
    existing_keys: &HashSet<String>,
    mut on_occurrence: impl FnMut(LedgerDate, &RecurringTemplateSnapshot),
) -> Result<(), CoreError> {
    let lookback_floor = today.add_days(-MAX_RECURRING_CATCHUP_DAYS)?;
    if template.earliest_active_start_date() >= lookback_floor {
        return Ok(());
    }
    let window_end = lookback_floor.add_days(-1)?;
    let mut seen: HashSet<LedgerDate> = HashSet::new();

    for seg in &template.history_segments {
        let seg_end = seg.to_date.min(window_end);
        if seg.from_date > seg_end {
            continue;
        }
        let snap = seg.to_snapshot();
        visit_segment_dates(template, seg.cadence, seg.from_date, seg_end, |candidate| {
            if seen.insert(candidate) && !existing_keys.contains(&candidate.to_iso_string()) {
                on_occurrence(candidate, &snap);
            }
        })?;
    }

    let current_start = template.effective_start_date();
    if current_start <= window_end {
        let current_snap = template.current_snapshot();
        visit_segment_dates(
            template,
            template.cadence,
            current_start,
            window_end,
            |candidate| {
                if seen.insert(candidate) && !existing_keys.contains(&candidate.to_iso_string()) {
                    on_occurrence(candidate, &current_snap);
                }
            },
        )?;
    }

    Ok(())
}

/// Computes any uncreated due dates strictly before `today - MAX_RECURRING_CATCHUP_DAYS` (R22).
pub fn compute_lookback_truncation(
    template: &RecurringRuleTemplate,
    today: LedgerDate,
    existing_keys: &HashSet<String>,
) -> Result<Option<RecurringLookbackTruncation>, CoreError> {
    let mut first_skipped: Option<LedgerDate> = None;
    let mut last_skipped: Option<LedgerDate> = None;
    let mut skipped_count: u64 = 0;

    visit_uncreated_before_lookback(template, today, existing_keys, |candidate, _| {
        first_skipped = Some(match first_skipped {
            Some(existing) => existing.min(candidate),
            None => candidate,
        });
        last_skipped = Some(match last_skipped {
            Some(existing) => existing.max(candidate),
            None => candidate,
        });
        skipped_count = skipped_count.saturating_add(1);
    })?;

    match (first_skipped, last_skipped) {
        (Some(start), Some(end)) if skipped_count > 0 => Ok(Some(RecurringLookbackTruncation {
            skipped_start_date: start,
            skipped_end_date: end,
            skipped_count,
        })),
        _ => Ok(None),
    }
}

/// Collects up to `max_count` uncreated due dates strictly before the 366-day lookback floor
/// in ascending date order, each carrying its owning segment's template snapshot (F02/R22).
pub fn catchup_due_dates_before_lookback(
    template: &RecurringRuleTemplate,
    today: LedgerDate,
    existing_keys: &HashSet<String>,
    max_count: usize,
) -> Result<Vec<RecurringDatedOccurrence>, CoreError> {
    if max_count == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    visit_uncreated_before_lookback(template, today, existing_keys, |due_date, snap| {
        let resolved = if template
            .pending_snapshots
            .contains_key(&due_date.to_iso_string())
        {
            template.resolve_occurrence_snapshot(due_date)
        } else {
            snap.clone()
        };
        out.push(RecurringDatedOccurrence {
            due_date,
            snapshot: resolved,
        });
    })?;
    out.sort_by_key(|item| item.due_date);
    out.truncate(max_count);
    Ok(out)
}

/// Computes the next due date on or after `from_date` (respecting `template.start_date`).
pub fn next_due_date_on_or_after(
    template: &RecurringRuleTemplate,
    from_date: LedgerDate,
) -> Result<LedgerDate, CoreError> {
    let base = from_date.max(template.effective_start_date());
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

/// Unified pure next-due-date evaluator shared by preview, save, toggle, and card display (F04/R33).
pub fn compute_next_due_date(
    template: &RecurringRuleTemplate,
    is_enabled: bool,
    today: LedgerDate,
    today_is_processed: bool,
) -> Result<Option<LedgerDate>, CoreError> {
    if !is_enabled {
        return Ok(None);
    }
    let base = if today_is_processed {
        today.next_day()?
    } else {
        today
    };
    Ok(Some(next_due_date_on_or_after(template, base)?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecurringRuleDraft {
    pub name: String,
    pub amount_cents: i64,
    pub cadence: RecurringCadence,
    pub execution_mode: RecurringExecutionMode,
    pub start_date: LedgerDate,
    pub category_id: Option<String>,
    pub budget_ids: Vec<String>,
    pub note: String,
    pub is_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecurringTransitionPlan {
    pub template_changed: bool,
    pub pure_reenable: bool,
    pub pre_settle_old_through: Option<LedgerDate>,
    pub default_effective_from: Option<LedgerDate>,
    pub default_template: RecurringRuleTemplate,
    pub default_catchup_new_rule: bool,
    pub next_due_date_future_only: Option<LedgerDate>,
    pub backfill_candidates: Vec<LedgerDate>,
    pub backfill_truncated_before_window_count: u64,
    pub backfill_template: RecurringRuleTemplate,
}

fn archive_old_segment_through(
    segments: &mut Vec<RecurringHistorySegment>,
    existing: &RecurringRuleTemplate,
    seg_end: LedgerDate,
) {
    let seg_start = existing.effective_start_date();
    if seg_start <= seg_end {
        segments.push(RecurringHistorySegment {
            from_date: seg_start,
            to_date: seg_end,
            amount_cents: existing.amount_cents,
            cadence: existing.cadence,
            execution_mode: existing.execution_mode,
            category_id: existing.category_id.clone(),
            budget_ids: existing.budget_ids.clone(),
            note: existing.note.clone(),
        });
    }
}

fn pause_end_before(
    existing: &RecurringRuleTemplate,
    today: LedgerDate,
) -> Result<LedgerDate, CoreError> {
    let paused_from = existing
        .paused_intervals
        .last()
        .filter(|iv| iv.paused_until.is_none())
        .map(|iv| iv.paused_from)
        .unwrap_or(today);
    let before_pause = paused_from.add_days(-1)?;
    let yesterday = today.add_days(-1)?;
    Ok(before_pause.min(yesterday))
}

/// Single pure transition evaluator shared by edit preview, edit save, and list toggle (F02/F04/X1).
pub fn evaluate_recurring_rule_transition(
    existing: &RecurringRule,
    draft: &RecurringRuleDraft,
    today: LedgerDate,
    existing_keys: &HashSet<String>,
    today_is_processed: bool,
) -> Result<RecurringTransitionPlan, CoreError> {
    let mut base_template = RecurringRuleTemplate {
        amount_cents: draft.amount_cents,
        cadence: draft.cadence,
        execution_mode: draft.execution_mode,
        start_date: draft.start_date,
        category_id: draft.category_id.clone(),
        budget_ids: draft.budget_ids.clone(),
        note: draft.note.clone(),
        paused_intervals: existing.template.paused_intervals.clone(),
        schedule_effective_from: existing.template.schedule_effective_from,
        history_segments: existing.template.history_segments.clone(),
        pending_snapshots: existing.template.pending_snapshots.clone(),
    };
    if existing.is_enabled && !draft.is_enabled {
        base_template.record_disabled_on(today);
    } else if !existing.is_enabled && draft.is_enabled {
        base_template.record_enabled_on(today);
    }
    validate_recurring_rule(&draft.name, &base_template)?;

    let template_changed = existing.template.amount_cents != base_template.amount_cents
        || existing.template.cadence != base_template.cadence
        || existing.template.execution_mode != base_template.execution_mode
        || existing.template.start_date != base_template.start_date
        || existing.template.category_id != base_template.category_id
        || existing.template.budget_ids != base_template.budget_ids
        || existing.template.note != base_template.note;
    let pure_reenable = !existing.is_enabled && draft.is_enabled && !template_changed;

    let pre_settle_old_through = match (existing.is_enabled, draft.is_enabled) {
        (true, true) => Some(today),
        (true, false) => Some(today.add_days(-1)?),
        (false, _) => None,
    };

    let mut default_template = base_template.clone();
    let default_effective_from: Option<LedgerDate>;
    let default_catchup_new_rule: bool;

    match (existing.is_enabled, draft.is_enabled) {
        (true, true) => {
            if !template_changed {
                default_effective_from = Some(existing.template.effective_start_date());
                default_catchup_new_rule = false;
            } else {
                archive_old_segment_through(
                    &mut default_template.history_segments,
                    &existing.template,
                    today,
                );
                let eff = today.next_day()?.max(draft.start_date);
                default_template.schedule_effective_from = Some(eff);
                default_effective_from = Some(eff);
                default_catchup_new_rule = false;
            }
        }
        (true, false) => {
            if template_changed {
                archive_old_segment_through(
                    &mut default_template.history_segments,
                    &existing.template,
                    today.add_days(-1)?,
                );
                default_template.schedule_effective_from = Some(today.max(draft.start_date));
            }
            default_effective_from = None;
            default_catchup_new_rule = false;
        }
        (false, false) => {
            if template_changed {
                let seg_end = pause_end_before(&existing.template, today)?;
                archive_old_segment_through(
                    &mut default_template.history_segments,
                    &existing.template,
                    seg_end,
                );
                default_template.schedule_effective_from = Some(today.max(draft.start_date));
            }
            default_effective_from = None;
            default_catchup_new_rule = false;
        }
        (false, true) => {
            let eff = today.max(draft.start_date);
            if template_changed || existing.template.effective_start_date() < eff {
                let seg_end = pause_end_before(&existing.template, today)?;
                archive_old_segment_through(
                    &mut default_template.history_segments,
                    &existing.template,
                    seg_end,
                );
            }
            default_template.schedule_effective_from = Some(eff);
            default_effective_from = Some(eff);
            default_catchup_new_rule = true;
        }
    }

    let next_due_date_future_only = compute_next_due_date(
        &default_template,
        draft.is_enabled,
        today,
        today_is_processed,
    )?;

    let mut backfill_template = base_template;
    backfill_template.schedule_effective_from = None;
    backfill_template
        .history_segments
        .retain(|seg| seg.to_date < draft.start_date);

    let (backfill_candidates, backfill_truncated_before_window_count) = if draft.is_enabled {
        let raw_due = due_dates_in_range(&backfill_template, draft.start_date, today)?;
        let filtered: Vec<LedgerDate> = raw_due
            .into_iter()
            .filter(|d| !existing_keys.contains(&d.to_iso_string()))
            .filter(|d| {
                if default_catchup_new_rule {
                    *d < today
                } else {
                    true
                }
            })
            .collect();
        let trunc_tpl = if filtered.is_empty() {
            &default_template
        } else {
            &backfill_template
        };
        let truncated = compute_lookback_truncation(trunc_tpl, today, existing_keys)?
            .map_or(0, |t| t.skipped_count);
        (filtered, truncated)
    } else {
        (Vec::new(), 0)
    };

    Ok(RecurringTransitionPlan {
        template_changed,
        pure_reenable,
        pre_settle_old_through,
        default_effective_from,
        default_template,
        default_catchup_new_rule,
        next_due_date_future_only,
        backfill_candidates,
        backfill_truncated_before_window_count,
        backfill_template,
    })
}
