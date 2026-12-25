use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::errors::CoreError;

pub const EXPECTED_FIXTURE_VERSION: u32 = 1;
pub const EXPECTED_CLOCK: &str = "2026-09-22T12:00:00+08:00";
pub const EXPECTED_TIMEZONE: &str = "Asia/Shanghai";
pub const EXPECTED_LOCALE: &str = "zh-Hans";
pub const EXPECTED_CURRENCY: &str = "CNY";

pub const EXPECTED_PRESET_CATEGORIES: [&str; 10] = [
    "餐饮", "交通", "购物", "住房", "娱乐", "医疗", "教育", "旅行", "订阅", "其他",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedSample {
    pub id: String,
    pub kind: String,
    pub amount_cents: i64,
    pub category: Option<String>,
    pub accounting_date: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P0Fixture {
    pub fixture_version: u32,
    pub clock: String,
    pub timezone: String,
    pub locale: String,
    pub currency: String,
    pub preset_categories: Vec<String>,
    pub seed_samples: Vec<SeedSample>,
}

pub fn validate_p0_fixture(fixture: &P0Fixture) -> Result<(), CoreError> {
    if fixture.fixture_version != EXPECTED_FIXTURE_VERSION {
        return Err(CoreError::InvalidFixture(format!(
            "unexpected fixture_version: {}",
            fixture.fixture_version
        )));
    }
    if fixture.clock != EXPECTED_CLOCK {
        return Err(CoreError::InvalidFixture(format!(
            "unexpected clock: {}",
            fixture.clock
        )));
    }
    if fixture.timezone != EXPECTED_TIMEZONE {
        return Err(CoreError::InvalidFixture(format!(
            "unexpected timezone: {}",
            fixture.timezone
        )));
    }
    if fixture.locale != EXPECTED_LOCALE {
        return Err(CoreError::InvalidFixture(format!(
            "unexpected locale: {}",
            fixture.locale
        )));
    }
    if fixture.currency != EXPECTED_CURRENCY {
        return Err(CoreError::InvalidFixture(format!(
            "unexpected currency: {}",
            fixture.currency
        )));
    }

    if fixture.preset_categories.len() != EXPECTED_PRESET_CATEGORIES.len() {
        return Err(CoreError::InvalidFixture(format!(
            "expected {} preset categories, got {}",
            EXPECTED_PRESET_CATEGORIES.len(),
            fixture.preset_categories.len()
        )));
    }

    let mut seen = HashSet::with_capacity(fixture.preset_categories.len());
    for (idx, category) in fixture.preset_categories.iter().enumerate() {
        if category.trim().is_empty() {
            return Err(CoreError::InvalidFixture(
                "preset category must not be empty".to_owned(),
            ));
        }
        if !seen.insert(category.as_str()) {
            return Err(CoreError::InvalidFixture(format!(
                "duplicate preset category: {category}"
            )));
        }
        if category != EXPECTED_PRESET_CATEGORIES[idx] {
            return Err(CoreError::InvalidFixture(format!(
                "preset category mismatch at index {idx}: expected {}, got {category}",
                EXPECTED_PRESET_CATEGORIES[idx]
            )));
        }
    }

    if fixture.seed_samples.is_empty() {
        return Err(CoreError::InvalidFixture(
            "seed_samples must not be empty".to_owned(),
        ));
    }

    for sample in &fixture.seed_samples {
        if sample.amount_cents <= 0 {
            return Err(CoreError::InvalidFixture(format!(
                "seed sample {} must have amount_cents > 0",
                sample.id
            )));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ErrorCode;

    const RAW_FIXTURE: &str = include_str!("../../../fixtures/p0-fixture.json");

    fn load_fixture() -> P0Fixture {
        serde_json::from_str(RAW_FIXTURE).expect("valid p0-fixture.json")
    }

    #[test]
    fn p0_fixture_matches_contract() {
        let fixture = load_fixture();
        validate_p0_fixture(&fixture).expect("fixture validation should succeed");
    }

    #[test]
    fn rejects_tampered_clock() {
        let mut fixture = load_fixture();
        fixture.clock = "2026-09-23T12:00:00+08:00".to_owned();
        assert!(validate_p0_fixture(&fixture).is_err());
    }

    #[test]
    fn rejects_tampered_currency() {
        let mut fixture = load_fixture();
        fixture.currency = "USD".to_owned();
        assert!(validate_p0_fixture(&fixture).is_err());
    }

    #[test]
    fn rejects_empty_or_incomplete_categories() {
        let mut fixture = load_fixture();
        fixture.preset_categories.clear();
        assert!(validate_p0_fixture(&fixture).is_err());
    }

    #[test]
    fn rejects_non_positive_sample_amount() {
        let mut fixture = load_fixture();
        fixture.seed_samples[0].amount_cents = 0;
        assert!(validate_p0_fixture(&fixture).is_err());
    }

    #[test]
    fn error_codes_match_spec() {
        assert_eq!(
            ErrorCode::RefundExceedsExpense.as_str(),
            "REFUND_EXCEEDS_EXPENSE"
        );
        assert_eq!(
            ErrorCode::InsufficientRecoverableFunds.as_str(),
            "INSUFFICIENT_RECOVERABLE_FUNDS"
        );
        assert_eq!(ErrorCode::StalePlan.as_str(), "STALE_PLAN");
        assert_eq!(ErrorCode::DatabaseLocked.as_str(), "DATABASE_LOCKED");
        assert_eq!(
            ErrorCode::BackupIncompatible.as_str(),
            "BACKUP_INCOMPATIBLE"
        );
        assert_eq!(ErrorCode::AmountOverflow.as_str(), "AMOUNT_OVERFLOW");
    }
}
