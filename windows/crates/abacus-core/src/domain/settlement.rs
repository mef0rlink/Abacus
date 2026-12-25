use serde::{Deserialize, Serialize};

use crate::domain::funds::{BudgetId, OperationId};
use crate::domain::money::Money;
use crate::errors::{codes, CoreError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSettlement {
    pub id: String,
    pub budget_id: BudgetId,
    pub lifecycle_generation: u32,
    pub operation_id: OperationId,
    pub target_amount: Money,
    pub carried_amount: Money,
    pub settled_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettlementDirection {
    Outflow,
    Clawback,
}

impl SettlementDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Outflow => "outflow",
            Self::Clawback => "clawback",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "outflow" => Ok(Self::Outflow),
            "clawback" => Ok(Self::Clawback),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown settlement direction '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettlementOperationLink {
    pub operation_id: OperationId,
    pub budget_id: BudgetId,
    pub lifecycle_generation: u32,
    pub direction: SettlementDirection,
}

/// Result of the settlement identity `R = pool_balance + S`, `T = max(0, R)`, `Delta = T - S`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettlementDelta {
    pub residual_r: Money,
    pub target_t: Money,
    pub carried_s: Money,
    pub delta: Money,
}

/// Compute settlement carry-over adjustment strictly from `pool_balance` and existing `carried_s`.
///
/// - Positive `delta`: move `delta` from budget pool to savings.
/// - Zero `delta`: no fund movement needed.
/// - Negative `delta`: claw back `-delta` from savings/provenance into budget pool.
pub fn compute_settlement_delta(
    pool_balance: Money,
    carried_s: Money,
) -> Result<SettlementDelta, CoreError> {
    let residual_r = pool_balance.checked_add(carried_s)?;
    let target_t = if residual_r.is_positive() {
        residual_r
    } else {
        Money::ZERO
    };
    let delta = target_t.checked_sub(carried_s)?;
    Ok(SettlementDelta {
        residual_r,
        target_t,
        carried_s,
        delta,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settlement_delta_all_cases() {
        // First archive with positive remaining balance
        let d = compute_settlement_delta(Money::from_cents(5_000), Money::ZERO).unwrap();
        assert_eq!(d.residual_r, Money::from_cents(5_000));
        assert_eq!(d.target_t, Money::from_cents(5_000));
        assert_eq!(d.delta, Money::from_cents(5_000));

        // First archive with zero balance
        let d = compute_settlement_delta(Money::ZERO, Money::ZERO).unwrap();
        assert_eq!(d.target_t, Money::ZERO);
        assert_eq!(d.delta, Money::ZERO);

        // First archive with negative (overdraft) balance: keep negative, carry 0
        let d = compute_settlement_delta(Money::from_cents(-2_000), Money::ZERO).unwrap();
        assert_eq!(d.residual_r, Money::from_cents(-2_000));
        assert_eq!(d.target_t, Money::ZERO);
        assert_eq!(d.delta, Money::ZERO);

        // Backfilled expense after archive (carried 50, now pool balance -30): claw back 30
        let d =
            compute_settlement_delta(Money::from_cents(-3_000), Money::from_cents(5_000)).unwrap();
        assert_eq!(d.residual_r, Money::from_cents(2_000));
        assert_eq!(d.target_t, Money::from_cents(2_000));
        assert_eq!(d.delta, Money::from_cents(-3_000));

        // Backfilled expense exceeding carried (carried 50, now pool balance -70): claw back 50, keep -20
        let d =
            compute_settlement_delta(Money::from_cents(-7_000), Money::from_cents(5_000)).unwrap();
        assert_eq!(d.residual_r, Money::from_cents(-2_000));
        assert_eq!(d.target_t, Money::ZERO);
        assert_eq!(d.delta, Money::from_cents(-5_000));

        // Refund or deleted expense after archive (carried 50, pool balance +20): carry extra 20
        let d =
            compute_settlement_delta(Money::from_cents(2_000), Money::from_cents(5_000)).unwrap();
        assert_eq!(d.residual_r, Money::from_cents(7_000));
        assert_eq!(d.target_t, Money::from_cents(7_000));
        assert_eq!(d.delta, Money::from_cents(2_000));
    }
}
