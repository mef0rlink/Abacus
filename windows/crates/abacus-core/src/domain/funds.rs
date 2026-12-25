use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::domain::money::Money;
use crate::errors::{codes, CoreError};

pub type PoolId = String;
pub type BudgetId = String;
pub type TransactionId = String;
pub type CategoryId = String;
pub type OperationId = String;
pub type LotId = String;
pub type MovementId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoolKind {
    Budget,
    Savings,
    Unallocated,
}

impl PoolKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Budget => "budget",
            Self::Savings => "savings",
            Self::Unallocated => "unallocated",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "budget" => Ok(Self::Budget),
            "savings" => Ok(Self::Savings),
            "unallocated" => Ok(Self::Unallocated),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown pool kind '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pool {
    pub id: PoolId,
    pub kind: PoolKind,
    pub budget_id: Option<BudgetId>,
}

/// Append-only balance fact. Balance is always derived via `SUM(delta)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posting {
    pub id: String,
    pub operation_id: OperationId,
    pub pool_id: PoolId,
    pub delta: Money,
    pub transaction_id: Option<TransactionId>,
    pub created_at: i64,
}

/// Immutable fund provenance lot. Remaining balance is strictly derived from `LotMovement`s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundLot {
    pub id: LotId,
    pub pool_id: PoolId,
    pub origin_operation_id: OperationId,
    pub parent_lot_id: Option<LotId>,
    pub initial_amount: Money,
    pub created_order: i64,
    pub created_at: i64,
}

/// Movement kinds aligned strictly with table 11 (`lot_movements`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LotMovementKind {
    #[serde(rename = "issue")]
    Issue,
    #[serde(rename = "transferOut")]
    TransferOut,
    #[serde(rename = "transferIn")]
    TransferIn,
    #[serde(rename = "consume")]
    Consume,
    #[serde(rename = "release")]
    Release,
    #[serde(rename = "compensate")]
    Compensate,
    #[serde(rename = "deficit")]
    Deficit,
}

impl LotMovementKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::TransferOut => "transferOut",
            Self::TransferIn => "transferIn",
            Self::Consume => "consume",
            Self::Release => "release",
            Self::Compensate => "compensate",
            Self::Deficit => "deficit",
        }
    }

    pub const fn is_pool_deficit_kind(self) -> bool {
        matches!(self, Self::Deficit | Self::Compensate)
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "issue" => Ok(Self::Issue),
            "transferOut" => Ok(Self::TransferOut),
            "transferIn" => Ok(Self::TransferIn),
            "consume" => Ok(Self::Consume),
            "release" => Ok(Self::Release),
            "compensate" => Ok(Self::Compensate),
            "deficit" => Ok(Self::Deficit),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown lot movement kind '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LotMovement {
    pub id: MovementId,
    pub operation_id: OperationId,
    pub pool_id: PoolId,
    pub lot_id: Option<LotId>,
    pub kind: LotMovementKind,
    pub amount: Money,
    pub source_movement_id: Option<MovementId>,
    pub created_at: i64,
}

/// Compute exact pool balance from append-only postings.
pub fn compute_pool_balance(pool_id: &str, postings: &[Posting]) -> Result<Money, CoreError> {
    let mut total = Money::ZERO;
    for posting in postings {
        if posting.pool_id == pool_id {
            total = total.checked_add(posting.delta)?;
        }
    }
    Ok(total)
}

/// Derive immutable lot remaining balance strictly from its movements.
pub fn compute_lot_remaining(lot: &FundLot, movements: &[LotMovement]) -> Result<Money, CoreError> {
    let mut remaining = Money::ZERO;
    for mv in movements {
        if mv.lot_id.as_deref() != Some(lot.id.as_str()) {
            continue;
        }
        match mv.kind {
            LotMovementKind::Issue | LotMovementKind::TransferIn | LotMovementKind::Release => {
                remaining = remaining.checked_add(mv.amount)?;
            }
            LotMovementKind::TransferOut | LotMovementKind::Consume => {
                remaining = remaining.checked_sub(mv.amount)?;
            }
            LotMovementKind::Deficit | LotMovementKind::Compensate => {
                return Err(CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "movement {} of kind {} must not be attached to lot {}",
                        mv.id,
                        mv.kind.as_str(),
                        lot.id
                    ),
                ));
            }
        }
    }
    Ok(remaining)
}

/// Derive independent pool deficit: `SUM(deficit) - SUM(compensate)`.
pub fn compute_pool_deficit(pool_id: &str, movements: &[LotMovement]) -> Result<Money, CoreError> {
    let mut deficit = Money::ZERO;
    for mv in movements {
        if mv.pool_id != pool_id {
            continue;
        }
        match mv.kind {
            LotMovementKind::Deficit => deficit = deficit.checked_add(mv.amount)?,
            LotMovementKind::Compensate => deficit = deficit.checked_sub(mv.amount)?,
            _ => {}
        }
    }
    Ok(deficit)
}

/// Compute remaining balances for all `lots` in a single `O(L + M)` pass.
pub fn compute_all_lot_remainings<'a>(
    lots: &'a [FundLot],
    movements: &[LotMovement],
) -> Result<HashMap<&'a str, Money>, CoreError> {
    let mut remainings: HashMap<&'a str, Money> = HashMap::with_capacity(lots.len());
    for lot in lots {
        remainings.insert(lot.id.as_str(), Money::ZERO);
    }

    for mv in movements {
        let Some(lot_id) = mv.lot_id.as_deref() else {
            continue;
        };
        if mv.kind.is_pool_deficit_kind() {
            return Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!(
                    "movement {} of kind {} must not be attached to lot {}",
                    mv.id,
                    mv.kind.as_str(),
                    lot_id
                ),
            ));
        }
        let Some(entry) = remainings.get_mut(lot_id) else {
            continue;
        };
        *entry = match mv.kind {
            LotMovementKind::Issue | LotMovementKind::TransferIn | LotMovementKind::Release => {
                entry.checked_add(mv.amount)?
            }
            LotMovementKind::TransferOut | LotMovementKind::Consume => {
                entry.checked_sub(mv.amount)?
            }
            LotMovementKind::Deficit | LotMovementKind::Compensate => unreachable!(),
        };
    }

    Ok(remainings)
}

/// Accumulate total released amount for each `Consume` movement via `source_movement_id`.
pub fn compute_released_by_consume<'a>(
    movements: &'a [LotMovement],
) -> Result<HashMap<&'a str, Money>, CoreError> {
    let mut released: HashMap<&'a str, Money> = HashMap::new();
    for mv in movements {
        if mv.kind != LotMovementKind::Release {
            continue;
        }
        if let Some(src_id) = mv.source_movement_id.as_deref() {
            let entry = released.entry(src_id).or_insert(Money::ZERO);
            *entry = entry.checked_add(mv.amount)?;
        }
    }
    Ok(released)
}

/// Accumulate total directed compensation amount for each `Deficit` movement via `source_movement_id`.
pub fn compute_compensated_by_deficit<'a>(
    movements: &'a [LotMovement],
) -> Result<HashMap<&'a str, Money>, CoreError> {
    let mut compensated: HashMap<&'a str, Money> = HashMap::new();
    for mv in movements {
        if mv.kind != LotMovementKind::Compensate {
            continue;
        }
        if let Some(src_id) = mv.source_movement_id.as_deref() {
            let entry = compensated.entry(src_id).or_insert(Money::ZERO);
            *entry = entry.checked_add(mv.amount)?;
        }
    }
    Ok(compensated)
}

/// Return available (remaining > 0) lots in a pool ordered by FIFO `(created_order, lot.id)`.
/// Runs in `O(L + M)` time using a single-pass map.
pub fn fifo_sorted_available_lots<'a>(
    pool_id: &str,
    lots: &'a [FundLot],
    movements: &[LotMovement],
) -> Result<Vec<(&'a FundLot, Money)>, CoreError> {
    let mut remainings: HashMap<&str, Money> = HashMap::new();
    for lot in lots {
        if lot.pool_id == pool_id {
            remainings.insert(lot.id.as_str(), Money::ZERO);
        }
    }
    if remainings.is_empty() {
        return Ok(Vec::new());
    }

    for mv in movements {
        let Some(lot_id) = mv.lot_id.as_deref() else {
            continue;
        };
        if mv.kind.is_pool_deficit_kind() {
            if remainings.contains_key(lot_id) {
                return Err(CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "movement {} of kind {} must not be attached to lot {}",
                        mv.id,
                        mv.kind.as_str(),
                        lot_id
                    ),
                ));
            }
            continue;
        }
        if let Some(entry) = remainings.get_mut(lot_id) {
            *entry = match mv.kind {
                LotMovementKind::Issue | LotMovementKind::TransferIn | LotMovementKind::Release => {
                    entry.checked_add(mv.amount)?
                }
                LotMovementKind::TransferOut | LotMovementKind::Consume => {
                    entry.checked_sub(mv.amount)?
                }
                LotMovementKind::Deficit | LotMovementKind::Compensate => unreachable!(),
            };
        }
    }

    let mut available = Vec::new();
    for lot in lots {
        if lot.pool_id != pool_id {
            continue;
        }
        let remaining = remainings
            .get(lot.id.as_str())
            .copied()
            .unwrap_or(Money::ZERO);
        if remaining.is_positive() {
            available.push((lot, remaining));
        }
    }
    available.sort_by(|(a, _), (b, _)| {
        a.created_order
            .cmp(&b.created_order)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(available)
}
