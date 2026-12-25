use std::fmt;

use serde::{Deserialize, Serialize};

use crate::errors::{codes, CoreError, ErrorCode};

/// Exact monetary amount represented as signed integer CNY cents (分).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Money(i64);

impl Money {
    pub const ZERO: Self = Self(0);
    pub const MIN: Self = Self(i64::MIN);
    pub const MAX: Self = Self(i64::MAX);
    /// Maximum single business amount: ¥100,000,000,000.00 (1,000 亿元 = 10^13 cents).
    /// Well below JS `Number.MAX_SAFE_INTEGER` (2^53 - 1) and `i64::MAX`.
    pub const MAX_BUSINESS_AMOUNT_CENTS: i64 = 10_000_000_000_000;
    pub const MAX_BUSINESS_AMOUNT: Self = Self(Self::MAX_BUSINESS_AMOUNT_CENTS);

    pub const fn from_cents(cents: i64) -> Self {
        Self(cents)
    }

    pub fn from_positive_cents(cents: i64) -> Result<Self, CoreError> {
        if cents <= 0 {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                format!("amount must be strictly positive, got {cents} cents"),
            ));
        }
        Ok(Self(cents))
    }

    /// Parse a decimal yuan string into integer cents using pure integer arithmetic.
    /// Accepts optional leading `+`/`-` and 0, 1, or 2 decimal digits.
    pub fn from_yuan_str(input: &str) -> Result<Self, CoreError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                "amount string must not be empty",
            ));
        }

        let (negative, rest) = if let Some(stripped) = trimmed.strip_prefix('-') {
            (true, stripped)
        } else if let Some(stripped) = trimmed.strip_prefix('+') {
            (false, stripped)
        } else {
            (false, trimmed)
        };

        if rest.is_empty() {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                format!("invalid amount string: '{input}'"),
            ));
        }

        let (int_part, frac_part) = match rest.split_once('.') {
            Some((whole, frac)) => {
                if frac.contains('.') || frac.is_empty() || frac.len() > 2 {
                    return Err(CoreError::validation(
                        codes::INVALID_AMOUNT,
                        format!("amount must have at most 2 decimal places: '{input}'"),
                    ));
                }
                (whole, frac)
            }
            None => (rest, ""),
        };

        if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                format!("invalid integer part in amount: '{input}'"),
            ));
        }
        if !frac_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                format!("invalid fractional part in amount: '{input}'"),
            ));
        }

        let mut mag: u128 = 0;
        for b in int_part.bytes() {
            let digit = u128::from(b - b'0');
            mag = mag
                .checked_mul(10)
                .and_then(|v| v.checked_add(digit))
                .ok_or_else(|| {
                    CoreError::coded(
                        ErrorCode::AmountOverflow,
                        format!("amount overflows i64 cents: '{input}'"),
                    )
                })?;
        }

        mag = mag.checked_mul(100).ok_or_else(|| {
            CoreError::coded(
                ErrorCode::AmountOverflow,
                format!("amount overflows i64 cents: '{input}'"),
            )
        })?;

        let frac_cents: u128 = match frac_part.len() {
            0 => 0,
            1 => u128::from(frac_part.as_bytes()[0] - b'0') * 10,
            2 => {
                u128::from(frac_part.as_bytes()[0] - b'0') * 10
                    + u128::from(frac_part.as_bytes()[1] - b'0')
            }
            _ => unreachable!("fraction length validated to <= 2"),
        };

        mag = mag.checked_add(frac_cents).ok_or_else(|| {
            CoreError::coded(
                ErrorCode::AmountOverflow,
                format!("amount overflows i64 cents: '{input}'"),
            )
        })?;

        let max_pos = i64::MAX as u128;
        let max_neg = max_pos + 1;

        if negative {
            if mag > max_neg {
                return Err(CoreError::coded(
                    ErrorCode::AmountOverflow,
                    format!("amount underflows i64 cents: '{input}'"),
                ));
            }
            if mag == max_neg {
                Ok(Self(i64::MIN))
            } else {
                Ok(Self(-(mag as i64)))
            }
        } else {
            if mag > max_pos {
                return Err(CoreError::coded(
                    ErrorCode::AmountOverflow,
                    format!("amount overflows i64 cents: '{input}'"),
                ));
            }
            Ok(Self(mag as i64))
        }
    }

    pub const fn cents(self) -> i64 {
        self.0
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub const fn is_positive(self) -> bool {
        self.0 > 0
    }

    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    pub fn require_positive(self) -> Result<Self, CoreError> {
        if !self.is_positive() {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                format!("amount must be strictly positive, got {}", self.0),
            ));
        }
        Ok(self)
    }

    pub fn require_business_positive(self) -> Result<Self, CoreError> {
        self.require_positive()?;
        if self.0 > Self::MAX_BUSINESS_AMOUNT_CENTS {
            return Err(CoreError::coded(
                ErrorCode::AmountOverflow,
                format!(
                    "amount {} cents exceeds maximum business amount {} cents",
                    self.0,
                    Self::MAX_BUSINESS_AMOUNT_CENTS
                ),
            ));
        }
        Ok(self)
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self, CoreError> {
        self.0.checked_add(rhs.0).map(Self).ok_or_else(|| {
            CoreError::coded(
                ErrorCode::AmountOverflow,
                format!("addition overflow: {} + {}", self.0, rhs.0),
            )
        })
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self, CoreError> {
        self.0.checked_sub(rhs.0).map(Self).ok_or_else(|| {
            CoreError::coded(
                ErrorCode::AmountOverflow,
                format!("subtraction overflow: {} - {}", self.0, rhs.0),
            )
        })
    }

    pub fn checked_mul(self, factor: i64) -> Result<Self, CoreError> {
        self.0.checked_mul(factor).map(Self).ok_or_else(|| {
            CoreError::coded(
                ErrorCode::AmountOverflow,
                format!("multiplication overflow: {} * {}", self.0, factor),
            )
        })
    }

    pub fn checked_neg(self) -> Result<Self, CoreError> {
        self.0.checked_neg().map(Self).ok_or_else(|| {
            CoreError::coded(
                ErrorCode::AmountOverflow,
                format!("negation overflow: -({})", self.0),
            )
        })
    }

    pub fn checked_sum<I: IntoIterator<Item = Self>>(iter: I) -> Result<Self, CoreError> {
        let mut total = Self::ZERO;
        for item in iter {
            total = total.checked_add(item)?;
        }
        Ok(total)
    }

    /// Format as yuan string with exactly 2 fractional digits (e.g. `38.50`, `-12.05`).
    /// Uses `unsigned_abs()` so `i64::MIN` never overflows.
    pub fn format_yuan(self) -> String {
        let abs = self.0.unsigned_abs();
        let yuan = abs / 100;
        let fen = abs % 100;
        if self.0 < 0 {
            format!("-{yuan}.{fen:02}")
        } else {
            format!("{yuan}.{fen:02}")
        }
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_yuan())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_overflow_checks() {
        let a = Money::from_cents(3850);
        let b = Money::from_cents(1200);
        assert_eq!(a.checked_add(b).unwrap(), Money::from_cents(5050));
        assert_eq!(a.checked_sub(b).unwrap(), Money::from_cents(2650));
        assert_eq!(b.checked_mul(3).unwrap(), Money::from_cents(3600));
        assert_eq!(b.checked_neg().unwrap(), Money::from_cents(-1200));

        let err = Money::MAX.checked_add(Money::from_cents(1)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::AmountOverflow.as_str());

        let err = Money::MIN.checked_sub(Money::from_cents(1)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::AmountOverflow.as_str());

        let err = Money::MAX.checked_mul(2).unwrap_err();
        assert_eq!(err.code(), ErrorCode::AmountOverflow.as_str());

        let err = Money::MIN.checked_neg().unwrap_err();
        assert_eq!(err.code(), ErrorCode::AmountOverflow.as_str());

        let sum = Money::checked_sum([
            Money::from_cents(100),
            Money::from_cents(-30),
            Money::from_cents(5),
        ])
        .unwrap();
        assert_eq!(sum, Money::from_cents(75));

        let err = Money::checked_sum([Money::MAX, Money::from_cents(1)]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::AmountOverflow.as_str());
    }

    #[test]
    fn yuan_parsing_and_formatting() {
        assert_eq!(Money::from_yuan_str("38.50").unwrap().cents(), 3850);
        assert_eq!(Money::from_yuan_str("38.5").unwrap().cents(), 3850);
        assert_eq!(Money::from_yuan_str("15000").unwrap().cents(), 1_500_000);
        assert_eq!(Money::from_yuan_str("-12.05").unwrap().cents(), -1205);
        assert_eq!(Money::from_yuan_str("+0.01").unwrap().cents(), 1);
        assert_eq!(Money::from_yuan_str("0.00").unwrap().cents(), 0);
        assert_eq!(
            Money::from_yuan_str("92233720368547758.07").unwrap(),
            Money::MAX
        );
        assert_eq!(
            Money::from_yuan_str("-92233720368547758.08").unwrap(),
            Money::MIN
        );

        assert_eq!(
            Money::from_yuan_str("92233720368547758.08")
                .unwrap_err()
                .code(),
            ErrorCode::AmountOverflow.as_str()
        );
        assert_eq!(
            Money::from_yuan_str("-92233720368547758.09")
                .unwrap_err()
                .code(),
            ErrorCode::AmountOverflow.as_str()
        );

        for invalid in ["", "abc", "12.345", ".50", "12.", "1.2.3", "-", "+"] {
            let err = Money::from_yuan_str(invalid).unwrap_err();
            assert_eq!(
                err.code(),
                codes::INVALID_AMOUNT,
                "expected INVALID_AMOUNT for '{invalid}'"
            );
        }

        assert_eq!(Money::from_cents(3850).format_yuan(), "38.50");
        assert_eq!(Money::from_cents(-1205).format_yuan(), "-12.05");
        assert_eq!(Money::from_cents(5).format_yuan(), "0.05");
        assert_eq!(Money::ZERO.format_yuan(), "0.00");
        assert_eq!(Money::MIN.format_yuan(), "-92233720368547758.08");
        assert_eq!(Money::MAX.format_yuan(), "92233720368547758.07");
    }

    #[test]
    fn positive_validation() {
        assert!(Money::from_positive_cents(1).is_ok());
        assert_eq!(
            Money::from_positive_cents(0).unwrap_err().code(),
            codes::INVALID_AMOUNT
        );
        assert_eq!(
            Money::from_positive_cents(-50).unwrap_err().code(),
            codes::INVALID_AMOUNT
        );
        assert!(Money::MAX_BUSINESS_AMOUNT
            .require_business_positive()
            .is_ok());
        assert_eq!(
            Money::from_cents(Money::MAX_BUSINESS_AMOUNT_CENTS + 1)
                .require_business_positive()
                .unwrap_err()
                .code(),
            ErrorCode::AmountOverflow.as_str()
        );
        assert_eq!(
            Money::from_cents(9_007_199_254_740_993)
                .require_business_positive()
                .unwrap_err()
                .code(),
            ErrorCode::AmountOverflow.as_str()
        );
        assert_eq!(
            Money::ZERO.require_business_positive().unwrap_err().code(),
            codes::INVALID_AMOUNT
        );
    }
}
