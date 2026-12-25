use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::domain::date::{DateRange, LedgerDate};
use crate::domain::funds::{BudgetId, CategoryId, PoolId, TransactionId};
use crate::domain::money::Money;
use crate::errors::{codes, CoreError, ErrorCode};

pub const UNCATEGORIZED_LABEL: &str = "未分类";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: CategoryId,
    pub name: String,
    pub is_preset: bool,
    pub deleted_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransactionKind {
    Expense,
    Income,
    Refund,
}

impl TransactionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Expense => "expense",
            Self::Income => "income",
            Self::Refund => "refund",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "expense" => Ok(Self::Expense),
            "income" => Ok(Self::Income),
            "refund" => Ok(Self::Refund),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown transaction kind '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transaction {
    pub id: TransactionId,
    pub kind: TransactionKind,
    pub amount: Money,
    pub occurred_at: i64,
    pub accounting_date: LedgerDate,
    pub recorded_at: i64,
    pub category_id: Option<CategoryId>,
    pub category_name_snapshot: String,
    pub original_expense_id: Option<TransactionId>,
    pub note: String,
    pub deleted_at: Option<i64>,
}

/// Expense <-> Budget full-deduction link (never prorated across multiple budgets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpenseBudgetLink {
    pub expense_id: TransactionId,
    pub budget_id: BudgetId,
    pub deducted_amount: Money,
}

/// Multi-part split allocation for an income transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomeAllocation {
    pub id: String,
    pub income_id: TransactionId,
    pub target_pool_id: PoolId,
    pub amount: Money,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryExpenseSummary {
    #[serde(default)]
    pub category_id: Option<CategoryId>,
    pub category_name: String,
    pub gross_expense: Money,
    pub retroactive_refunds: Money,
    pub net_expense: Money,
}

/// Period accounting summary aligned with cross-month retroactive refund rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodSummary {
    pub gross_expense: Money,
    pub retroactive_refunds: Money,
    pub net_expense: Money,
    pub total_income: Money,
    pub net_cashflow: Money,
    /// Refunds arriving during this period (never counted in `total_income`).
    pub period_refund_arrivals: Money,
    pub category_breakdown: Vec<CategoryExpenseSummary>,
}

/// Resolve and freeze the category display snapshot at recording time.
pub fn resolve_category_snapshot(
    category_id: Option<&str>,
    categories: &[Category],
) -> Result<(Option<CategoryId>, String), CoreError> {
    let Some(id) = category_id else {
        return Ok((None, UNCATEGORIZED_LABEL.to_owned()));
    };
    let category = categories.iter().find(|c| c.id == id).ok_or_else(|| {
        CoreError::validation(
            codes::CATEGORY_NOT_FOUND,
            format!("category '{id}' not found"),
        )
    })?;
    if category.deleted_at.is_some() {
        return Err(CoreError::validation(
            codes::CATEGORY_DELETED,
            format!("category '{id}' is deleted"),
        ));
    }
    Ok((Some(category.id.clone()), category.name.clone()))
}

/// Sum non-deleted refunds currently linked to `expense_id`.
pub fn refunded_total_for_expense(
    expense_id: &str,
    transactions: &[Transaction],
) -> Result<Money, CoreError> {
    let mut total = Money::ZERO;
    for tx in transactions {
        if tx.deleted_at.is_none()
            && tx.kind == TransactionKind::Refund
            && tx.original_expense_id.as_deref() == Some(expense_id)
        {
            total = total.checked_add(tx.amount)?;
        }
    }
    Ok(total)
}

/// Validate that adding `new_refund` keeps cumulative refunds `<= expense_amount`.
pub fn validate_refund_amount(
    expense_amount: Money,
    already_refunded: Money,
    new_refund: Money,
) -> Result<Money, CoreError> {
    expense_amount.require_positive()?;
    new_refund.require_positive()?;
    let cumulative = already_refunded.checked_add(new_refund)?;
    if cumulative > expense_amount {
        return Err(CoreError::coded(
            ErrorCode::RefundExceedsExpense,
            format!(
                "cumulative refund {} exceeds original expense {}",
                cumulative, expense_amount
            ),
        ));
    }
    Ok(cumulative)
}

/// Compute period summary with cross-month retroactive refund attribution.
///
/// - Refunds offset their original expense's accounting date and category snapshot.
/// - Refunds arriving in `range` appear solely in `period_refund_arrivals`, never in `total_income`.
pub fn compute_period_summary(
    transactions: &[Transaction],
    range: DateRange,
) -> Result<PeriodSummary, CoreError> {
    let expense_by_id: HashMap<&str, &Transaction> = transactions
        .iter()
        .filter(|tx| tx.deleted_at.is_none() && tx.kind == TransactionKind::Expense)
        .map(|tx| (tx.id.as_str(), tx))
        .collect();

    let mut gross_expense = Money::ZERO;
    let mut retroactive_refunds = Money::ZERO;
    let mut total_income = Money::ZERO;
    let mut period_refund_arrivals = Money::ZERO;
    let mut categories: BTreeMap<(String, Option<CategoryId>), (Money, Money)> = BTreeMap::new();

    for tx in transactions {
        if tx.deleted_at.is_some() {
            continue;
        }
        match tx.kind {
            TransactionKind::Expense => {
                if range.contains(tx.accounting_date) {
                    gross_expense = gross_expense.checked_add(tx.amount)?;
                    let entry = categories
                        .entry((tx.category_name_snapshot.clone(), tx.category_id.clone()))
                        .or_insert((Money::ZERO, Money::ZERO));
                    entry.0 = entry.0.checked_add(tx.amount)?;
                }
            }
            TransactionKind::Income => {
                if range.contains(tx.accounting_date) {
                    total_income = total_income.checked_add(tx.amount)?;
                }
            }
            TransactionKind::Refund => {
                if range.contains(tx.accounting_date) {
                    period_refund_arrivals = period_refund_arrivals.checked_add(tx.amount)?;
                }
                if let Some(orig_id) = tx.original_expense_id.as_deref() {
                    if let Some(orig_expense) = expense_by_id.get(orig_id) {
                        if range.contains(orig_expense.accounting_date) {
                            retroactive_refunds = retroactive_refunds.checked_add(tx.amount)?;
                            let entry = categories
                                .entry((
                                    orig_expense.category_name_snapshot.clone(),
                                    orig_expense.category_id.clone(),
                                ))
                                .or_insert((Money::ZERO, Money::ZERO));
                            entry.1 = entry.1.checked_add(tx.amount)?;
                        }
                    }
                }
            }
        }
    }

    let net_expense = gross_expense.checked_sub(retroactive_refunds)?;
    let net_cashflow = total_income.checked_sub(net_expense)?;

    let mut category_breakdown = Vec::with_capacity(categories.len());
    for ((category_name, category_id), (gross, refunds)) in categories {
        let net = gross.checked_sub(refunds)?;
        category_breakdown.push(CategoryExpenseSummary {
            category_id,
            category_name,
            gross_expense: gross,
            retroactive_refunds: refunds,
            net_expense: net,
        });
    }

    Ok(PeriodSummary {
        gross_expense,
        retroactive_refunds,
        net_expense,
        total_income,
        net_cashflow,
        period_refund_arrivals,
        category_breakdown,
    })
}
