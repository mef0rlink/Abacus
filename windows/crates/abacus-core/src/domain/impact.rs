use std::collections::{BTreeMap, HashMap, HashSet};

use crate::domain::budget::{
    derive_budget_status, Budget, BudgetChange, BudgetOverdraftWarning, BudgetStatus,
};
use crate::domain::change_plan::{ChangePlan, LedgerSnapshot, PlanWarning};
use crate::domain::date::{DateRange, LedgerDate, TransactionTimestamps};
use crate::domain::funds::{
    compute_compensated_by_deficit, compute_pool_balance, compute_pool_deficit,
    compute_released_by_consume, BudgetId, CategoryId, FundLot, LotId, LotMovement,
    LotMovementKind, OperationId, Pool, PoolId, PoolKind, Posting, TransactionId,
};
use crate::domain::money::Money;
use crate::domain::provenance::{ProvenanceResolver, RecoveryRequest, ReplacementSelection};
use crate::domain::settlement::compute_settlement_delta;
use crate::domain::transaction::{
    refunded_total_for_expense, resolve_category_snapshot, validate_refund_amount, Category,
    IncomeAllocation, Transaction, TransactionKind, UNCATEGORIZED_LABEL,
};
use crate::errors::{codes, CoreError, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateCategoryInput {
    pub operation_id: OperationId,
    pub category_id: CategoryId,
    pub name: String,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameCategoryInput {
    pub operation_id: OperationId,
    pub category_id: CategoryId,
    pub new_name: String,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteCategoryInput {
    pub operation_id: OperationId,
    pub category_id: CategoryId,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateBudgetInput {
    pub operation_id: OperationId,
    pub budget_id: BudgetId,
    pub pool_id: PoolId,
    pub name: String,
    pub amount: Money,
    pub range: DateRange,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateBudgetInput {
    pub operation_id: OperationId,
    pub budget_id: BudgetId,
    pub name: String,
    pub amount: Money,
    pub range: DateRange,
    pub unlink_out_of_range_expense_ids: Vec<TransactionId>,
    pub confirm_keep_out_of_range_expenses: bool,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordExpenseInput {
    pub operation_id: OperationId,
    pub transaction_id: TransactionId,
    pub amount: Money,
    pub timestamps: TransactionTimestamps,
    pub category_id: Option<CategoryId>,
    pub budget_ids: Vec<BudgetId>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomeAllocationInput {
    pub target_pool_id: PoolId,
    pub amount: Money,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordIncomeInput {
    pub operation_id: OperationId,
    pub transaction_id: TransactionId,
    pub amount: Money,
    pub timestamps: TransactionTimestamps,
    pub category_id: Option<CategoryId>,
    pub allocations: Vec<IncomeAllocationInput>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRefundInput {
    pub operation_id: OperationId,
    pub transaction_id: TransactionId,
    pub original_expense_id: TransactionId,
    pub amount: Money,
    pub timestamps: TransactionTimestamps,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferFundsInput {
    pub operation_id: OperationId,
    pub from_pool_id: PoolId,
    pub to_pool_id: PoolId,
    pub amount: Money,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverFundsInput {
    pub operation_id: OperationId,
    pub request: RecoveryRequest,
    pub replacement_selections: Vec<ReplacementSelection>,
    pub recorded_at: i64,
}

/// Pure, side-effect-free planner that compiles domain commands into atomic `ChangePlan`s.
pub struct ImpactPlanner;

impl ImpactPlanner {
    pub fn plan_create_category(
        snapshot: &LedgerSnapshot,
        input: &CreateCategoryInput,
    ) -> Result<ChangePlan, CoreError> {
        validate_category_name(&input.name)?;
        let trimmed = input.name.trim().to_owned();
        if snapshot
            .categories
            .iter()
            .any(|c| c.id == input.category_id)
        {
            return Err(CoreError::validation(
                codes::DUPLICATE_ID,
                format!("category id '{}' already exists", input.category_id),
            ));
        }
        if snapshot
            .categories
            .iter()
            .any(|c| c.deleted_at.is_none() && c.name == trimmed)
        {
            return Err(CoreError::validation(
                codes::DUPLICATE_CATEGORY_NAME,
                format!("category name '{trimmed}' already exists"),
            ));
        }

        let fingerprint = fingerprint_create_category(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        plan.categories_to_upsert.push(Category {
            id: input.category_id.clone(),
            name: trimmed,
            is_preset: false,
            deleted_at: None,
        });
        Ok(plan)
    }

    pub fn plan_rename_category(
        snapshot: &LedgerSnapshot,
        input: &RenameCategoryInput,
    ) -> Result<ChangePlan, CoreError> {
        validate_category_name(&input.new_name)?;
        let trimmed = input.new_name.trim().to_owned();
        let current = snapshot
            .categories
            .iter()
            .find(|c| c.id == input.category_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::CATEGORY_NOT_FOUND,
                    format!("category '{}' not found", input.category_id),
                )
            })?;
        if current.deleted_at.is_some() {
            return Err(CoreError::validation(
                codes::CATEGORY_DELETED,
                format!("category '{}' is deleted", input.category_id),
            ));
        }
        if snapshot
            .categories
            .iter()
            .any(|c| c.id != current.id && c.deleted_at.is_none() && c.name == trimmed)
        {
            return Err(CoreError::validation(
                codes::DUPLICATE_CATEGORY_NAME,
                format!("category name '{trimmed}' already exists"),
            ));
        }

        let fingerprint = fingerprint_rename_category(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        plan.categories_to_upsert.push(Category {
            id: current.id.clone(),
            name: trimmed,
            is_preset: current.is_preset,
            deleted_at: current.deleted_at,
        });
        Ok(plan)
    }

    pub fn plan_delete_category(
        snapshot: &LedgerSnapshot,
        input: &DeleteCategoryInput,
    ) -> Result<ChangePlan, CoreError> {
        let current = snapshot
            .categories
            .iter()
            .find(|c| c.id == input.category_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::CATEGORY_NOT_FOUND,
                    format!("category '{}' not found", input.category_id),
                )
            })?;
        if current.deleted_at.is_some() {
            return Err(CoreError::validation(
                codes::CATEGORY_DELETED,
                format!("category '{}' is deleted", input.category_id),
            ));
        }

        let fingerprint = fingerprint_delete_category(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        plan.categories_to_upsert.push(Category {
            id: current.id.clone(),
            name: current.name.clone(),
            is_preset: current.is_preset,
            deleted_at: Some(input.deleted_at),
        });
        Ok(plan)
    }

    pub fn plan_create_budget(
        snapshot: &LedgerSnapshot,
        input: &CreateBudgetInput,
        today: LedgerDate,
    ) -> Result<ChangePlan, CoreError> {
        validate_non_empty_name(&input.name, "budget name")?;
        input.amount.require_business_positive()?;
        if snapshot.budgets.iter().any(|b| b.id == input.budget_id) {
            return Err(CoreError::validation(
                codes::DUPLICATE_ID,
                format!("budget id '{}' already exists", input.budget_id),
            ));
        }
        if snapshot.pools.iter().any(|p| p.id == input.pool_id) {
            return Err(CoreError::validation(
                codes::DUPLICATE_ID,
                format!("pool id '{}' already exists", input.pool_id),
            ));
        }

        let fingerprint = fingerprint_create_budget(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

        let status = derive_budget_status(input.range, today, false);
        let budget = Budget {
            id: input.budget_id.clone(),
            pool_id: input.pool_id.clone(),
            name: input.name.trim().to_owned(),
            amount: input.amount,
            range: input.range,
            status,
            lifecycle_generation: 1,
        };
        let pool = Pool {
            id: input.pool_id.clone(),
            kind: PoolKind::Budget,
            budget_id: Some(input.budget_id.clone()),
        };

        let lot_id = format!("{}:lot:1", input.operation_id);
        let lot_order = snapshot.next_lot_order();
        plan.budgets_to_upsert.push(budget);
        plan.pools_to_add.push(pool);
        plan.postings_to_add.push(Posting {
            id: format!("{}:post:1", input.operation_id),
            operation_id: input.operation_id.clone(),
            pool_id: input.pool_id.clone(),
            delta: input.amount,
            transaction_id: None,
            created_at: input.recorded_at,
        });
        plan.fund_lots_to_add.push(FundLot {
            id: lot_id.clone(),
            pool_id: input.pool_id.clone(),
            origin_operation_id: input.operation_id.clone(),
            parent_lot_id: None,
            initial_amount: input.amount,
            created_order: lot_order,
            created_at: input.recorded_at,
        });
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{}:mv:1", input.operation_id),
            operation_id: input.operation_id.clone(),
            pool_id: input.pool_id.clone(),
            lot_id: Some(lot_id),
            kind: LotMovementKind::Issue,
            amount: input.amount,
            source_movement_id: None,
            created_at: input.recorded_at,
        });
        Ok(plan)
    }

    pub fn plan_update_budget(
        snapshot: &LedgerSnapshot,
        input: &UpdateBudgetInput,
        today: LedgerDate,
    ) -> Result<ChangePlan, CoreError> {
        validate_non_empty_name(&input.name, "budget name")?;
        input.amount.require_business_positive()?;

        let current = snapshot
            .budgets
            .iter()
            .find(|b| b.id == input.budget_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::BUDGET_NOT_FOUND,
                    format!("budget '{}' not found", input.budget_id),
                )
            })?;
        if current.status == BudgetStatus::Deleted {
            return Err(CoreError::validation(
                codes::BUDGET_DELETED,
                format!("budget '{}' is deleted", input.budget_id),
            ));
        }

        let has_current_settlement = current_settlement_carried(snapshot, current).is_some();
        let was_archived = is_budget_effectively_archived(current, today) || has_current_settlement;
        if was_archived && input.range.end_inclusive() >= today {
            return Err(CoreError::validation(
                codes::BUDGET_ARCHIVED,
                format!(
                    "archived budget '{}' cannot be reopened via update; use extend_budget instead",
                    current.id
                ),
            ));
        }

        let trimmed_name = input.name.trim().to_owned();
        let fingerprint = fingerprint_update_budget(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

        // R27 (Plan A): Validate explicit unlink / keep choices for out-of-range linked expenses
        // when changing a budget's date range.
        let mut unlink_ids: Vec<String> =
            Vec::with_capacity(input.unlink_out_of_range_expense_ids.len());
        let mut unlink_set: HashSet<&str> =
            HashSet::with_capacity(input.unlink_out_of_range_expense_ids.len());
        for eid in &input.unlink_out_of_range_expense_ids {
            if !unlink_set.insert(eid.as_str()) {
                return Err(CoreError::validation(
                    codes::DUPLICATE_BUDGET_LINK,
                    format!("duplicate unlink expense id '{eid}'"),
                ));
            }
            let linked = snapshot
                .expense_budget_links
                .iter()
                .any(|l| l.expense_id == *eid && l.budget_id == current.id);
            if !linked {
                return Err(CoreError::validation(
                    codes::TRANSACTION_NOT_FOUND,
                    format!("expense '{eid}' is not linked to budget '{}'", current.id),
                ));
            }
            let exp_tx = snapshot
                .transactions
                .iter()
                .find(|t| {
                    t.id == *eid && t.deleted_at.is_none() && t.kind == TransactionKind::Expense
                })
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::TRANSACTION_NOT_FOUND,
                        format!("active expense '{eid}' not found"),
                    )
                })?;
            if input.range.contains(exp_tx.accounting_date) {
                return Err(CoreError::validation(
                    codes::INVALID_DATE_RANGE,
                    format!(
                        "expense '{eid}' ({}) is inside the new budget range {}~{}",
                        exp_tx.accounting_date,
                        input.range.start(),
                        input.range.end_inclusive()
                    ),
                ));
            }
            unlink_ids.push(eid.clone());
        }
        unlink_ids.sort();

        if input.range != current.range && !input.confirm_keep_out_of_range_expenses {
            let remaining_out_of_range_count = snapshot
                .expense_budget_links
                .iter()
                .filter(|l| {
                    l.budget_id == current.id && !unlink_set.contains(l.expense_id.as_str())
                })
                .filter(|l| {
                    snapshot.transactions.iter().any(|t| {
                        t.id == l.expense_id
                            && t.deleted_at.is_none()
                            && t.kind == TransactionKind::Expense
                            && !input.range.contains(t.accounting_date)
                    })
                })
                .count();
            if remaining_out_of_range_count > 0 {
                return Err(CoreError::validation(
                    codes::BUDGET_OUT_OF_RANGE_EXPENSES,
                    format!(
                        "budget '{}' has {remaining_out_of_range_count} linked expense(s) outside {}~{}; confirm keeping or unlink them",
                        current.name,
                        input.range.start(),
                        input.range.end_inclusive()
                    ),
                ));
            }
        }

        let updated = Budget {
            id: current.id.clone(),
            pool_id: current.pool_id.clone(),
            name: trimmed_name.clone(),
            amount: input.amount,
            range: input.range,
            status: if has_current_settlement {
                BudgetStatus::Archived
            } else {
                derive_budget_status(input.range, today, false)
            },
            lifecycle_generation: current.lifecycle_generation,
        };
        plan.budgets_to_upsert.push(updated);
        plan.budget_changes_to_add.push(BudgetChange {
            id: format!("{}:chg:1", input.operation_id),
            budget_id: current.id.clone(),
            operation_id: input.operation_id.clone(),
            old_name: current.name.clone(),
            new_name: trimmed_name.clone(),
            old_amount: current.amount,
            new_amount: input.amount,
            old_range: current.range,
            new_range: input.range,
            changed_at: input.recorded_at,
        });

        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;

        for eid in &unlink_ids {
            let exp_tx = snapshot
                .transactions
                .iter()
                .find(|t| {
                    t.id == *eid && t.deleted_at.is_none() && t.kind == TransactionKind::Expense
                })
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::TRANSACTION_NOT_FOUND,
                        format!("active expense '{eid}' not found"),
                    )
                })?;
            let active_refunds: Vec<&Transaction> = snapshot
                .transactions
                .iter()
                .filter(|r| {
                    r.deleted_at.is_none()
                        && r.kind == TransactionKind::Refund
                        && r.original_expense_id.as_deref() == Some(exp_tx.id.as_str())
                })
                .collect();
            let mut total_refunded = Money::ZERO;
            plan.expense_budget_links_to_delete
                .push((exp_tx.id.clone(), current.id.clone()));
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:{seq}:unlink", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: current.pool_id.clone(),
                delta: exp_tx.amount,
                transaction_id: Some(exp_tx.id.clone()),
                created_at: input.recorded_at,
            });
            for (r_idx, rf) in (1usize..).zip(&active_refunds) {
                total_refunded = total_refunded.checked_add(rf.amount)?;
                plan.postings_to_add.push(Posting {
                    id: format!("{}:post:{seq}:unlinkrf:{r_idx}", input.operation_id),
                    operation_id: input.operation_id.clone(),
                    pool_id: current.pool_id.clone(),
                    delta: rf.amount.checked_neg()?,
                    transaction_id: Some(rf.id.clone()),
                    created_at: input.recorded_at,
                });
            }
            let net_credit = exp_tx.amount.checked_sub(total_refunded)?;
            if net_credit.is_positive() {
                let op_ids = crate::domain::lifecycle::collect_expense_debit_ops(
                    snapshot,
                    &exp_tx.id,
                    &current.pool_id,
                );
                refund_pool_exact_release(
                    snapshot,
                    &mut plan,
                    &current.pool_id,
                    &op_ids,
                    net_credit,
                    &input.operation_id,
                    input.recorded_at,
                    &mut next_lot_order,
                    &mut seq,
                )?;
            }
            seq += 1;
        }

        let delta = input.amount.checked_sub(current.amount)?;

        if delta.is_positive() {
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:{seq}", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: current.pool_id.clone(),
                delta,
                transaction_id: None,
                created_at: input.recorded_at,
            });
            credit_pool_compensate_then_issue(
                snapshot,
                &mut plan,
                &current.pool_id,
                delta,
                &input.operation_id,
                input.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
        } else if delta.is_negative() {
            let reduction = delta.checked_neg()?;
            let balance_before = effective_pool_balance(snapshot, &plan, &current.pool_id)?;
            let balance_after = balance_before.checked_sub(reduction)?;
            if has_current_settlement {
                let carried_s =
                    current_settlement_carried(snapshot, current).unwrap_or(Money::ZERO);
                let sd = compute_settlement_delta(balance_after, carried_s)?;
                if sd.delta.is_negative() {
                    return Err(CoreError::coded(
                        ErrorCode::InsufficientRecoverableFunds,
                        format!(
                            "reducing settled archived budget '{}' requires clawback {}; use recovery-aware flow",
                            current.id,
                            sd.delta.checked_neg()?
                        ),
                    ));
                }
            }
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:{seq}", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: current.pool_id.clone(),
                delta,
                transaction_id: None,
                created_at: input.recorded_at,
            });
            debit_pool_fifo_then_deficit(
                snapshot,
                &mut plan,
                &current.pool_id,
                reduction,
                &input.operation_id,
                input.recorded_at,
                &mut seq,
            )?;
            if balance_after.is_negative() {
                plan.requires_confirmation = true;
                plan.warnings
                    .push(PlanWarning::BudgetOverdraft(BudgetOverdraftWarning {
                        budget_id: current.id.clone(),
                        budget_name: trimmed_name,
                        balance_before,
                        deducted_amount: reduction,
                        balance_after,
                        overdraft_amount: balance_after.checked_neg()?,
                    }));
            }
        }

        if has_current_settlement
            && effective_pool_balance(snapshot, &plan, &current.pool_id)?.is_positive()
        {
            seq += 1;
            crate::domain::lifecycle::reconcile_archived_budget_positive_delta(
                snapshot,
                &mut plan,
                current,
                &input.operation_id,
                input.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
        }

        Ok(plan)
    }

    pub fn plan_record_expense(
        snapshot: &LedgerSnapshot,
        input: &RecordExpenseInput,
    ) -> Result<ChangePlan, CoreError> {
        let empty = BTreeMap::new();
        crate::domain::lifecycle::plan_record_expense_with_recovery(snapshot, input, &empty)
    }

    pub fn plan_record_income(
        snapshot: &LedgerSnapshot,
        input: &RecordIncomeInput,
    ) -> Result<ChangePlan, CoreError> {
        input.amount.require_business_positive()?;
        validate_not_future_date(
            input.timestamps.accounting_date,
            input.timestamps.recorded_at,
        )?;
        if snapshot
            .transactions
            .iter()
            .any(|tx| tx.id == input.transaction_id)
        {
            return Err(CoreError::validation(
                codes::DUPLICATE_ID,
                format!("transaction id '{}' already exists", input.transaction_id),
            ));
        }
        if input.allocations.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_ALLOCATIONS,
                "income must include at least one allocation target",
            ));
        }
        let (cat_id, cat_snapshot) =
            resolve_category_snapshot(input.category_id.as_deref(), &snapshot.categories)?;

        let today = LedgerDate::from_unix_timestamp_shanghai(input.timestamps.recorded_at)?;
        let mut total_allocated = Money::ZERO;
        for alloc in &input.allocations {
            alloc.amount.require_business_positive()?;
            let pool = snapshot
                .pools
                .iter()
                .find(|p| p.id == alloc.target_pool_id)
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::POOL_NOT_FOUND,
                        format!("target pool '{}' not found", alloc.target_pool_id),
                    )
                })?;
            if let Some(budget_id) = pool.budget_id.as_deref() {
                let budget = snapshot
                    .budgets
                    .iter()
                    .find(|b| b.id == budget_id)
                    .ok_or_else(|| {
                        CoreError::validation(
                            codes::BUDGET_NOT_FOUND,
                            format!("budget '{budget_id}' for pool '{}' not found", pool.id),
                        )
                    })?;
                if budget.status == BudgetStatus::Deleted {
                    return Err(CoreError::validation(
                        codes::BUDGET_DELETED,
                        format!("cannot allocate income to deleted budget '{budget_id}'"),
                    ));
                }
                if is_budget_effectively_archived(budget, today) {
                    return Err(CoreError::validation(
                        codes::BUDGET_ARCHIVED,
                        format!("cannot allocate income to archived budget '{budget_id}'"),
                    ));
                }
            }
            total_allocated = total_allocated.checked_add(alloc.amount)?;
        }

        if total_allocated != input.amount {
            return Err(CoreError::validation(
                codes::INCOME_ALLOCATION_MISMATCH,
                format!(
                    "income allocations total {} must equal income amount {}",
                    total_allocated, input.amount
                ),
            ));
        }

        let fingerprint = fingerprint_record_income(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

        plan.transactions_to_add.push(Transaction {
            id: input.transaction_id.clone(),
            kind: TransactionKind::Income,
            amount: input.amount,
            occurred_at: input.timestamps.occurred_at,
            accounting_date: input.timestamps.accounting_date,
            recorded_at: input.timestamps.recorded_at,
            category_id: cat_id,
            category_name_snapshot: cat_snapshot,
            original_expense_id: None,
            note: input.note.clone(),
            deleted_at: None,
        });

        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        for alloc in &input.allocations {
            plan.income_allocations_to_add.push(IncomeAllocation {
                id: format!("{}:alloc:{seq}", input.operation_id),
                income_id: input.transaction_id.clone(),
                target_pool_id: alloc.target_pool_id.clone(),
                amount: alloc.amount,
            });
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:{seq}", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: alloc.target_pool_id.clone(),
                delta: alloc.amount,
                transaction_id: Some(input.transaction_id.clone()),
                created_at: input.timestamps.recorded_at,
            });
            credit_pool_compensate_then_issue(
                snapshot,
                &mut plan,
                &alloc.target_pool_id,
                alloc.amount,
                &input.operation_id,
                input.timestamps.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
            seq += 1;
        }

        Ok(plan)
    }

    pub fn plan_record_refund(
        snapshot: &LedgerSnapshot,
        input: &RecordRefundInput,
    ) -> Result<ChangePlan, CoreError> {
        input.amount.require_business_positive()?;
        validate_not_future_date(
            input.timestamps.accounting_date,
            input.timestamps.recorded_at,
        )?;
        if snapshot
            .transactions
            .iter()
            .any(|tx| tx.id == input.transaction_id)
        {
            return Err(CoreError::validation(
                codes::DUPLICATE_ID,
                format!("transaction id '{}' already exists", input.transaction_id),
            ));
        }

        let original = snapshot
            .transactions
            .iter()
            .find(|tx| tx.id == input.original_expense_id && tx.deleted_at.is_none())
            .ok_or_else(|| {
                CoreError::validation(
                    codes::EXPENSE_NOT_FOUND,
                    format!("original expense '{}' not found", input.original_expense_id),
                )
            })?;

        if original.kind != TransactionKind::Expense {
            return Err(CoreError::validation(
                codes::ORIGINAL_NOT_EXPENSE,
                format!(
                    "transaction '{}' has kind '{}', expected 'expense'",
                    original.id,
                    original.kind.as_str()
                ),
            ));
        }

        if input.timestamps.accounting_date < original.accounting_date {
            return Err(CoreError::validation(
                codes::INVALID_DATE,
                format!(
                    "refund accounting_date {} cannot be earlier than original expense date {}",
                    input.timestamps.accounting_date, original.accounting_date
                ),
            ));
        }

        let already_refunded = refunded_total_for_expense(&original.id, &snapshot.transactions)?;
        validate_refund_amount(original.amount, already_refunded, input.amount)?;

        let fingerprint = fingerprint_record_refund(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

        plan.transactions_to_add.push(Transaction {
            id: input.transaction_id.clone(),
            kind: TransactionKind::Refund,
            amount: input.amount,
            occurred_at: input.timestamps.occurred_at,
            accounting_date: input.timestamps.accounting_date,
            recorded_at: input.timestamps.recorded_at,
            category_id: original.category_id.clone(),
            category_name_snapshot: original.category_name_snapshot.clone(),
            original_expense_id: Some(original.id.clone()),
            note: input.note.clone(),
            deleted_at: None,
        });

        let linked_budget_ids: Vec<&str> = snapshot
            .expense_budget_links
            .iter()
            .filter(|link| link.expense_id == original.id)
            .map(|link| link.budget_id.as_str())
            .collect();

        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        for budget_id in linked_budget_ids {
            let budget = snapshot
                .budgets
                .iter()
                .find(|b| b.id == budget_id)
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::BUDGET_NOT_FOUND,
                        format!("linked budget '{budget_id}' not found"),
                    )
                })?;

            // Collect all expense debit operation IDs on this budget pool for exact release / deficit attribution.
            let mut expense_op_ids: Vec<&str> = Vec::new();
            for p in &snapshot.postings {
                if p.transaction_id.as_deref() == Some(original.id.as_str())
                    && p.pool_id == budget.pool_id
                    && p.delta.is_negative()
                    && !expense_op_ids.contains(&p.operation_id.as_str())
                {
                    expense_op_ids.push(p.operation_id.as_str());
                }
            }

            // Each linked budget independently recovers the full refund amount.
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:{seq}", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: budget.pool_id.clone(),
                delta: input.amount,
                transaction_id: Some(input.transaction_id.clone()),
                created_at: input.timestamps.recorded_at,
            });
            refund_pool_exact_release(
                snapshot,
                &mut plan,
                &budget.pool_id,
                &expense_op_ids,
                input.amount,
                &input.operation_id,
                input.timestamps.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
            if current_settlement_carried(snapshot, budget).is_some() {
                seq += 1;
                crate::domain::lifecycle::reconcile_archived_budget_positive_delta(
                    snapshot,
                    &mut plan,
                    budget,
                    &input.operation_id,
                    input.timestamps.recorded_at,
                    &mut next_lot_order,
                    &mut seq,
                )?;
            }
            seq += 1;
        }

        Ok(plan)
    }

    pub fn plan_transfer_funds(
        snapshot: &LedgerSnapshot,
        input: &TransferFundsInput,
    ) -> Result<ChangePlan, CoreError> {
        input.amount.require_business_positive()?;
        if input.from_pool_id == input.to_pool_id {
            return Err(CoreError::validation(
                codes::SAME_POOL_TRANSFER,
                "cannot transfer funds from a pool to itself",
            ));
        }

        let today = LedgerDate::from_unix_timestamp_shanghai(input.recorded_at)?;
        let from_pool = ensure_active_pool(snapshot, &input.from_pool_id, "source")?;
        let to_pool = ensure_active_pool(snapshot, &input.to_pool_id, "destination")?;
        ensure_pool_not_archived(snapshot, from_pool, "source", today)?;
        ensure_pool_not_archived(snapshot, to_pool, "destination", today)?;

        let empty_plan = ChangePlan::empty("", snapshot.revision, "");
        let available_lots =
            effective_available_lots_for_pool(snapshot, &empty_plan, &from_pool.id)?;
        let mut total_available = Money::ZERO;
        for (_, rem) in &available_lots {
            total_available = total_available.checked_add(*rem)?;
        }
        if total_available < input.amount {
            return Err(CoreError::coded(
                ErrorCode::InsufficientRecoverableFunds,
                format!(
                    "pool '{}' available {} is less than requested transfer {}",
                    from_pool.id, total_available, input.amount
                ),
            ));
        }

        let fingerprint = fingerprint_transfer_funds(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

        // Zero transactions created: transfers never count as income or expense.
        let neg_amount = input.amount.checked_neg()?;
        plan.postings_to_add.push(Posting {
            id: format!("{}:post:out", input.operation_id),
            operation_id: input.operation_id.clone(),
            pool_id: from_pool.id.clone(),
            delta: neg_amount,
            transaction_id: None,
            created_at: input.recorded_at,
        });
        plan.postings_to_add.push(Posting {
            id: format!("{}:post:in", input.operation_id),
            operation_id: input.operation_id.clone(),
            pool_id: to_pool.id.clone(),
            delta: input.amount,
            transaction_id: None,
            created_at: input.recorded_at,
        });

        let mut remaining_to_move = input.amount;
        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        for (src_lot_id, lot_rem) in available_lots {
            if !remaining_to_move.is_positive() {
                break;
            }
            let take = if remaining_to_move <= lot_rem {
                remaining_to_move
            } else {
                lot_rem
            };
            transfer_lot_leg(
                snapshot,
                &mut plan,
                &src_lot_id,
                &from_pool.id,
                &to_pool.id,
                take,
                &input.operation_id,
                input.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
            remaining_to_move = remaining_to_move.checked_sub(take)?;
            seq += 1;
        }

        Ok(plan)
    }

    pub fn plan_recover_funds(
        snapshot: &LedgerSnapshot,
        input: &RecoverFundsInput,
    ) -> Result<ChangePlan, CoreError> {
        let today = LedgerDate::from_unix_timestamp_shanghai(input.recorded_at)?;
        let target_pool = ensure_active_pool(snapshot, &input.request.target_pool_id, "target")?;
        ensure_pool_not_archived(snapshot, target_pool, "target", today)?;

        let analysis = ProvenanceResolver::analyze_recovery(snapshot, &input.request)?;
        if !analysis.is_feasible {
            return Err(CoreError::coded(
                ErrorCode::InsufficientRecoverableFunds,
                format!(
                    "requested recovery {} exceeds maximum recoverable {}",
                    analysis.requested_amount, analysis.max_recoverable_amount
                ),
            ));
        }

        if analysis.shortfall_amount.is_zero() {
            if !input.replacement_selections.is_empty() {
                return Err(CoreError::validation(
                    codes::INVALID_REPLACEMENT_SELECTION,
                    "replacement selections must be empty when same-origin funds cover the recovery",
                ));
            }
        } else {
            if input.replacement_selections.is_empty() {
                return Err(CoreError::validation(
                    codes::REPLACEMENT_SELECTION_REQUIRED,
                    format!(
                        "explicit replacement lot selection is required to cover shortfall {}",
                        analysis.shortfall_amount
                    ),
                ));
            }
            let candidate_map: HashMap<&str, Money> = analysis
                .replacement_candidates
                .iter()
                .map(|c| (c.lot_id.as_str(), c.available_amount))
                .collect();
            let mut seen_lot_ids = HashSet::with_capacity(input.replacement_selections.len());
            let mut selected_total = Money::ZERO;
            for sel in &input.replacement_selections {
                sel.amount.require_business_positive()?;
                if !seen_lot_ids.insert(sel.lot_id.as_str()) {
                    return Err(CoreError::validation(
                        codes::INVALID_REPLACEMENT_SELECTION,
                        format!("duplicate replacement lot selection '{}'", sel.lot_id),
                    ));
                }
                let Some(avail) = candidate_map.get(sel.lot_id.as_str()).copied() else {
                    return Err(CoreError::validation(
                        codes::INVALID_REPLACEMENT_SELECTION,
                        format!(
                            "lot '{}' is not an eligible replacement candidate",
                            sel.lot_id
                        ),
                    ));
                };
                if sel.amount > avail {
                    return Err(CoreError::coded(
                        ErrorCode::InsufficientRecoverableFunds,
                        format!(
                            "replacement selection {} exceeds available {} on lot '{}'",
                            sel.amount, avail, sel.lot_id
                        ),
                    ));
                }
                selected_total = selected_total.checked_add(sel.amount)?;
            }
            if selected_total != analysis.shortfall_amount {
                return Err(CoreError::validation(
                    codes::INVALID_REPLACEMENT_SELECTION,
                    format!(
                        "selected replacement total {} must strictly equal shortfall {}",
                        selected_total, analysis.shortfall_amount
                    ),
                ));
            }
        }

        // Build deterministic list of transfer legs: same-origin first, then user-selected replacements.
        let mut legs: Vec<(String, String, Money)> = Vec::new();
        for leg in &analysis.same_origin_legs {
            if leg.planned_amount.is_positive() {
                legs.push((leg.lot_id.clone(), leg.pool_id.clone(), leg.planned_amount));
            }
        }
        let candidate_pool_map: HashMap<&str, &str> = analysis
            .replacement_candidates
            .iter()
            .map(|c| (c.lot_id.as_str(), c.pool_id.as_str()))
            .collect();
        let mut sorted_replacements = input.replacement_selections.clone();
        sorted_replacements.sort_by(|a, b| a.lot_id.cmp(&b.lot_id));
        for sel in &sorted_replacements {
            let pool_id = candidate_pool_map
                .get(sel.lot_id.as_str())
                .copied()
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::INVALID_REPLACEMENT_SELECTION,
                        format!("missing candidate pool for lot '{}'", sel.lot_id),
                    )
                })?;
            legs.push((sel.lot_id.clone(), pool_id.to_owned(), sel.amount));
        }

        let fingerprint = fingerprint_recover_funds(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        if let crate::domain::provenance::RecoveryScope::TransferOperation { operation_id } =
            &input.request.scope
        {
            plan.recovered_source_operation_id = Some(operation_id.clone());
        }

        // Aggregate one negative posting per source pool + one positive posting for target pool.
        let mut outflow_by_source_pool: BTreeMap<String, Money> = BTreeMap::new();
        for (_, pool_id, amt) in &legs {
            let entry = outflow_by_source_pool
                .entry(pool_id.clone())
                .or_insert(Money::ZERO);
            *entry = entry.checked_add(*amt)?;
        }
        for (src_pool_id, amt) in &outflow_by_source_pool {
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:out:{src_pool_id}", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: src_pool_id.clone(),
                delta: amt.checked_neg()?,
                transaction_id: None,
                created_at: input.recorded_at,
            });
        }
        plan.postings_to_add.push(Posting {
            id: format!("{}:post:in", input.operation_id),
            operation_id: input.operation_id.clone(),
            pool_id: input.request.target_pool_id.clone(),
            delta: analysis.requested_amount,
            transaction_id: None,
            created_at: input.recorded_at,
        });

        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        for (lot_id, src_pool_id, amt) in legs {
            transfer_lot_leg(
                snapshot,
                &mut plan,
                &lot_id,
                &src_pool_id,
                &input.request.target_pool_id,
                amt,
                &input.operation_id,
                input.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
            seq += 1;
        }

        Ok(plan)
    }
}

pub(crate) fn is_budget_effectively_archived(budget: &Budget, today: LedgerDate) -> bool {
    budget.status != BudgetStatus::Deleted
        && (budget.status == BudgetStatus::Archived || today > budget.range.end_inclusive())
}

pub(crate) fn current_settlement_carried(
    snapshot: &LedgerSnapshot,
    budget: &Budget,
) -> Option<Money> {
    snapshot
        .budget_settlements
        .iter()
        .find(|s| s.budget_id == budget.id && s.lifecycle_generation == budget.lifecycle_generation)
        .map(|s| s.carried_amount)
}

pub(crate) fn effective_settlement_carried(
    snapshot: &LedgerSnapshot,
    plan: &ChangePlan,
    budget: &Budget,
) -> Option<Money> {
    plan.budget_settlements_to_upsert
        .iter()
        .rev()
        .find(|s| s.budget_id == budget.id && s.lifecycle_generation == budget.lifecycle_generation)
        .or_else(|| {
            snapshot.budget_settlements.iter().find(|s| {
                s.budget_id == budget.id && s.lifecycle_generation == budget.lifecycle_generation
            })
        })
        .map(|s| s.carried_amount)
}

pub(crate) fn ensure_pool_not_archived(
    snapshot: &LedgerSnapshot,
    pool: &Pool,
    role: &str,
    today: LedgerDate,
) -> Result<(), CoreError> {
    if let Some(budget_id) = pool.budget_id.as_deref() {
        if let Some(budget) = snapshot.budgets.iter().find(|b| b.id == budget_id) {
            if is_budget_effectively_archived(budget, today)
                || current_settlement_carried(snapshot, budget).is_some()
            {
                return Err(CoreError::validation(
                    codes::BUDGET_ARCHIVED,
                    format!(
                        "{role} budget '{budget_id}' is archived; re-extend it before transferring funds"
                    ),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn effective_pool_balance(
    snapshot: &LedgerSnapshot,
    plan: &ChangePlan,
    pool_id: &str,
) -> Result<Money, CoreError> {
    let base = compute_pool_balance(pool_id, &snapshot.postings)?;
    let pending = compute_pool_balance(pool_id, &plan.postings_to_add)?;
    base.checked_add(pending)
}

pub(crate) fn effective_pool_deficit(
    snapshot: &LedgerSnapshot,
    plan: &ChangePlan,
    pool_id: &str,
) -> Result<Money, CoreError> {
    let base = compute_pool_deficit(pool_id, &snapshot.lot_movements)?;
    let pending = compute_pool_deficit(pool_id, &plan.lot_movements_to_add)?;
    base.checked_add(pending)
}

/// Return all available (`remaining > 0`) lots in `pool_id` sorted FIFO `(created_order, lot_id)`,
/// combining both `snapshot` and pending mutations already staged inside `plan`.
pub(crate) fn effective_available_lots_for_pool(
    snapshot: &LedgerSnapshot,
    plan: &ChangePlan,
    pool_id: &str,
) -> Result<Vec<(LotId, Money)>, CoreError> {
    let mut meta: HashMap<&str, i64> = HashMap::new();
    let mut remainings: HashMap<&str, Money> = HashMap::new();

    for lot in snapshot
        .fund_lots
        .iter()
        .chain(plan.fund_lots_to_add.iter())
    {
        if lot.pool_id == pool_id {
            meta.insert(lot.id.as_str(), lot.created_order);
            remainings.insert(lot.id.as_str(), Money::ZERO);
        }
    }
    if remainings.is_empty() {
        return Ok(Vec::new());
    }

    for mv in snapshot
        .lot_movements
        .iter()
        .chain(plan.lot_movements_to_add.iter())
    {
        if mv.pool_id != pool_id {
            continue;
        }
        let Some(lot_id) = mv.lot_id.as_deref() else {
            continue;
        };
        if mv.kind.is_pool_deficit_kind() {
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

    let mut available: Vec<(LotId, i64, Money)> = remainings
        .into_iter()
        .filter_map(|(id, rem)| {
            if rem.is_positive() {
                let order = meta.get(id).copied().unwrap_or(0);
                Some((id.to_owned(), order, rem))
            } else {
                None
            }
        })
        .collect();
    available.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    Ok(available
        .into_iter()
        .map(|(id, _, rem)| (id, rem))
        .collect())
}

pub(crate) fn ensure_active_pool<'a>(
    snapshot: &'a LedgerSnapshot,
    pool_id: &str,
    role: &str,
) -> Result<&'a Pool, CoreError> {
    let pool = snapshot
        .pools
        .iter()
        .find(|p| p.id == pool_id)
        .ok_or_else(|| {
            CoreError::validation(
                codes::POOL_NOT_FOUND,
                format!("{role} pool '{pool_id}' not found"),
            )
        })?;
    if let Some(budget_id) = pool.budget_id.as_deref() {
        let budget = snapshot
            .budgets
            .iter()
            .find(|b| b.id == budget_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::BUDGET_NOT_FOUND,
                    format!("budget '{budget_id}' for {role} pool '{pool_id}' not found"),
                )
            })?;
        if budget.status == BudgetStatus::Deleted {
            return Err(CoreError::validation(
                codes::BUDGET_DELETED,
                format!("{role} budget '{budget_id}' is deleted"),
            ));
        }
    }
    Ok(pool)
}

/// Transfer `amount` from a single source lot `src_lot_id` in `from_pool_id` to `to_pool_id`.
/// Prioritizes compensating destination pool `deficit` before issuing a single-parent child lot.
/// Never merges multiple source lots.
#[allow(clippy::too_many_arguments)]
pub(crate) fn transfer_lot_leg(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    src_lot_id: &str,
    from_pool_id: &str,
    to_pool_id: &str,
    amount: Money,
    operation_id: &str,
    created_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let mv_out_id = format!("{operation_id}:mv:{seq}:tout");
    plan.lot_movements_to_add.push(LotMovement {
        id: mv_out_id.clone(),
        operation_id: operation_id.to_owned(),
        pool_id: from_pool_id.to_owned(),
        lot_id: Some(src_lot_id.to_owned()),
        kind: LotMovementKind::TransferOut,
        amount,
        source_movement_id: None,
        created_at,
    });

    let base_deficit = compute_pool_deficit(to_pool_id, &snapshot.lot_movements)?;
    let pending_deficit = compute_pool_deficit(to_pool_id, &plan.lot_movements_to_add)?;
    let current_deficit = base_deficit.checked_add(pending_deficit)?;

    let comp_amount = if current_deficit.is_positive() {
        if amount <= current_deficit {
            amount
        } else {
            current_deficit
        }
    } else {
        Money::ZERO
    };

    if comp_amount.is_positive() {
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:comp"),
            operation_id: operation_id.to_owned(),
            pool_id: to_pool_id.to_owned(),
            lot_id: None,
            kind: LotMovementKind::Compensate,
            amount: comp_amount,
            source_movement_id: Some(mv_out_id.clone()),
            created_at,
        });
    }

    let child_amount = amount.checked_sub(comp_amount)?;
    if child_amount.is_positive() {
        let child_lot_id = format!("{operation_id}:lot:{seq}");
        let order = *next_lot_order;
        *next_lot_order += 1;
        plan.fund_lots_to_add.push(FundLot {
            id: child_lot_id.clone(),
            pool_id: to_pool_id.to_owned(),
            origin_operation_id: operation_id.to_owned(),
            parent_lot_id: Some(src_lot_id.to_owned()),
            initial_amount: child_amount,
            created_order: order,
            created_at,
        });
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:tin"),
            operation_id: operation_id.to_owned(),
            pool_id: to_pool_id.to_owned(),
            lot_id: Some(child_lot_id),
            kind: LotMovementKind::TransferIn,
            amount: child_amount,
            source_movement_id: Some(mv_out_id),
            created_at,
        });
    }

    Ok(())
}

/// Refund credit path with exact deficit repayment first and exact LIFO release of original
/// `Consume` movements via `source_movement_id`. Falls back to issuing a fresh lot only when
/// original deficits were already repaid by another credit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn refund_pool_exact_release(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    pool_id: &str,
    expense_op_ids: &[&str],
    amount: Money,
    operation_id: &str,
    created_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let current_deficit = effective_pool_deficit(snapshot, plan, pool_id)?;

    let mut need_comp = if current_deficit.is_positive() {
        if amount <= current_deficit {
            amount
        } else {
            current_deficit
        }
    } else {
        Money::ZERO
    };
    let mut rem = amount.checked_sub(need_comp)?;

    // Step A: Compensate existing deficit, prioritizing the original expense's deficit movements.
    if need_comp.is_positive() {
        let base_comp_map = compute_compensated_by_deficit(&snapshot.lot_movements)?;
        let pending_comp_map = compute_compensated_by_deficit(&plan.lot_movements_to_add)?;
        if !expense_op_ids.is_empty() {
            let mut orig_deficits: Vec<&LotMovement> = snapshot
                .lot_movements
                .iter()
                .filter(|m| {
                    expense_op_ids.contains(&m.operation_id.as_str())
                        && m.pool_id == pool_id
                        && m.kind == LotMovementKind::Deficit
                })
                .collect();
            orig_deficits.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| b.id.cmp(&a.id))
            });
            let mut new_comp_mvs = Vec::new();
            for (idx, def_mv) in (1usize..).zip(orig_deficits) {
                if !need_comp.is_positive() {
                    break;
                }
                let already = base_comp_map
                    .get(def_mv.id.as_str())
                    .copied()
                    .unwrap_or(Money::ZERO)
                    .checked_add(
                        pending_comp_map
                            .get(def_mv.id.as_str())
                            .copied()
                            .unwrap_or(Money::ZERO),
                    )?;
                if already >= def_mv.amount {
                    continue;
                }
                let open = def_mv.amount.checked_sub(already)?;
                let take = if need_comp <= open { need_comp } else { open };
                new_comp_mvs.push(LotMovement {
                    id: format!("{operation_id}:mv:{seq}:comp:d:{idx}"),
                    operation_id: operation_id.to_owned(),
                    pool_id: pool_id.to_owned(),
                    lot_id: None,
                    kind: LotMovementKind::Compensate,
                    amount: take,
                    source_movement_id: Some(def_mv.id.clone()),
                    created_at,
                });
                need_comp = need_comp.checked_sub(take)?;
            }
            drop(pending_comp_map);
            plan.lot_movements_to_add.extend(new_comp_mvs);
        }
        if need_comp.is_positive() {
            plan.lot_movements_to_add.push(LotMovement {
                id: format!("{operation_id}:mv:{seq}:comp"),
                operation_id: operation_id.to_owned(),
                pool_id: pool_id.to_owned(),
                lot_id: None,
                kind: LotMovementKind::Compensate,
                amount: need_comp,
                source_movement_id: None,
                created_at,
            });
        }
    }

    // Step B: Release original expense Consume movements in exact reverse FIFO order.
    if rem.is_positive() && !expense_op_ids.is_empty() {
        let base_released = compute_released_by_consume(&snapshot.lot_movements)?;
        let pending_released = compute_released_by_consume(&plan.lot_movements_to_add)?;
        let mut orig_consumes: Vec<&LotMovement> = snapshot
            .lot_movements
            .iter()
            .filter(|m| {
                expense_op_ids.contains(&m.operation_id.as_str())
                    && m.pool_id == pool_id
                    && m.kind == LotMovementKind::Consume
            })
            .collect();
        let lot_order_map: HashMap<&str, i64> = snapshot
            .fund_lots
            .iter()
            .map(|l| (l.id.as_str(), l.created_order))
            .collect();
        orig_consumes.sort_by(|a, b| {
            let ord_a = a
                .lot_id
                .as_deref()
                .and_then(|id| lot_order_map.get(id).copied())
                .unwrap_or(0);
            let ord_b = b
                .lot_id
                .as_deref()
                .and_then(|id| lot_order_map.get(id).copied())
                .unwrap_or(0);
            ord_b
                .cmp(&ord_a)
                .then_with(|| b.lot_id.cmp(&a.lot_id))
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| b.id.cmp(&a.id))
        });
        let mut new_release_mvs = Vec::new();
        for (idx, cons_mv) in (1usize..).zip(orig_consumes) {
            if !rem.is_positive() {
                break;
            }
            let already = base_released
                .get(cons_mv.id.as_str())
                .copied()
                .unwrap_or(Money::ZERO)
                .checked_add(
                    pending_released
                        .get(cons_mv.id.as_str())
                        .copied()
                        .unwrap_or(Money::ZERO),
                )?;
            if already >= cons_mv.amount {
                continue;
            }
            let releasable = cons_mv.amount.checked_sub(already)?;
            let take = if rem <= releasable { rem } else { releasable };
            new_release_mvs.push(LotMovement {
                id: format!("{operation_id}:mv:{seq}:rel:{idx}"),
                operation_id: operation_id.to_owned(),
                pool_id: pool_id.to_owned(),
                lot_id: cons_mv.lot_id.clone(),
                kind: LotMovementKind::Release,
                amount: take,
                source_movement_id: Some(cons_mv.id.clone()),
                created_at,
            });
            rem = rem.checked_sub(take)?;
        }
        drop(pending_released);
        plan.lot_movements_to_add.extend(new_release_mvs);
    }

    // Step C: Fallback issue only when original deficits were already repaid by another credit.
    if rem.is_positive() {
        let lot_id = format!("{operation_id}:lot:{seq}");
        let order = *next_lot_order;
        *next_lot_order += 1;
        plan.fund_lots_to_add.push(FundLot {
            id: lot_id.clone(),
            pool_id: pool_id.to_owned(),
            origin_operation_id: operation_id.to_owned(),
            parent_lot_id: None,
            initial_amount: rem,
            created_order: order,
            created_at,
        });
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:issue"),
            operation_id: operation_id.to_owned(),
            pool_id: pool_id.to_owned(),
            lot_id: Some(lot_id),
            kind: LotMovementKind::Issue,
            amount: rem,
            source_movement_id: None,
            created_at,
        });
    }

    Ok(())
}

pub(crate) fn validate_non_empty_name(name: &str, label: &str) -> Result<(), CoreError> {
    if name.trim().is_empty() {
        return Err(CoreError::validation(
            codes::EMPTY_NAME,
            format!("{label} must not be empty"),
        ));
    }
    Ok(())
}

fn validate_category_name(name: &str) -> Result<(), CoreError> {
    validate_non_empty_name(name, "category name")?;
    if name.trim() == UNCATEGORIZED_LABEL {
        return Err(CoreError::validation(
            codes::RESERVED_CATEGORY_NAME,
            format!("'{UNCATEGORIZED_LABEL}' is a reserved category name"),
        ));
    }
    Ok(())
}

pub(crate) fn validate_not_future_date(
    accounting_date: LedgerDate,
    recorded_at: i64,
) -> Result<(), CoreError> {
    let today = LedgerDate::from_unix_timestamp_shanghai(recorded_at)?;
    if accounting_date > today {
        return Err(CoreError::validation(
            codes::INVALID_DATE,
            format!("accounting_date {accounting_date} cannot be later than today {today}"),
        ));
    }
    Ok(())
}

/// Length-prefixed canonical field encoder preventing delimiter injection collisions.
pub(crate) fn fp_push(buf: &mut String, value: &str) {
    use std::fmt::Write;
    let _ = write!(buf, "{}:{value}|", value.len());
}

pub(crate) fn fp_push_opt(buf: &mut String, value: Option<&str>) {
    match value {
        Some(v) => {
            fp_push(buf, "some");
            fp_push(buf, v);
        }
        None => fp_push(buf, "none"),
    }
}

pub(crate) fn fingerprint_create_category(input: &CreateCategoryInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "create_category");
    fp_push(&mut buf, &input.category_id);
    fp_push(&mut buf, input.name.trim());
    buf
}

pub(crate) fn fingerprint_rename_category(input: &RenameCategoryInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "rename_category");
    fp_push(&mut buf, &input.category_id);
    fp_push(&mut buf, input.new_name.trim());
    buf
}

pub(crate) fn fingerprint_delete_category(input: &DeleteCategoryInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "delete_category");
    fp_push(&mut buf, &input.category_id);
    buf
}

pub(crate) fn fingerprint_create_budget(input: &CreateBudgetInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "create_budget");
    fp_push(&mut buf, &input.budget_id);
    fp_push(&mut buf, &input.pool_id);
    fp_push(&mut buf, input.name.trim());
    fp_push(&mut buf, &input.amount.cents().to_string());
    fp_push(&mut buf, &input.range.start().to_iso_string());
    fp_push(&mut buf, &input.range.end_inclusive().to_iso_string());
    buf
}

pub(crate) fn fingerprint_update_budget(input: &UpdateBudgetInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "update_budget");
    fp_push(&mut buf, &input.budget_id);
    fp_push(&mut buf, input.name.trim());
    fp_push(&mut buf, &input.amount.cents().to_string());
    fp_push(&mut buf, &input.range.start().to_iso_string());
    fp_push(&mut buf, &input.range.end_inclusive().to_iso_string());
    fp_push(
        &mut buf,
        if input.confirm_keep_out_of_range_expenses {
            "keep:1"
        } else {
            "keep:0"
        },
    );
    let mut sorted_unlink: Vec<&str> = input
        .unlink_out_of_range_expense_ids
        .iter()
        .map(String::as_str)
        .collect();
    sorted_unlink.sort_unstable();
    fp_push(&mut buf, &sorted_unlink.len().to_string());
    for id in sorted_unlink {
        fp_push(&mut buf, id);
    }
    buf
}

pub(crate) fn fingerprint_record_expense(input: &RecordExpenseInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "record_expense");
    fp_push(&mut buf, &input.transaction_id);
    fp_push(&mut buf, &input.amount.cents().to_string());
    fp_push(&mut buf, &input.timestamps.accounting_date.to_iso_string());
    fp_push_opt(&mut buf, input.category_id.as_deref());
    fp_push(&mut buf, &input.note);
    let mut sorted_budget_ids: Vec<&str> = input.budget_ids.iter().map(String::as_str).collect();
    sorted_budget_ids.sort_unstable();
    fp_push(&mut buf, &sorted_budget_ids.len().to_string());
    for bid in sorted_budget_ids {
        fp_push(&mut buf, bid);
    }
    buf
}

pub(crate) fn fingerprint_record_income(input: &RecordIncomeInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "record_income");
    fp_push(&mut buf, &input.transaction_id);
    fp_push(&mut buf, &input.amount.cents().to_string());
    fp_push(&mut buf, &input.timestamps.accounting_date.to_iso_string());
    fp_push_opt(&mut buf, input.category_id.as_deref());
    fp_push(&mut buf, &input.note);
    let mut sorted_allocs: Vec<(&str, i64)> = input
        .allocations
        .iter()
        .map(|a| (a.target_pool_id.as_str(), a.amount.cents()))
        .collect();
    sorted_allocs.sort_unstable();
    fp_push(&mut buf, &sorted_allocs.len().to_string());
    for (pool_id, cents) in sorted_allocs {
        fp_push(&mut buf, pool_id);
        fp_push(&mut buf, &cents.to_string());
    }
    buf
}

pub(crate) fn fingerprint_record_refund(input: &RecordRefundInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "record_refund");
    fp_push(&mut buf, &input.transaction_id);
    fp_push(&mut buf, &input.original_expense_id);
    fp_push(&mut buf, &input.amount.cents().to_string());
    fp_push(&mut buf, &input.timestamps.accounting_date.to_iso_string());
    fp_push(&mut buf, &input.note);
    buf
}

pub(crate) fn fingerprint_transfer_funds(input: &TransferFundsInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "transfer_funds");
    fp_push(&mut buf, &input.operation_id);
    fp_push(&mut buf, &input.from_pool_id);
    fp_push(&mut buf, &input.to_pool_id);
    fp_push(&mut buf, &input.amount.cents().to_string());
    buf
}

pub(crate) fn fingerprint_recover_funds(input: &RecoverFundsInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "recover_funds");
    fp_push(&mut buf, &input.operation_id);
    fp_push(&mut buf, &input.request.target_pool_id);
    match &input.request.scope {
        crate::domain::provenance::RecoveryScope::TransferOperation { operation_id } => {
            fp_push(&mut buf, "op");
            fp_push(&mut buf, operation_id);
        }
        crate::domain::provenance::RecoveryScope::RootLots { root_lot_ids } => {
            fp_push(&mut buf, "lots");
            let mut ids: Vec<&str> = root_lot_ids.iter().map(String::as_str).collect();
            ids.sort_unstable();
            fp_push(&mut buf, &ids.len().to_string());
            for id in ids {
                fp_push(&mut buf, id);
            }
        }
        crate::domain::provenance::RecoveryScope::BudgetSettlement {
            budget_id,
            lifecycle_generation,
        } => {
            fp_push(&mut buf, "settlement");
            fp_push(&mut buf, budget_id);
            fp_push(&mut buf, &lifecycle_generation.to_string());
        }
        crate::domain::provenance::RecoveryScope::PoolLotsOutflows { root_lot_ids } => {
            fp_push(&mut buf, "pool_outflows");
            let mut ids: Vec<&str> = root_lot_ids.iter().map(String::as_str).collect();
            ids.sort_unstable();
            fp_push(&mut buf, &ids.len().to_string());
            for id in ids {
                fp_push(&mut buf, id);
            }
        }
    }
    match input.request.requested_amount {
        Some(amt) => {
            fp_push(&mut buf, "some");
            fp_push(&mut buf, &amt.cents().to_string());
        }
        None => fp_push(&mut buf, "none"),
    }
    let mut sorted_replacements: Vec<(&str, i64)> = input
        .replacement_selections
        .iter()
        .map(|s| (s.lot_id.as_str(), s.amount.cents()))
        .collect();
    sorted_replacements.sort_unstable();
    fp_push(&mut buf, &sorted_replacements.len().to_string());
    for (lot_id, cents) in sorted_replacements {
        fp_push(&mut buf, lot_id);
        fp_push(&mut buf, &cents.to_string());
    }
    buf
}

/// Credit `amount` into `pool_id`, prioritizing repayment of existing pool `deficit`
/// before issuing a fresh immutable `FundLot` for any remainder.
/// Accounts for pending movements already added inside `plan` (e.g. split income targeting
/// the same pool twice).
#[allow(clippy::too_many_arguments)]
pub(crate) fn credit_pool_compensate_then_issue(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    pool_id: &str,
    amount: Money,
    operation_id: &str,
    created_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let current_deficit = effective_pool_deficit(snapshot, plan, pool_id)?;

    let compensate_amount = if current_deficit.is_positive() {
        if amount <= current_deficit {
            amount
        } else {
            current_deficit
        }
    } else {
        Money::ZERO
    };

    if compensate_amount.is_positive() {
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:comp"),
            operation_id: operation_id.to_owned(),
            pool_id: pool_id.to_owned(),
            lot_id: None,
            kind: LotMovementKind::Compensate,
            amount: compensate_amount,
            source_movement_id: None,
            created_at,
        });
    }

    let issue_amount = amount.checked_sub(compensate_amount)?;
    if issue_amount.is_positive() {
        let lot_id = format!("{operation_id}:lot:{seq}");
        let order = *next_lot_order;
        *next_lot_order += 1;
        plan.fund_lots_to_add.push(FundLot {
            id: lot_id.clone(),
            pool_id: pool_id.to_owned(),
            origin_operation_id: operation_id.to_owned(),
            parent_lot_id: None,
            initial_amount: issue_amount,
            created_order: order,
            created_at,
        });
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:issue"),
            operation_id: operation_id.to_owned(),
            pool_id: pool_id.to_owned(),
            lot_id: Some(lot_id),
            kind: LotMovementKind::Issue,
            amount: issue_amount,
            source_movement_id: None,
            created_at,
        });
    }

    Ok(())
}

/// Debit `amount` from `pool_id` using FIFO `(created_order, lot_id)` lot consumption
/// across both persisted snapshot lots and lots staged inside `plan`;
/// any shortfall is recorded as an independent pool `Deficit` movement.
pub(crate) fn debit_pool_fifo_then_deficit(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    pool_id: &str,
    amount: Money,
    operation_id: &str,
    created_at: i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let available_lots = effective_available_lots_for_pool(snapshot, plan, pool_id)?;
    let mut remaining_to_debit = amount;

    for (consume_idx, (lot_id, lot_remaining)) in (1usize..).zip(available_lots) {
        if !remaining_to_debit.is_positive() {
            break;
        }
        let take = if remaining_to_debit <= lot_remaining {
            remaining_to_debit
        } else {
            lot_remaining
        };
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:cons:{consume_idx}"),
            operation_id: operation_id.to_owned(),
            pool_id: pool_id.to_owned(),
            lot_id: Some(lot_id),
            kind: LotMovementKind::Consume,
            amount: take,
            source_movement_id: None,
            created_at,
        });
        remaining_to_debit = remaining_to_debit.checked_sub(take)?;
    }

    if remaining_to_debit.is_positive() {
        plan.lot_movements_to_add.push(LotMovement {
            id: format!("{operation_id}:mv:{seq}:def"),
            operation_id: operation_id.to_owned(),
            pool_id: pool_id.to_owned(),
            lot_id: None,
            kind: LotMovementKind::Deficit,
            amount: remaining_to_debit,
            source_movement_id: None,
            created_at,
        });
    }

    Ok(())
}
