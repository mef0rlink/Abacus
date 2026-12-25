use serde::{Deserialize, Serialize};

use crate::domain::date::{DateRange, LedgerDate};
use crate::domain::funds::{BudgetId, OperationId, PoolId};
use crate::domain::money::Money;
use crate::errors::{codes, CoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BudgetStatus {
    Future,
    Active,
    Archived,
    Deleted,
}

impl BudgetStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Future => "future",
            Self::Active => "active",
            Self::Archived => "archived",
            Self::Deleted => "deleted",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "future" => Ok(Self::Future),
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            "deleted" => Ok(Self::Deleted),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown budget status '{other}'"),
            )),
        }
    }
}

/// Derive budget status with strict precedence: `deleted > future / active / archived`.
pub fn derive_budget_status(range: DateRange, today: LedgerDate, is_deleted: bool) -> BudgetStatus {
    if is_deleted {
        return BudgetStatus::Deleted;
    }
    if today < range.start() {
        BudgetStatus::Future
    } else if today > range.end_inclusive() {
        BudgetStatus::Archived
    } else {
        BudgetStatus::Active
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub id: BudgetId,
    pub pool_id: PoolId,
    pub name: String,
    pub amount: Money,
    pub range: DateRange,
    pub status: BudgetStatus,
    pub lifecycle_generation: u32,
}

/// Append-only history record of budget name/amount/date changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetChange {
    pub id: String,
    pub budget_id: BudgetId,
    pub operation_id: OperationId,
    pub old_name: String,
    pub new_name: String,
    pub old_amount: Money,
    pub new_amount: Money,
    pub old_range: DateRange,
    pub new_range: DateRange,
    pub changed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetOverdraftWarning {
    pub budget_id: BudgetId,
    pub budget_name: String,
    pub balance_before: Money,
    pub deducted_amount: Money,
    pub balance_after: Money,
    pub overdraft_amount: Money,
}

pub fn budgets_overlap(a: &Budget, b: &Budget) -> bool {
    a.range.overlaps(b.range)
}

/// Return all non-deleted budgets whose active range `[start, end + 1)` contains `date`.
pub fn find_overlapping_budgets(budgets: &[Budget], date: LedgerDate) -> Vec<&Budget> {
    budgets
        .iter()
        .filter(|b| b.status != BudgetStatus::Deleted && b.range.contains(date))
        .collect()
}
