use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::errors::{codes, CoreError};

/// Fixed accounting timezone offset: Asia/Shanghai (UTC+08:00).
pub const SHANGHAI_OFFSET_SECONDS: i64 = 8 * 3600;
const SECONDS_PER_DAY: i64 = 86_400;

/// Gregorian calendar date used as the immutable accounting date (`YYYY-MM-DD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LedgerDate {
    year: i32,
    month: u8,
    day: u8,
}

pub const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

pub const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

impl LedgerDate {
    pub fn new(year: i32, month: u8, day: u8) -> Result<Self, CoreError> {
        if !(1..=12).contains(&month) {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("month out of range: {year}-{month:02}-{day:02}"),
            ));
        }
        let max_day = days_in_month(year, month);
        if day < 1 || day > max_day {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("day out of range for {year}-{month:02}: {day}"),
            ));
        }
        Ok(Self { year, month, day })
    }

    /// Strict `YYYY-MM-DD` parser.
    pub fn parse(s: &str) -> Result<Self, CoreError> {
        let bytes = s.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("expected YYYY-MM-DD, got '{s}'"),
            ));
        }
        if !bytes[0..4].iter().all(|b| b.is_ascii_digit())
            || !bytes[5..7].iter().all(|b| b.is_ascii_digit())
            || !bytes[8..10].iter().all(|b| b.is_ascii_digit())
        {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!("non-digit character in date '{s}'"),
            ));
        }
        let year = s[0..4].parse::<i32>().map_err(|_| {
            CoreError::validation(codes::INVALID_DATE, format!("invalid year in '{s}'"))
        })?;
        let month = s[5..7].parse::<u8>().map_err(|_| {
            CoreError::validation(codes::INVALID_DATE, format!("invalid month in '{s}'"))
        })?;
        let day = s[8..10].parse::<u8>().map_err(|_| {
            CoreError::validation(codes::INVALID_DATE, format!("invalid day in '{s}'"))
        })?;
        Self::new(year, month, day)
    }

    pub const fn year(self) -> i32 {
        self.year
    }

    pub const fn month(self) -> u8 {
        self.month
    }

    pub const fn day(self) -> u8 {
        self.day
    }

    pub fn to_iso_string(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Howard Hinnant's `days_from_civil`: days since Unix epoch 1970-01-01.
    pub const fn to_epoch_days(self) -> i64 {
        let y = self.year as i64 - if self.month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let m = self.month as i64;
        let d = self.day as i64;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// Howard Hinnant's `civil_from_days`: converts days since 1970-01-01 to calendar date.
    pub fn from_epoch_days(days: i64) -> Result<Self, CoreError> {
        let z = days.checked_add(719_468).ok_or_else(|| {
            CoreError::validation(codes::INVALID_DATE, format!("epoch day overflow: {days}"))
        })?;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = mp + if mp < 10 { 3 } else { -9 };
        let year_i64 = y + if m <= 2 { 1 } else { 0 };
        let year = i32::try_from(year_i64).map_err(|_| {
            CoreError::validation(
                codes::INVALID_DATE,
                format!("year out of i32 range: {year_i64}"),
            )
        })?;
        Self::new(year, m as u8, d as u8)
    }

    /// Derive accounting date from Unix epoch seconds under fixed `Asia/Shanghai` (+08:00).
    pub fn from_unix_timestamp_shanghai(epoch_seconds: i64) -> Result<Self, CoreError> {
        let local_seconds = epoch_seconds
            .checked_add(SHANGHAI_OFFSET_SECONDS)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::INVALID_DATE,
                    format!("timestamp overflow applying +08:00: {epoch_seconds}"),
                )
            })?;
        let days = local_seconds.div_euclid(SECONDS_PER_DAY);
        Self::from_epoch_days(days)
    }

    pub fn add_days(self, delta: i64) -> Result<Self, CoreError> {
        let days = self.to_epoch_days().checked_add(delta).ok_or_else(|| {
            CoreError::validation(
                codes::INVALID_DATE,
                format!("date arithmetic overflow: {self} + {delta}"),
            )
        })?;
        Self::from_epoch_days(days)
    }

    pub fn next_day(self) -> Result<Self, CoreError> {
        self.add_days(1)
    }

    pub fn prev_day(self) -> Result<Self, CoreError> {
        self.add_days(-1)
    }

    /// ISO 8601 weekday: Monday = 1, ..., Sunday = 7.
    /// 1970-01-01 (epoch day 0) was Thursday (4).
    pub const fn weekday_iso(self) -> u8 {
        let days = self.to_epoch_days();
        ((days + 3).rem_euclid(7) + 1) as u8
    }

    /// Natural week range containing `self`, starting on Monday and ending on Sunday.
    pub fn week_range(self) -> Result<DateRange, CoreError> {
        let offset_from_monday = i64::from(self.weekday_iso() - 1);
        let start = self.add_days(-offset_from_monday)?;
        let end = start.add_days(6)?;
        DateRange::new(start, end)
    }

    /// Natural calendar month range `[YYYY-MM-01, YYYY-MM-last]`.
    pub fn month_range(self) -> Result<DateRange, CoreError> {
        let start = Self::new(self.year, self.month, 1)?;
        let end = Self::new(self.year, self.month, days_in_month(self.year, self.month))?;
        DateRange::new(start, end)
    }

    /// Natural calendar year range `[YYYY-01-01, YYYY-12-31]`.
    pub fn year_range(self) -> Result<DateRange, CoreError> {
        let start = Self::new(self.year, 1, 1)?;
        let end = Self::new(self.year, 12, 31)?;
        DateRange::new(start, end)
    }
}

impl fmt::Display for LedgerDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_iso_string())
    }
}

impl Serialize for LedgerDate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_iso_string())
    }
}

impl<'de> Deserialize<'de> for LedgerDate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Inclusive calendar date range with half-open semantics `[start, end_inclusive + 1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct DateRange {
    start: LedgerDate,
    end_inclusive: LedgerDate,
}

impl<'de> Deserialize<'de> for DateRange {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawDateRange {
            start: LedgerDate,
            end_inclusive: LedgerDate,
        }
        let raw = RawDateRange::deserialize(deserializer)?;
        Self::new(raw.start, raw.end_inclusive).map_err(serde::de::Error::custom)
    }
}

impl DateRange {
    pub fn new(start: LedgerDate, end_inclusive: LedgerDate) -> Result<Self, CoreError> {
        if start > end_inclusive {
            return Err(CoreError::validation(
                codes::INVALID_DATE_RANGE,
                format!("start date {start} must be <= end date {end_inclusive}"),
            ));
        }
        Ok(Self {
            start,
            end_inclusive,
        })
    }

    pub const fn start(self) -> LedgerDate {
        self.start
    }

    pub const fn end_inclusive(self) -> LedgerDate {
        self.end_inclusive
    }

    pub fn end_exclusive(self) -> Result<LedgerDate, CoreError> {
        self.end_inclusive.next_day()
    }

    pub fn contains(self, date: LedgerDate) -> bool {
        // Equivalent to date >= start && date < (end_inclusive + 1)
        date >= self.start && date <= self.end_inclusive
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.start <= other.end_inclusive && other.start <= self.end_inclusive
    }

    pub fn day_count(self) -> Result<i64, CoreError> {
        let diff = self
            .end_inclusive
            .to_epoch_days()
            .checked_sub(self.start.to_epoch_days())
            .and_then(|d| d.checked_add(1))
            .ok_or_else(|| {
                CoreError::validation(
                    codes::INVALID_DATE_RANGE,
                    format!("day count overflow for range {self:?}"),
                )
            })?;
        Ok(diff)
    }
}

/// Independent timestamp triplet stored for every transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionTimestamps {
    pub occurred_at: i64,
    pub accounting_date: LedgerDate,
    pub recorded_at: i64,
}

impl TransactionTimestamps {
    pub const fn new(occurred_at: i64, accounting_date: LedgerDate, recorded_at: i64) -> Self {
        Self {
            occurred_at,
            accounting_date,
            recorded_at,
        }
    }

    pub fn from_occurred_and_recorded(
        occurred_at: i64,
        recorded_at: i64,
    ) -> Result<Self, CoreError> {
        let accounting_date = LedgerDate::from_unix_timestamp_shanghai(occurred_at)?;
        Ok(Self {
            occurred_at,
            accounting_date,
            recorded_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_years_and_date_validation() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2026));

        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert!(LedgerDate::new(2024, 2, 29).is_ok());
        assert_eq!(
            LedgerDate::new(2026, 2, 29).unwrap_err().code(),
            codes::INVALID_DATE
        );
        assert_eq!(
            LedgerDate::parse("2026-13-01").unwrap_err().code(),
            codes::INVALID_DATE
        );
        assert_eq!(
            LedgerDate::parse("2026-9-01").unwrap_err().code(),
            codes::INVALID_DATE
        );

        let parsed = LedgerDate::parse("2026-09-22").unwrap();
        assert_eq!(parsed.to_iso_string(), "2026-09-22");
        assert_eq!(
            LedgerDate::from_epoch_days(parsed.to_epoch_days()).unwrap(),
            parsed
        );
        assert_eq!(
            LedgerDate::from_epoch_days(0).unwrap(),
            LedgerDate::new(1970, 1, 1).unwrap()
        );
    }

    #[test]
    fn shanghai_timezone_day_boundary() {
        // 2026-09-22T15:59:59Z == 2026-09-22T23:59:59+08:00
        let epoch_2026_09_22_utc =
            LedgerDate::new(2026, 9, 22).unwrap().to_epoch_days() * SECONDS_PER_DAY;
        let before_midnight = epoch_2026_09_22_utc + 15 * 3600 + 59 * 60 + 59;
        let at_midnight = epoch_2026_09_22_utc + 16 * 3600;

        assert_eq!(
            LedgerDate::from_unix_timestamp_shanghai(before_midnight).unwrap(),
            LedgerDate::parse("2026-09-22").unwrap()
        );
        assert_eq!(
            LedgerDate::from_unix_timestamp_shanghai(at_midnight).unwrap(),
            LedgerDate::parse("2026-09-23").unwrap()
        );

        // Fixture clock 2026-09-22T12:00:00+08:00 == 2026-09-22T04:00:00Z
        let fixture_ts = epoch_2026_09_22_utc + 4 * 3600;
        let backfilled = TransactionTimestamps::from_occurred_and_recorded(
            fixture_ts - 30 * SECONDS_PER_DAY,
            fixture_ts,
        )
        .unwrap();
        assert_eq!(
            backfilled.accounting_date,
            LedgerDate::parse("2026-08-23").unwrap()
        );
        assert_eq!(backfilled.recorded_at, fixture_ts);
        assert_ne!(backfilled.occurred_at, backfilled.recorded_at);
    }

    #[test]
    fn week_month_year_and_half_open_ranges() {
        // 1970-01-01 was Thursday (4)
        assert_eq!(LedgerDate::new(1970, 1, 1).unwrap().weekday_iso(), 4);

        // 2026-09-22 is Tuesday (2)
        let d = LedgerDate::parse("2026-09-22").unwrap();
        assert_eq!(d.weekday_iso(), 2);

        let week = d.week_range().unwrap();
        assert_eq!(week.start(), LedgerDate::parse("2026-09-21").unwrap());
        assert_eq!(
            week.end_inclusive(),
            LedgerDate::parse("2026-09-27").unwrap()
        );
        assert_eq!(
            week.end_exclusive().unwrap(),
            LedgerDate::parse("2026-09-28").unwrap()
        );
        assert_eq!(week.day_count().unwrap(), 7);
        assert!(week.contains(week.start()));
        assert!(week.contains(week.end_inclusive()));
        assert!(!week.contains(week.end_exclusive().unwrap()));
        assert!(!week.contains(week.start().prev_day().unwrap()));

        let sunday = LedgerDate::parse("2026-09-27").unwrap();
        assert_eq!(sunday.weekday_iso(), 7);
        assert_eq!(sunday.week_range().unwrap(), week);

        let month = d.month_range().unwrap();
        assert_eq!(month.start(), LedgerDate::parse("2026-09-01").unwrap());
        assert_eq!(
            month.end_inclusive(),
            LedgerDate::parse("2026-09-30").unwrap()
        );
        assert_eq!(month.day_count().unwrap(), 30);

        let feb_leap = LedgerDate::parse("2024-02-10")
            .unwrap()
            .month_range()
            .unwrap();
        assert_eq!(
            feb_leap.end_inclusive(),
            LedgerDate::parse("2024-02-29").unwrap()
        );

        let year = d.year_range().unwrap();
        assert_eq!(year.start(), LedgerDate::parse("2026-01-01").unwrap());
        assert_eq!(
            year.end_inclusive(),
            LedgerDate::parse("2026-12-31").unwrap()
        );
        assert_eq!(year.day_count().unwrap(), 365);

        let err = DateRange::new(
            LedgerDate::parse("2026-09-23").unwrap(),
            LedgerDate::parse("2026-09-22").unwrap(),
        )
        .unwrap_err();
        assert_eq!(err.code(), codes::INVALID_DATE_RANGE);
    }

    #[test]
    fn json_roundtrip_as_iso_string() {
        let d = LedgerDate::parse("2026-09-22").unwrap();
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(json, "\"2026-09-22\"");
        let back: LedgerDate = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);

        let bad_range = serde_json::from_str::<DateRange>(
            r#"{"start":"2026-09-23","end_inclusive":"2026-09-22"}"#,
        );
        assert!(bad_range.is_err());
    }

    #[test]
    fn negative_epoch_days_and_century_leap_roundtrip() {
        let pre_epoch = LedgerDate::new(1969, 12, 31).unwrap();
        assert_eq!(pre_epoch.to_epoch_days(), -1);
        assert_eq!(LedgerDate::from_epoch_days(-1).unwrap(), pre_epoch);
        assert_eq!(pre_epoch.weekday_iso(), 3); // Wednesday

        // 1969-12-31T15:59:59Z == 1969-12-31T23:59:59+08:00
        assert_eq!(
            LedgerDate::from_unix_timestamp_shanghai(-8 * 3600 - 1).unwrap(),
            pre_epoch
        );
        // 1969-12-31T16:00:00Z == 1970-01-01T00:00:00+08:00
        assert_eq!(
            LedgerDate::from_unix_timestamp_shanghai(-8 * 3600).unwrap(),
            LedgerDate::new(1970, 1, 1).unwrap()
        );

        let y2k_leap = LedgerDate::new(2000, 2, 29).unwrap();
        assert_eq!(
            LedgerDate::from_epoch_days(y2k_leap.to_epoch_days()).unwrap(),
            y2k_leap
        );
    }
}
