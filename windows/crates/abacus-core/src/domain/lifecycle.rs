use std::collections::{BTreeMap, HashMap, HashSet};

use crate::domain::budget::{
    derive_budget_status, Budget, BudgetChange, BudgetOverdraftWarning, BudgetStatus,
};
use crate::domain::change_plan::{ChangePlan, LedgerSnapshot, PlanWarning};
use crate::domain::date::{DateRange, LedgerDate, TransactionTimestamps};
use crate::domain::funds::{
    BudgetId, CategoryId, LotId, OperationId, Pool, PoolId, PoolKind, Posting, TransactionId,
};
use crate::domain::impact::{
    credit_pool_compensate_then_issue, current_settlement_carried, debit_pool_fifo_then_deficit,
    effective_available_lots_for_pool, effective_pool_balance, effective_settlement_carried,
    fingerprint_record_expense, fp_push, fp_push_opt, is_budget_effectively_archived,
    refund_pool_exact_release, transfer_lot_leg, validate_not_future_date, ImpactPlanner,
    IncomeAllocationInput, RecordExpenseInput,
};
use crate::domain::money::Money;
use crate::domain::provenance::{
    ProvenanceResolver, RecoveryAnalysis, RecoveryRequest, RecoveryScope, ReplacementSelection,
};
use crate::domain::settlement::{
    compute_settlement_delta, BudgetSettlement, SettlementDirection, SettlementOperationLink,
};
use crate::domain::transaction::{
    refunded_total_for_expense, resolve_category_snapshot, validate_refund_amount,
    ExpenseBudgetLink, IncomeAllocation, Transaction, TransactionKind,
};
use crate::domain::trash::{
    TrashGroup, TrashMemberKind, TrashMemberRef, DEFAULT_TRASH_RETENTION_SECONDS,
    PURGED_BUDGET_PLACEHOLDER, PURGED_CATEGORY_PLACEHOLDER,
};
use crate::errors::{codes, CoreError, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveBudgetInput {
    pub operation_id: OperationId,
    pub budget_id: BudgetId,
    pub today: LedgerDate,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtendBudgetInput {
    pub operation_id: OperationId,
    pub budget_id: BudgetId,
    pub new_end_date: LedgerDate,
    pub today: LedgerDate,
    pub replacement_selections: Vec<ReplacementSelection>,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachExpensesToBudgetInput {
    pub operation_id: OperationId,
    pub budget_id: BudgetId,
    pub expense_ids: Vec<TransactionId>,
    pub today: LedgerDate,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetroactiveExpenseInput {
    pub expense: RecordExpenseInput,
    pub replacement_selections: BTreeMap<PoolId, Vec<ReplacementSelection>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateTransactionPayload {
    Expense {
        amount: Money,
        timestamps: TransactionTimestamps,
        category_id: Option<CategoryId>,
        budget_ids: Vec<BudgetId>,
        note: String,
    },
    Income {
        amount: Money,
        timestamps: TransactionTimestamps,
        category_id: Option<CategoryId>,
        allocations: Vec<IncomeAllocationInput>,
        note: String,
    },
    Refund {
        amount: Money,
        timestamps: TransactionTimestamps,
        note: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateTransactionInput {
    pub operation_id: OperationId,
    pub transaction_id: TransactionId,
    pub payload: UpdateTransactionPayload,
    pub replacement_selections: BTreeMap<PoolId, Vec<ReplacementSelection>>,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftDeleteTransactionInput {
    pub operation_id: OperationId,
    pub group_id: String,
    pub transaction_id: TransactionId,
    pub replacement_selections: BTreeMap<PoolId, Vec<ReplacementSelection>>,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftDeleteBudgetInput {
    pub operation_id: OperationId,
    pub group_id: String,
    pub budget_id: BudgetId,
    pub evacuate_to_pool_id: Option<PoolId>,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreTrashGroupInput {
    pub operation_id: OperationId,
    pub group_id: String,
    pub today: LedgerDate,
    pub replacement_selections: BTreeMap<PoolId, Vec<ReplacementSelection>>,
    pub unlink_deleted_budgets: bool,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeTrashGroupInput {
    pub operation_id: OperationId,
    pub group_id: String,
    pub evacuate_to_pool_id: Option<PoolId>,
    pub purged_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetDeletePreview {
    pub budget_id: BudgetId,
    pub budget_name: String,
    pub remaining_balance: Money,
    pub external_funded_remaining: Money,
    pub active_linked_expense_count: u64,
    pub trashed_linked_expense_group_count: u64,
    pub requires_evacuation: bool,
    pub savings_pool_id: PoolId,
    pub unallocated_pool_id: PoolId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeTrashGroupPreview {
    pub group_id: String,
    pub has_budget_member: bool,
    pub budget_id: Option<BudgetId>,
    pub budget_name: Option<String>,
    pub remaining_balance: Money,
    pub external_funded_remaining: Money,
    pub active_linked_expense_count: u64,
    pub trashed_linked_expense_group_count: u64,
    pub trashed_allocated_income_group_count: u64,
    pub requires_evacuation: bool,
    pub savings_pool_id: PoolId,
    pub unallocated_pool_id: PoolId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactPreview {
    pub bundled_refund_ids: Vec<TransactionId>,
    pub recovery_analyses: Vec<RecoveryAnalysis>,
    pub overdraft_warnings: Vec<BudgetOverdraftWarning>,
    pub invalid_linked_budgets: Vec<(BudgetId, String)>,
    pub requires_replacement_selection: bool,
    pub is_feasible: bool,
    pub blocking_reason: Option<String>,
}

impl ImpactPreview {
    fn empty() -> Self {
        Self {
            bundled_refund_ids: Vec::new(),
            recovery_analyses: Vec::new(),
            overdraft_warnings: Vec::new(),
            invalid_linked_budgets: Vec::new(),
            requires_replacement_selection: false,
            is_feasible: true,
            blocking_reason: None,
        }
    }

    fn blocked(reason: String) -> Self {
        Self {
            bundled_refund_ids: Vec::new(),
            recovery_analyses: Vec::new(),
            overdraft_warnings: Vec::new(),
            invalid_linked_budgets: Vec::new(),
            requires_replacement_selection: false,
            is_feasible: false,
            blocking_reason: Some(reason),
        }
    }
}

/// Core expense planner supporting retroactive links to archived budgets with settlement clawback.
pub(crate) fn plan_record_expense_with_recovery(
    snapshot: &LedgerSnapshot,
    input: &RecordExpenseInput,
    replacements_by_pool: &BTreeMap<PoolId, Vec<ReplacementSelection>>,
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
    let today = LedgerDate::from_unix_timestamp_shanghai(input.timestamps.recorded_at)?;
    let (cat_id, cat_snapshot) =
        resolve_category_snapshot(input.category_id.as_deref(), &snapshot.categories)?;

    let mut seen_budgets = HashSet::with_capacity(input.budget_ids.len());
    let mut target_budgets = Vec::with_capacity(input.budget_ids.len());
    for budget_id in &input.budget_ids {
        if !seen_budgets.insert(budget_id.as_str()) {
            return Err(CoreError::validation(
                codes::DUPLICATE_BUDGET_LINK,
                format!("duplicate budget link '{budget_id}' in expense"),
            ));
        }
        let budget = snapshot
            .budgets
            .iter()
            .find(|b| &b.id == budget_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::BUDGET_NOT_FOUND,
                    format!("budget '{budget_id}' not found"),
                )
            })?;
        if budget.status == BudgetStatus::Deleted {
            return Err(CoreError::validation(
                codes::BUDGET_DELETED,
                format!("budget '{budget_id}' is deleted"),
            ));
        }
        if is_budget_effectively_archived(budget, today)
            && !budget.range.contains(input.timestamps.accounting_date)
        {
            return Err(CoreError::validation(
                codes::BUDGET_ARCHIVED_OUT_OF_RANGE,
                format!(
                    "archived budget '{}' ({}~{}) does not cover expense date {}",
                    budget.name,
                    budget.range.start(),
                    budget.range.end_inclusive(),
                    input.timestamps.accounting_date
                ),
            ));
        }
        target_budgets.push(budget);
    }

    let fingerprint = if replacements_by_pool.is_empty() {
        fingerprint_record_expense(input)
    } else {
        fingerprint_retroactive_expense(&RetroactiveExpenseInput {
            expense: input.clone(),
            replacement_selections: replacements_by_pool.clone(),
        })
    };
    let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

    plan.transactions_to_add.push(Transaction {
        id: input.transaction_id.clone(),
        kind: TransactionKind::Expense,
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
    let mut working_snap = snapshot.clone();
    let mut used_replacement_pools: HashSet<String> = HashSet::new();

    for budget in target_budgets {
        plan.expense_budget_links_to_add.push(ExpenseBudgetLink {
            expense_id: input.transaction_id.clone(),
            budget_id: budget.id.clone(),
            deducted_amount: input.amount,
        });

        // If archived & settled, claw back up to carried_s before debiting.
        if let Some(carried_s) = current_settlement_carried(&working_snap, budget) {
            let bal_before_tx = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
            let bal_after_tx = bal_before_tx.checked_sub(input.amount)?;
            let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
            if sd.delta.is_negative() {
                let need = sd.delta.checked_neg()?;
                used_replacement_pools.insert(budget.pool_id.clone());
                let sels = replacements_by_pool
                    .get(&budget.pool_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                apply_settlement_clawback_leg(
                    snapshot,
                    &mut working_snap,
                    &mut plan,
                    budget,
                    need,
                    sd.target_t,
                    sd.target_t,
                    sels,
                    &input.operation_id,
                    input.timestamps.recorded_at,
                    &mut next_lot_order,
                    &mut seq,
                )?;
                seq += 1;
            }
        }

        let balance_before = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
        let balance_after = balance_before.checked_sub(input.amount)?;
        let neg_amount = input.amount.checked_neg()?;
        plan.postings_to_add.push(Posting {
            id: format!("{}:post:{seq}", input.operation_id),
            operation_id: input.operation_id.clone(),
            pool_id: budget.pool_id.clone(),
            delta: neg_amount,
            transaction_id: Some(input.transaction_id.clone()),
            created_at: input.timestamps.recorded_at,
        });
        debit_pool_fifo_then_deficit(
            snapshot,
            &mut plan,
            &budget.pool_id,
            input.amount,
            &input.operation_id,
            input.timestamps.recorded_at,
            &mut seq,
        )?;
        sync_working_snapshot(&mut working_snap, snapshot, &plan)?;

        if balance_after.is_negative() {
            plan.requires_confirmation = true;
            plan.warnings
                .push(PlanWarning::BudgetOverdraft(BudgetOverdraftWarning {
                    budget_id: budget.id.clone(),
                    budget_name: budget.name.clone(),
                    balance_before,
                    deducted_amount: input.amount,
                    balance_after,
                    overdraft_amount: balance_after.checked_neg()?,
                }));
        }
        seq += 1;
    }

    reject_unused_replacement_selections(replacements_by_pool, &used_replacement_pools)?;
    Ok(plan)
}

/// If an already-settled archived budget has positive pool balance after a credit/release/edit,
/// transfer the surplus `Delta > 0` into `savings_pool_id` and update its settlement row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reconcile_archived_budget_positive_delta(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    budget: &Budget,
    operation_id: &str,
    recorded_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let Some(carried_s) = effective_settlement_carried(snapshot, plan, budget) else {
        return Ok(());
    };
    let bal = effective_pool_balance(snapshot, plan, &budget.pool_id)?;
    let sd = compute_settlement_delta(bal, carried_s)?;
    if !sd.delta.is_positive() {
        return Ok(());
    }
    let carry = sd.delta;
    let available = effective_available_lots_for_pool(snapshot, plan, &budget.pool_id)?;
    let avail_total = available
        .iter()
        .try_fold(Money::ZERO, |acc, (_, rem)| acc.checked_add(*rem))?;
    if avail_total < carry {
        return Err(CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            format!(
                "archived budget '{}' positive delta {} exceeds available lots {}",
                budget.id, carry, avail_total
            ),
        ));
    }

    plan.postings_to_add.push(Posting {
        id: format!("{operation_id}:post:{seq}:sout"),
        operation_id: operation_id.to_owned(),
        pool_id: budget.pool_id.clone(),
        delta: carry.checked_neg()?,
        transaction_id: None,
        created_at: recorded_at,
    });
    plan.postings_to_add.push(Posting {
        id: format!("{operation_id}:post:{seq}:sin"),
        operation_id: operation_id.to_owned(),
        pool_id: snapshot.savings_pool_id.clone(),
        delta: carry,
        transaction_id: None,
        created_at: recorded_at,
    });

    let mut remaining = carry;
    for (src_lot_id, lot_rem) in available {
        if !remaining.is_positive() {
            break;
        }
        let take = if remaining <= lot_rem {
            remaining
        } else {
            lot_rem
        };
        transfer_lot_leg(
            snapshot,
            plan,
            &src_lot_id,
            &budget.pool_id,
            &snapshot.savings_pool_id,
            take,
            operation_id,
            recorded_at,
            next_lot_order,
            seq,
        )?;
        remaining = remaining.checked_sub(take)?;
        *seq += 1;
    }

    upsert_settlement_in_plan(
        snapshot,
        plan,
        budget,
        sd.target_t,
        sd.target_t,
        operation_id,
        recorded_at,
    );
    push_settlement_link_once(
        plan,
        operation_id,
        &budget.id,
        budget.lifecycle_generation,
        SettlementDirection::Outflow,
    );
    Ok(())
}

impl ImpactPlanner {
    pub fn plan_record_expense_retroactive(
        snapshot: &LedgerSnapshot,
        input: &RetroactiveExpenseInput,
    ) -> Result<ChangePlan, CoreError> {
        plan_record_expense_with_recovery(snapshot, &input.expense, &input.replacement_selections)
    }

    pub fn preview_record_expense_retroactive(
        snapshot: &LedgerSnapshot,
        input: &RecordExpenseInput,
    ) -> Result<ImpactPreview, CoreError> {
        input.amount.require_business_positive()?;
        validate_not_future_date(
            input.timestamps.accounting_date,
            input.timestamps.recorded_at,
        )?;
        let today = LedgerDate::from_unix_timestamp_shanghai(input.timestamps.recorded_at)?;
        let mut preview = ImpactPreview::empty();
        let mut seen = HashSet::new();

        for budget_id in &input.budget_ids {
            if !seen.insert(budget_id.as_str()) {
                return Ok(ImpactPreview::blocked(format!(
                    "duplicate budget link '{budget_id}'"
                )));
            }
            let Some(budget) = snapshot.budgets.iter().find(|b| &b.id == budget_id) else {
                return Ok(ImpactPreview::blocked(format!(
                    "budget '{budget_id}' not found"
                )));
            };
            if budget.status == BudgetStatus::Deleted {
                return Ok(ImpactPreview::blocked(format!(
                    "budget '{budget_id}' is deleted"
                )));
            }
            if is_budget_effectively_archived(budget, today)
                && !budget.range.contains(input.timestamps.accounting_date)
            {
                return Err(CoreError::validation(
                    codes::BUDGET_ARCHIVED_OUT_OF_RANGE,
                    format!(
                        "archived budget '{}' does not cover date {}",
                        budget.name, input.timestamps.accounting_date
                    ),
                ));
            }
            let empty_plan = ChangePlan::empty("", snapshot.revision, "");
            let bal_before = effective_pool_balance(snapshot, &empty_plan, &budget.pool_id)?;
            let bal_after_tx = bal_before.checked_sub(input.amount)?;
            let mut effective_after = bal_after_tx;

            if let Some(carried_s) = current_settlement_carried(snapshot, budget) {
                let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
                if sd.delta.is_negative() {
                    let need = sd.delta.checked_neg()?;
                    let analysis = ProvenanceResolver::analyze_recovery(
                        snapshot,
                        &RecoveryRequest {
                            target_pool_id: budget.pool_id.clone(),
                            scope: RecoveryScope::BudgetSettlement {
                                budget_id: budget.id.clone(),
                                lifecycle_generation: budget.lifecycle_generation,
                            },
                            requested_amount: Some(need),
                        },
                    )?;
                    if !analysis.is_feasible {
                        preview.is_feasible = false;
                        preview.blocking_reason = Some(format!(
                            "可用或可追回资金不足，无法从已归档预算「{}」结转中追回 {}",
                            budget.name, need
                        ));
                    } else if analysis.requires_replacement_selection {
                        preview.requires_replacement_selection = true;
                    }
                    preview.recovery_analyses.push(analysis);
                    effective_after = bal_after_tx.checked_add(need)?;
                }
            }

            if effective_after.is_negative() {
                preview.overdraft_warnings.push(BudgetOverdraftWarning {
                    budget_id: budget.id.clone(),
                    budget_name: budget.name.clone(),
                    balance_before: bal_before,
                    deducted_amount: input.amount,
                    balance_after: effective_after,
                    overdraft_amount: effective_after.checked_neg()?,
                });
            }
        }
        Ok(preview)
    }

    /// Archive an expired budget using exact `R/T/S/Delta` settlement and idempotent generation tracking.
    pub fn plan_archive_budget(
        snapshot: &LedgerSnapshot,
        input: &ArchiveBudgetInput,
    ) -> Result<ChangePlan, CoreError> {
        let budget = find_active_or_archived_budget(snapshot, &input.budget_id)?;
        if input.today <= budget.range.end_inclusive() {
            return Err(CoreError::validation(
                codes::BUDGET_NOT_ARCHIVED,
                format!(
                    "budget '{}' ending {} has not expired as of {}",
                    budget.id,
                    budget.range.end_inclusive(),
                    input.today
                ),
            ));
        }

        let existing_settlement = snapshot.budget_settlements.iter().find(|s| {
            s.budget_id == budget.id && s.lifecycle_generation == budget.lifecycle_generation
        });
        let carried_s = existing_settlement.map_or(Money::ZERO, |s| s.carried_amount);
        let empty_plan = ChangePlan::empty("", snapshot.revision, "");
        let pool_balance = effective_pool_balance(snapshot, &empty_plan, &budget.pool_id)?;
        let sd = compute_settlement_delta(pool_balance, carried_s)?;

        if existing_settlement.is_some()
            && sd.delta.is_zero()
            && budget.status == BudgetStatus::Archived
        {
            return Err(CoreError::validation(
                codes::SETTLEMENT_CONFLICT,
                format!(
                    "budget '{}' generation {} is already settled with zero delta",
                    budget.id, budget.lifecycle_generation
                ),
            ));
        }

        let fingerprint = fingerprint_archive_budget(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        let mut updated_budget = budget.clone();
        updated_budget.status = BudgetStatus::Archived;
        plan.budgets_to_upsert.push(updated_budget);

        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;

        if sd.delta.is_positive() {
            let carry = sd.delta;
            let available = effective_available_lots_for_pool(snapshot, &plan, &budget.pool_id)?;
            let avail_total = available
                .iter()
                .try_fold(Money::ZERO, |acc, (_, rem)| acc.checked_add(*rem))?;
            if avail_total < carry {
                return Err(CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "budget '{}' carry {} exceeds available lots {}",
                        budget.id, carry, avail_total
                    ),
                ));
            }
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:out", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: budget.pool_id.clone(),
                delta: carry.checked_neg()?,
                transaction_id: None,
                created_at: input.recorded_at,
            });
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:in", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: snapshot.savings_pool_id.clone(),
                delta: carry,
                transaction_id: None,
                created_at: input.recorded_at,
            });
            let mut rem = carry;
            for (lot_id, lot_rem) in available {
                if !rem.is_positive() {
                    break;
                }
                let take = if rem <= lot_rem { rem } else { lot_rem };
                transfer_lot_leg(
                    snapshot,
                    &mut plan,
                    &lot_id,
                    &budget.pool_id,
                    &snapshot.savings_pool_id,
                    take,
                    &input.operation_id,
                    input.recorded_at,
                    &mut next_lot_order,
                    &mut seq,
                )?;
                rem = rem.checked_sub(take)?;
                seq += 1;
            }
            push_settlement_link_once(
                &mut plan,
                &input.operation_id,
                &budget.id,
                budget.lifecycle_generation,
                SettlementDirection::Outflow,
            );
        } else if sd.delta.is_negative() {
            return Err(CoreError::coded(
                ErrorCode::InsufficientRecoverableFunds,
                format!(
                    "budget '{}' has negative settlement delta {}; use retroactive recovery flow",
                    budget.id, sd.delta
                ),
            ));
        }

        upsert_settlement_in_plan(
            snapshot,
            &mut plan,
            budget,
            sd.target_t,
            sd.target_t,
            &input.operation_id,
            input.recorded_at,
        );
        Ok(plan)
    }

    pub fn preview_extend_budget(
        snapshot: &LedgerSnapshot,
        budget_id: &str,
        new_end_date: LedgerDate,
        today: LedgerDate,
    ) -> Result<ImpactPreview, CoreError> {
        let budget = find_active_or_archived_budget(snapshot, budget_id)?;
        if new_end_date <= budget.range.end_inclusive() {
            return Err(CoreError::validation(
                codes::INVALID_EXTENSION_DATE,
                format!(
                    "new_end_date {} must be later than current end_date {}",
                    new_end_date,
                    budget.range.end_inclusive()
                ),
            ));
        }
        let settled_carried = current_settlement_carried(snapshot, budget).unwrap_or(Money::ZERO);
        let is_reextend = is_budget_effectively_archived(budget, today)
            || current_settlement_carried(snapshot, budget).is_some();
        if is_reextend && new_end_date < today {
            return Err(CoreError::validation(
                codes::INVALID_EXTENSION_DATE,
                format!("re-extending archived budget requires new_end_date >= today ({today})"),
            ));
        }

        let mut preview = ImpactPreview::empty();
        if is_reextend && settled_carried.is_positive() {
            let analysis = ProvenanceResolver::analyze_recovery(
                snapshot,
                &RecoveryRequest {
                    target_pool_id: budget.pool_id.clone(),
                    scope: RecoveryScope::BudgetSettlement {
                        budget_id: budget.id.clone(),
                        lifecycle_generation: budget.lifecycle_generation,
                    },
                    requested_amount: Some(settled_carried),
                },
            )?;
            if !analysis.is_feasible {
                preview.is_feasible = false;
                preview.blocking_reason = Some(format!(
                    "可追回资金不足，无法从储蓄/来源链追回 {}",
                    settled_carried
                ));
            } else if analysis.requires_replacement_selection {
                preview.requires_replacement_selection = true;
            }
            preview.recovery_analyses.push(analysis);
        }
        Ok(preview)
    }

    pub fn plan_extend_budget(
        snapshot: &LedgerSnapshot,
        input: &ExtendBudgetInput,
    ) -> Result<ChangePlan, CoreError> {
        let budget = find_active_or_archived_budget(snapshot, &input.budget_id)?;
        if input.new_end_date <= budget.range.end_inclusive() {
            return Err(CoreError::validation(
                codes::INVALID_EXTENSION_DATE,
                format!(
                    "new_end_date {} must be later than current end_date {}",
                    input.new_end_date,
                    budget.range.end_inclusive()
                ),
            ));
        }

        let existing_settlement = snapshot.budget_settlements.iter().find(|s| {
            s.budget_id == budget.id && s.lifecycle_generation == budget.lifecycle_generation
        });
        let is_reextend =
            is_budget_effectively_archived(budget, input.today) || existing_settlement.is_some();
        if is_reextend && input.new_end_date < input.today {
            return Err(CoreError::validation(
                codes::INVALID_EXTENSION_DATE,
                format!(
                    "re-extending archived budget requires new_end_date >= today ({})",
                    input.today
                ),
            ));
        }
        let carried_s = existing_settlement.map_or(Money::ZERO, |s| s.carried_amount);

        let fingerprint = fingerprint_extend_budget(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;

        if is_reextend && carried_s.is_positive() {
            let historical_target = existing_settlement.map_or(Money::ZERO, |s| s.target_amount);
            let mut working_snap = snapshot.clone();
            apply_settlement_clawback_leg(
                snapshot,
                &mut working_snap,
                &mut plan,
                budget,
                carried_s,
                historical_target,
                Money::ZERO,
                &input.replacement_selections,
                &input.operation_id,
                input.recorded_at,
                &mut next_lot_order,
                &mut seq,
            )?;
        } else if !input.replacement_selections.is_empty() {
            return Err(CoreError::validation(
                codes::INVALID_REPLACEMENT_SELECTION,
                "replacement selections must be empty when no funds need to be reclaimed",
            ));
        }

        let new_range = DateRange::new(budget.range.start(), input.new_end_date)?;
        let next_gen = if is_reextend && existing_settlement.is_some() {
            budget.lifecycle_generation.checked_add(1).ok_or_else(|| {
                CoreError::coded(ErrorCode::AmountOverflow, "lifecycle_generation overflow")
            })?
        } else {
            budget.lifecycle_generation
        };
        let updated_budget = Budget {
            id: budget.id.clone(),
            pool_id: budget.pool_id.clone(),
            name: budget.name.clone(),
            amount: budget.amount,
            range: new_range,
            status: derive_budget_status(new_range, input.today, false),
            lifecycle_generation: next_gen,
        };
        plan.budgets_to_upsert.push(updated_budget);
        plan.budget_changes_to_add.push(BudgetChange {
            id: format!("{}:chg:1", input.operation_id),
            budget_id: budget.id.clone(),
            operation_id: input.operation_id.clone(),
            old_name: budget.name.clone(),
            new_name: budget.name.clone(),
            old_amount: budget.amount,
            new_amount: budget.amount,
            old_range: budget.range,
            new_range,
            changed_at: input.recorded_at,
        });
        Ok(plan)
    }

    /// Manually attach explicitly selected missed-period expenses into a non-archived budget.
    pub fn plan_attach_expenses_to_budget(
        snapshot: &LedgerSnapshot,
        input: &AttachExpensesToBudgetInput,
    ) -> Result<ChangePlan, CoreError> {
        if input.expense_ids.is_empty() {
            return Err(CoreError::validation(
                codes::INVALID_AMOUNT,
                "expense_ids must not be empty",
            ));
        }
        let budget = find_active_or_archived_budget(snapshot, &input.budget_id)?;
        if is_budget_effectively_archived(budget, input.today)
            || current_settlement_carried(snapshot, budget).is_some()
        {
            return Err(CoreError::validation(
                codes::BUDGET_ARCHIVED,
                format!("cannot attach expenses to archived budget '{}'", budget.id),
            ));
        }

        let mut seen = HashSet::with_capacity(input.expense_ids.len());
        let mut sorted_ids = input.expense_ids.clone();
        sorted_ids.sort();
        let fingerprint = fingerprint_attach_expenses(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        let mut seq: usize = 1;
        let mut total_net_debit = Money::ZERO;
        let empty_plan = ChangePlan::empty("", snapshot.revision, "");
        let balance_before = effective_pool_balance(snapshot, &empty_plan, &budget.pool_id)?;

        for expense_id in &sorted_ids {
            if !seen.insert(expense_id.as_str()) {
                return Err(CoreError::validation(
                    codes::DUPLICATE_ID,
                    format!("duplicate expense id '{expense_id}'"),
                ));
            }
            let expense = snapshot
                .transactions
                .iter()
                .find(|tx| tx.id == *expense_id)
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::EXPENSE_NOT_FOUND,
                        format!("expense '{expense_id}' not found"),
                    )
                })?;
            if expense.deleted_at.is_some() {
                return Err(CoreError::validation(
                    codes::TRANSACTION_DELETED,
                    format!("expense '{expense_id}' is deleted"),
                ));
            }
            if expense.kind != TransactionKind::Expense {
                return Err(CoreError::validation(
                    codes::ORIGINAL_NOT_EXPENSE,
                    format!("transaction '{expense_id}' is not an expense"),
                ));
            }
            if !budget.range.contains(expense.accounting_date) {
                return Err(CoreError::validation(
                    codes::INVALID_DATE_RANGE,
                    format!(
                        "expense '{expense_id}' date {} is outside budget '{}' range {}~{}",
                        expense.accounting_date,
                        budget.name,
                        budget.range.start(),
                        budget.range.end_inclusive()
                    ),
                ));
            }
            if snapshot
                .expense_budget_links
                .iter()
                .any(|l| l.expense_id == expense.id && l.budget_id == budget.id)
            {
                return Err(CoreError::validation(
                    codes::EXPENSE_ALREADY_LINKED,
                    format!(
                        "expense '{expense_id}' is already linked to budget '{}'",
                        budget.id
                    ),
                ));
            }

            plan.expense_budget_links_to_add.push(ExpenseBudgetLink {
                expense_id: expense.id.clone(),
                budget_id: budget.id.clone(),
                deducted_amount: expense.amount,
            });
            plan.postings_to_add.push(Posting {
                id: format!("{}:post:{seq}:exp", input.operation_id),
                operation_id: input.operation_id.clone(),
                pool_id: budget.pool_id.clone(),
                delta: expense.amount.checked_neg()?,
                transaction_id: Some(expense.id.clone()),
                created_at: input.recorded_at,
            });

            let mut refunds_sum = Money::ZERO;
            for (r_idx, rf) in (1usize..).zip(snapshot.transactions.iter().filter(|tx| {
                tx.deleted_at.is_none()
                    && tx.kind == TransactionKind::Refund
                    && tx.original_expense_id.as_deref() == Some(expense.id.as_str())
            })) {
                plan.postings_to_add.push(Posting {
                    id: format!("{}:post:{seq}:rf:{r_idx}", input.operation_id),
                    operation_id: input.operation_id.clone(),
                    pool_id: budget.pool_id.clone(),
                    delta: rf.amount,
                    transaction_id: Some(rf.id.clone()),
                    created_at: input.recorded_at,
                });
                refunds_sum = refunds_sum.checked_add(rf.amount)?;
            }

            let net_debit = expense.amount.checked_sub(refunds_sum)?;
            if net_debit.is_positive() {
                debit_pool_fifo_then_deficit(
                    snapshot,
                    &mut plan,
                    &budget.pool_id,
                    net_debit,
                    &input.operation_id,
                    input.recorded_at,
                    &mut seq,
                )?;
                total_net_debit = total_net_debit.checked_add(net_debit)?;
            }
            seq += 1;
        }

        let balance_after = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
        if balance_after.is_negative() && total_net_debit.is_positive() {
            plan.requires_confirmation = true;
            plan.warnings
                .push(PlanWarning::BudgetOverdraft(BudgetOverdraftWarning {
                    budget_id: budget.id.clone(),
                    budget_name: budget.name.clone(),
                    balance_before,
                    deducted_amount: total_net_debit,
                    balance_after,
                    overdraft_amount: balance_after.checked_neg()?,
                }));
        }
        Ok(plan)
    }

    pub fn plan_update_transaction(
        snapshot: &LedgerSnapshot,
        input: &UpdateTransactionInput,
    ) -> Result<ChangePlan, CoreError> {
        let tx = snapshot
            .transactions
            .iter()
            .find(|t| t.id == input.transaction_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRANSACTION_NOT_FOUND,
                    format!("transaction '{}' not found", input.transaction_id),
                )
            })?;
        if tx.deleted_at.is_some() {
            return Err(CoreError::validation(
                codes::TRANSACTION_DELETED,
                format!("transaction '{}' is deleted", input.transaction_id),
            ));
        }

        let fingerprint = fingerprint_update_transaction(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        let mut working_snap = snapshot.clone();
        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        let mut used_replacement_pools: HashSet<String> = HashSet::new();
        let today = LedgerDate::from_unix_timestamp_shanghai(input.recorded_at)?;

        match (&tx.kind, &input.payload) {
            (
                TransactionKind::Expense,
                UpdateTransactionPayload::Expense {
                    amount,
                    timestamps,
                    category_id,
                    budget_ids,
                    note,
                },
            ) => {
                amount.require_business_positive()?;
                validate_not_future_date(timestamps.accounting_date, input.recorded_at)?;

                let active_refunds: Vec<&Transaction> = snapshot
                    .transactions
                    .iter()
                    .filter(|r| {
                        r.deleted_at.is_none()
                            && r.kind == TransactionKind::Refund
                            && r.original_expense_id.as_deref() == Some(tx.id.as_str())
                    })
                    .collect();
                let mut total_refunded = Money::ZERO;
                for rf in &active_refunds {
                    total_refunded = total_refunded.checked_add(rf.amount)?;
                    if rf.accounting_date < timestamps.accounting_date {
                        return Err(CoreError::validation(
                            codes::INVALID_DATE,
                            format!(
                                "cannot move expense date {} after existing refund date {}",
                                timestamps.accounting_date, rf.accounting_date
                            ),
                        ));
                    }
                }
                if *amount < total_refunded {
                    return Err(CoreError::coded(
                        ErrorCode::RefundExceedsExpense,
                        format!(
                            "updated expense amount {} is smaller than already refunded {}",
                            amount, total_refunded
                        ),
                    ));
                }

                let (cat_id, cat_snapshot) = if *category_id == tx.category_id {
                    (tx.category_id.clone(), tx.category_name_snapshot.clone())
                } else {
                    resolve_category_snapshot(category_id.as_deref(), &snapshot.categories)?
                };

                let mut old_budget_ids: Vec<String> = snapshot
                    .expense_budget_links
                    .iter()
                    .filter(|l| l.expense_id == tx.id)
                    .map(|l| l.budget_id.clone())
                    .collect();
                old_budget_ids.sort();

                let old_set: HashSet<&str> = old_budget_ids.iter().map(String::as_str).collect();

                let mut seen_new = HashSet::with_capacity(budget_ids.len());
                let mut new_budget_ids: Vec<String> = Vec::with_capacity(budget_ids.len());
                for bid in budget_ids {
                    if !seen_new.insert(bid.as_str()) {
                        return Err(CoreError::validation(
                            codes::DUPLICATE_BUDGET_LINK,
                            format!("duplicate budget link '{bid}'"),
                        ));
                    }
                    let budget =
                        snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == *bid)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{bid}' not found"),
                                )
                            })?;
                    if budget.status == BudgetStatus::Deleted {
                        // R10: Allow keeping an already-linked deleted/purged budget so users can edit notes/amount
                        // without being blocked, while still forbidding adding new links to deleted budgets.
                        if !old_set.contains(bid.as_str()) {
                            return Err(CoreError::validation(
                                codes::BUDGET_DELETED,
                                format!("budget '{bid}' is deleted"),
                            ));
                        }
                    } else if is_budget_effectively_archived(budget, today)
                        && !budget.range.contains(timestamps.accounting_date)
                        && !(old_set.contains(bid.as_str())
                            && timestamps.accounting_date == tx.accounting_date)
                    {
                        return Err(CoreError::validation(
                            codes::BUDGET_ARCHIVED_OUT_OF_RANGE,
                            format!(
                                "archived budget '{}' does not cover date {}",
                                budget.name, timestamps.accounting_date
                            ),
                        ));
                    }
                    new_budget_ids.push(bid.clone());
                }
                new_budget_ids.sort();

                let new_set: HashSet<&str> = new_budget_ids.iter().map(String::as_str).collect();

                plan.transactions_to_update.push(Transaction {
                    id: tx.id.clone(),
                    kind: TransactionKind::Expense,
                    amount: *amount,
                    occurred_at: if timestamps.accounting_date == tx.accounting_date {
                        tx.occurred_at
                    } else {
                        timestamps.occurred_at
                    },
                    accounting_date: timestamps.accounting_date,
                    recorded_at: tx.recorded_at,
                    category_id: cat_id,
                    category_name_snapshot: cat_snapshot,
                    original_expense_id: None,
                    note: note.clone(),
                    deleted_at: None,
                });

                let mut all_bids: Vec<&str> = old_set.union(&new_set).copied().collect();
                all_bids.sort_unstable();

                for bid in all_bids {
                    let budget =
                        snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == bid)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{bid}' not found"),
                                )
                            })?;
                    let was_linked = old_set.contains(bid);
                    let now_linked = new_set.contains(bid);

                    let net_pool_delta: Money = match (was_linked, now_linked) {
                        (true, false) => {
                            // Remove link: reverse expense (+old) and active refunds (-sum_refunds)
                            plan.expense_budget_links_to_delete
                                .push((tx.id.clone(), budget.id.clone()));
                            plan.postings_to_add.push(Posting {
                                id: format!("{}:post:{seq}:rm", input.operation_id),
                                operation_id: input.operation_id.clone(),
                                pool_id: budget.pool_id.clone(),
                                delta: tx.amount,
                                transaction_id: Some(tx.id.clone()),
                                created_at: input.recorded_at,
                            });
                            for (r_idx, rf) in (1usize..).zip(&active_refunds) {
                                plan.postings_to_add.push(Posting {
                                    id: format!("{}:post:{seq}:rmrf:{r_idx}", input.operation_id),
                                    operation_id: input.operation_id.clone(),
                                    pool_id: budget.pool_id.clone(),
                                    delta: rf.amount.checked_neg()?,
                                    transaction_id: Some(rf.id.clone()),
                                    created_at: input.recorded_at,
                                });
                            }
                            tx.amount.checked_sub(total_refunded)?
                        }
                        (false, true) => {
                            // Add link: apply expense (-new) and active refunds (+sum_refunds)
                            plan.expense_budget_links_to_add.push(ExpenseBudgetLink {
                                expense_id: tx.id.clone(),
                                budget_id: budget.id.clone(),
                                deducted_amount: *amount,
                            });
                            plan.postings_to_add.push(Posting {
                                id: format!("{}:post:{seq}:add", input.operation_id),
                                operation_id: input.operation_id.clone(),
                                pool_id: budget.pool_id.clone(),
                                delta: amount.checked_neg()?,
                                transaction_id: Some(tx.id.clone()),
                                created_at: input.recorded_at,
                            });
                            for (r_idx, rf) in (1usize..).zip(&active_refunds) {
                                plan.postings_to_add.push(Posting {
                                    id: format!("{}:post:{seq}:addrf:{r_idx}", input.operation_id),
                                    operation_id: input.operation_id.clone(),
                                    pool_id: budget.pool_id.clone(),
                                    delta: rf.amount,
                                    transaction_id: Some(rf.id.clone()),
                                    created_at: input.recorded_at,
                                });
                            }
                            total_refunded.checked_sub(*amount)?
                        }
                        (true, true) => {
                            let amt_diff = amount.checked_sub(tx.amount)?;
                            if !amt_diff.is_zero() {
                                plan.expense_budget_links_to_update.push(ExpenseBudgetLink {
                                    expense_id: tx.id.clone(),
                                    budget_id: budget.id.clone(),
                                    deducted_amount: *amount,
                                });
                                plan.postings_to_add.push(Posting {
                                    id: format!("{}:post:{seq}:upd", input.operation_id),
                                    operation_id: input.operation_id.clone(),
                                    pool_id: budget.pool_id.clone(),
                                    delta: amt_diff.checked_neg()?,
                                    transaction_id: Some(tx.id.clone()),
                                    created_at: input.recorded_at,
                                });
                            }
                            amt_diff.checked_neg()?
                        }
                        (false, false) => unreachable!(),
                    };

                    if net_pool_delta.is_positive() {
                        let op_ids = collect_expense_debit_ops(snapshot, &tx.id, &budget.pool_id);
                        refund_pool_exact_release(
                            snapshot,
                            &mut plan,
                            &budget.pool_id,
                            &op_ids,
                            net_pool_delta,
                            &input.operation_id,
                            input.recorded_at,
                            &mut next_lot_order,
                            &mut seq,
                        )?;
                        reconcile_archived_budget_positive_delta(
                            snapshot,
                            &mut plan,
                            budget,
                            &input.operation_id,
                            input.recorded_at,
                            &mut next_lot_order,
                            &mut seq,
                        )?;
                    } else if net_pool_delta.is_negative() {
                        let debit = net_pool_delta.checked_neg()?;
                        let bal_before = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                        // Note: posting for this edit is ALREADY in `plan.postings_to_add`, so bal_before == bal_after_tx!
                        let bal_after_tx = bal_before;
                        let bal_orig = bal_after_tx.checked_add(debit)?;
                        if let Some(carried_s) = current_settlement_carried(&working_snap, budget) {
                            let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
                            if sd.delta.is_negative() {
                                let need = sd.delta.checked_neg()?;
                                used_replacement_pools.insert(budget.pool_id.clone());
                                let sels = input
                                    .replacement_selections
                                    .get(&budget.pool_id)
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[]);
                                apply_settlement_clawback_leg(
                                    snapshot,
                                    &mut working_snap,
                                    &mut plan,
                                    budget,
                                    need,
                                    sd.target_t,
                                    sd.target_t,
                                    sels,
                                    &input.operation_id,
                                    input.recorded_at,
                                    &mut next_lot_order,
                                    &mut seq,
                                )?;
                            }
                        }
                        debit_pool_fifo_then_deficit(
                            snapshot,
                            &mut plan,
                            &budget.pool_id,
                            debit,
                            &input.operation_id,
                            input.recorded_at,
                            &mut seq,
                        )?;
                        let bal_after = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                        if bal_after.is_negative() {
                            plan.requires_confirmation = true;
                            plan.warnings.push(PlanWarning::BudgetOverdraft(
                                BudgetOverdraftWarning {
                                    budget_id: budget.id.clone(),
                                    budget_name: budget.name.clone(),
                                    balance_before: bal_orig,
                                    deducted_amount: debit,
                                    balance_after: bal_after,
                                    overdraft_amount: bal_after.checked_neg()?,
                                },
                            ));
                        }
                    }
                    sync_working_snapshot(&mut working_snap, snapshot, &plan)?;
                    seq += 1;
                }
            }
            (
                TransactionKind::Income,
                UpdateTransactionPayload::Income {
                    amount,
                    timestamps,
                    category_id,
                    allocations,
                    note,
                },
            ) => {
                amount.require_business_positive()?;
                validate_not_future_date(timestamps.accounting_date, input.recorded_at)?;
                if allocations.is_empty() {
                    return Err(CoreError::validation(
                        codes::EMPTY_ALLOCATIONS,
                        "income must include at least one allocation target",
                    ));
                }
                let mut total_alloc = Money::ZERO;
                let mut new_by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                for alloc in allocations {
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
                    if let Some(bid) = pool.budget_id.as_deref() {
                        let budget =
                            snapshot
                                .budgets
                                .iter()
                                .find(|b| b.id == bid)
                                .ok_or_else(|| {
                                    CoreError::validation(
                                        codes::BUDGET_NOT_FOUND,
                                        format!("budget '{bid}' not found"),
                                    )
                                })?;
                        let old_amt_for_pool = snapshot
                            .income_allocations
                            .iter()
                            .filter(|a| a.income_id == tx.id && a.target_pool_id == pool.id)
                            .try_fold(Money::ZERO, |acc, a| acc.checked_add(a.amount))?;
                        let old_had_pool = old_amt_for_pool.is_positive();
                        if budget.status == BudgetStatus::Deleted {
                            let new_total_for_pool = allocations
                                .iter()
                                .filter(|a| a.target_pool_id == pool.id)
                                .try_fold(Money::ZERO, |acc, a| acc.checked_add(a.amount))?;
                            if !old_had_pool || new_total_for_pool > old_amt_for_pool {
                                return Err(CoreError::validation(
                                    codes::BUDGET_DELETED,
                                    format!("budget '{bid}' is deleted"),
                                ));
                            }
                        } else if !old_had_pool && is_budget_effectively_archived(budget, today) {
                            return Err(CoreError::validation(
                                codes::BUDGET_ARCHIVED,
                                format!("cannot allocate income to archived budget '{bid}'"),
                            ));
                        }
                    }
                    total_alloc = total_alloc.checked_add(alloc.amount)?;
                    let entry = new_by_pool
                        .entry(alloc.target_pool_id.clone())
                        .or_insert(Money::ZERO);
                    *entry = entry.checked_add(alloc.amount)?;
                }
                if total_alloc != *amount {
                    return Err(CoreError::validation(
                        codes::INCOME_ALLOCATION_MISMATCH,
                        format!(
                            "income allocations total {} must equal amount {}",
                            total_alloc, amount
                        ),
                    ));
                }

                let (cat_id, cat_snapshot) = if *category_id == tx.category_id {
                    (tx.category_id.clone(), tx.category_name_snapshot.clone())
                } else {
                    resolve_category_snapshot(category_id.as_deref(), &snapshot.categories)?
                };

                plan.transactions_to_update.push(Transaction {
                    id: tx.id.clone(),
                    kind: TransactionKind::Income,
                    amount: *amount,
                    occurred_at: if timestamps.accounting_date == tx.accounting_date {
                        tx.occurred_at
                    } else {
                        timestamps.occurred_at
                    },
                    accounting_date: timestamps.accounting_date,
                    recorded_at: tx.recorded_at,
                    category_id: cat_id,
                    category_name_snapshot: cat_snapshot,
                    original_expense_id: None,
                    note: note.clone(),
                    deleted_at: None,
                });

                let mut old_by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                for alloc in snapshot
                    .income_allocations
                    .iter()
                    .filter(|a| a.income_id == tx.id)
                {
                    let entry = old_by_pool
                        .entry(alloc.target_pool_id.clone())
                        .or_insert(Money::ZERO);
                    *entry = entry.checked_add(alloc.amount)?;
                }

                plan.income_allocations_to_delete_by_income
                    .push(tx.id.clone());
                for (idx, alloc) in (1usize..).zip(allocations) {
                    plan.income_allocations_to_add.push(IncomeAllocation {
                        id: format!("{}:alloc:{idx}", input.operation_id),
                        income_id: tx.id.clone(),
                        target_pool_id: alloc.target_pool_id.clone(),
                        amount: alloc.amount,
                    });
                }

                let mut all_pools: Vec<PoolId> = old_by_pool
                    .keys()
                    .chain(new_by_pool.keys())
                    .cloned()
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                all_pools.sort();

                for pool_id in all_pools {
                    let old_amt = old_by_pool.get(&pool_id).copied().unwrap_or(Money::ZERO);
                    let new_amt = new_by_pool.get(&pool_id).copied().unwrap_or(Money::ZERO);
                    let diff = new_amt.checked_sub(old_amt)?;
                    if diff.is_zero() {
                        continue;
                    }
                    let pool =
                        snapshot
                            .pools
                            .iter()
                            .find(|p| p.id == pool_id)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::POOL_NOT_FOUND,
                                    format!("pool '{pool_id}' not found"),
                                )
                            })?;
                    plan.postings_to_add.push(Posting {
                        id: format!("{}:post:{seq}", input.operation_id),
                        operation_id: input.operation_id.clone(),
                        pool_id: pool_id.clone(),
                        delta: diff,
                        transaction_id: Some(tx.id.clone()),
                        created_at: input.recorded_at,
                    });

                    if diff.is_positive() {
                        credit_pool_compensate_then_issue(
                            snapshot,
                            &mut plan,
                            &pool_id,
                            diff,
                            &input.operation_id,
                            input.recorded_at,
                            &mut next_lot_order,
                            &mut seq,
                        )?;
                        if let Some(bid) = pool.budget_id.as_deref() {
                            if let Some(budget) = snapshot.budgets.iter().find(|b| b.id == bid) {
                                reconcile_archived_budget_positive_delta(
                                    snapshot,
                                    &mut plan,
                                    budget,
                                    &input.operation_id,
                                    input.recorded_at,
                                    &mut next_lot_order,
                                    &mut seq,
                                )?;
                            }
                        }
                    } else {
                        let withdraw = diff.checked_neg()?;
                        apply_pool_withdrawal_leg(
                            snapshot,
                            &mut working_snap,
                            &mut plan,
                            pool,
                            withdraw,
                            &tx.id,
                            &input.replacement_selections,
                            &mut used_replacement_pools,
                            &input.operation_id,
                            input.recorded_at,
                            &mut next_lot_order,
                            &mut seq,
                        )?;
                    }
                    sync_working_snapshot(&mut working_snap, snapshot, &plan)?;
                    seq += 1;
                }
            }
            (
                TransactionKind::Refund,
                UpdateTransactionPayload::Refund {
                    amount,
                    timestamps,
                    note,
                },
            ) => {
                amount.require_business_positive()?;
                validate_not_future_date(timestamps.accounting_date, input.recorded_at)?;
                let orig_id = tx.original_expense_id.as_deref().ok_or_else(|| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        "refund missing original_expense_id",
                    )
                })?;
                let orig = snapshot
                    .transactions
                    .iter()
                    .find(|t| t.id == orig_id && t.deleted_at.is_none())
                    .ok_or_else(|| {
                        CoreError::validation(
                            codes::EXPENSE_NOT_FOUND,
                            format!("original expense '{orig_id}' not found"),
                        )
                    })?;
                if timestamps.accounting_date < orig.accounting_date {
                    return Err(CoreError::validation(
                        codes::INVALID_DATE,
                        format!(
                            "refund accounting_date {} cannot precede original expense date {}",
                            timestamps.accounting_date, orig.accounting_date
                        ),
                    ));
                }
                let other_refunded = refunded_total_for_expense(orig_id, &snapshot.transactions)?
                    .checked_sub(tx.amount)?;
                validate_refund_amount(orig.amount, other_refunded, *amount)?;

                plan.transactions_to_update.push(Transaction {
                    id: tx.id.clone(),
                    kind: TransactionKind::Refund,
                    amount: *amount,
                    occurred_at: if timestamps.accounting_date == tx.accounting_date {
                        tx.occurred_at
                    } else {
                        timestamps.occurred_at
                    },
                    accounting_date: timestamps.accounting_date,
                    recorded_at: tx.recorded_at,
                    category_id: tx.category_id.clone(),
                    category_name_snapshot: tx.category_name_snapshot.clone(),
                    original_expense_id: Some(orig.id.clone()),
                    note: note.clone(),
                    deleted_at: None,
                });

                let diff = amount.checked_sub(tx.amount)?;
                if !diff.is_zero() {
                    let linked_bids: Vec<&str> = snapshot
                        .expense_budget_links
                        .iter()
                        .filter(|l| l.expense_id == orig.id)
                        .map(|l| l.budget_id.as_str())
                        .collect();
                    for bid in linked_bids {
                        let budget =
                            snapshot
                                .budgets
                                .iter()
                                .find(|b| b.id == bid)
                                .ok_or_else(|| {
                                    CoreError::validation(
                                        codes::BUDGET_NOT_FOUND,
                                        format!("budget '{bid}' not found"),
                                    )
                                })?;
                        plan.postings_to_add.push(Posting {
                            id: format!("{}:post:{seq}", input.operation_id),
                            operation_id: input.operation_id.clone(),
                            pool_id: budget.pool_id.clone(),
                            delta: diff,
                            transaction_id: Some(tx.id.clone()),
                            created_at: input.recorded_at,
                        });
                        if diff.is_positive() {
                            let op_ids =
                                collect_expense_debit_ops(snapshot, &orig.id, &budget.pool_id);
                            refund_pool_exact_release(
                                snapshot,
                                &mut plan,
                                &budget.pool_id,
                                &op_ids,
                                diff,
                                &input.operation_id,
                                input.recorded_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                            reconcile_archived_budget_positive_delta(
                                snapshot,
                                &mut plan,
                                budget,
                                &input.operation_id,
                                input.recorded_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                        } else {
                            let debit = diff.checked_neg()?;
                            let bal_after_tx =
                                effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                            let bal_before = bal_after_tx.checked_add(debit)?;
                            if let Some(carried_s) =
                                current_settlement_carried(&working_snap, budget)
                            {
                                let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
                                if sd.delta.is_negative() {
                                    let need = sd.delta.checked_neg()?;
                                    used_replacement_pools.insert(budget.pool_id.clone());
                                    let sels = input
                                        .replacement_selections
                                        .get(&budget.pool_id)
                                        .map(Vec::as_slice)
                                        .unwrap_or(&[]);
                                    apply_settlement_clawback_leg(
                                        snapshot,
                                        &mut working_snap,
                                        &mut plan,
                                        budget,
                                        need,
                                        sd.target_t,
                                        sd.target_t,
                                        sels,
                                        &input.operation_id,
                                        input.recorded_at,
                                        &mut next_lot_order,
                                        &mut seq,
                                    )?;
                                }
                            }
                            debit_pool_fifo_then_deficit(
                                snapshot,
                                &mut plan,
                                &budget.pool_id,
                                debit,
                                &input.operation_id,
                                input.recorded_at,
                                &mut seq,
                            )?;
                            let bal_after =
                                effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                            if bal_after.is_negative() {
                                plan.requires_confirmation = true;
                                plan.warnings.push(PlanWarning::BudgetOverdraft(
                                    BudgetOverdraftWarning {
                                        budget_id: budget.id.clone(),
                                        budget_name: budget.name.clone(),
                                        balance_before: bal_before,
                                        deducted_amount: debit,
                                        balance_after: bal_after,
                                        overdraft_amount: bal_after.checked_neg()?,
                                    },
                                ));
                            }
                        }
                        sync_working_snapshot(&mut working_snap, snapshot, &plan)?;
                        seq += 1;
                    }
                }
            }
            _ => {
                return Err(CoreError::validation(
                    codes::INVARIANT_VIOLATION,
                    "update transaction payload kind mismatch",
                ));
            }
        }

        reject_unused_replacement_selections(
            &input.replacement_selections,
            &used_replacement_pools,
        )?;
        Ok(plan)
    }

    pub fn plan_soft_delete_transaction(
        snapshot: &LedgerSnapshot,
        input: &SoftDeleteTransactionInput,
    ) -> Result<ChangePlan, CoreError> {
        let tx = snapshot
            .transactions
            .iter()
            .find(|t| t.id == input.transaction_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRANSACTION_NOT_FOUND,
                    format!("transaction '{}' not found", input.transaction_id),
                )
            })?;
        if tx.deleted_at.is_some() {
            return Err(CoreError::validation(
                codes::TRANSACTION_DELETED,
                format!("transaction '{}' is already deleted", input.transaction_id),
            ));
        }

        let purge_after = input
            .deleted_at
            .checked_add(DEFAULT_TRASH_RETENTION_SECONDS)
            .ok_or_else(|| {
                CoreError::coded(ErrorCode::AmountOverflow, "purge_after timestamp overflow")
            })?;
        let fingerprint = fingerprint_soft_delete_tx(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        let mut working_snap = snapshot.clone();
        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        let mut used_replacement_pools: HashSet<String> = HashSet::new();

        match tx.kind {
            TransactionKind::Expense => {
                let mut members = vec![TrashMemberRef {
                    kind: TrashMemberKind::Transaction,
                    id: tx.id.clone(),
                }];
                let mut deleted_exp = tx.clone();
                deleted_exp.deleted_at = Some(input.deleted_at);
                plan.transactions_to_update.push(deleted_exp);

                let active_refunds: Vec<&Transaction> = snapshot
                    .transactions
                    .iter()
                    .filter(|r| {
                        r.deleted_at.is_none()
                            && r.kind == TransactionKind::Refund
                            && r.original_expense_id.as_deref() == Some(tx.id.as_str())
                    })
                    .collect();
                let mut total_refunded = Money::ZERO;
                for rf in &active_refunds {
                    let mut del_rf = (*rf).clone();
                    del_rf.deleted_at = Some(input.deleted_at);
                    plan.transactions_to_update.push(del_rf);
                    members.push(TrashMemberRef {
                        kind: TrashMemberKind::Transaction,
                        id: rf.id.clone(),
                    });
                    total_refunded = total_refunded.checked_add(rf.amount)?;
                }

                plan.trash_groups_to_add.push(TrashGroup {
                    group_id: input.group_id.clone(),
                    members,
                    deleted_at: input.deleted_at,
                    purge_after,
                });

                let net_restore = tx.amount.checked_sub(total_refunded)?;
                let linked_bids: Vec<&str> = snapshot
                    .expense_budget_links
                    .iter()
                    .filter(|l| l.expense_id == tx.id)
                    .map(|l| l.budget_id.as_str())
                    .collect();
                for bid in linked_bids {
                    let budget =
                        snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == bid)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{bid}' not found"),
                                )
                            })?;
                    plan.postings_to_add.push(Posting {
                        id: format!("{}:post:{seq}:exp", input.operation_id),
                        operation_id: input.operation_id.clone(),
                        pool_id: budget.pool_id.clone(),
                        delta: tx.amount,
                        transaction_id: Some(tx.id.clone()),
                        created_at: input.deleted_at,
                    });
                    for (r_idx, rf) in (1usize..).zip(&active_refunds) {
                        plan.postings_to_add.push(Posting {
                            id: format!("{}:post:{seq}:rf:{r_idx}", input.operation_id),
                            operation_id: input.operation_id.clone(),
                            pool_id: budget.pool_id.clone(),
                            delta: rf.amount.checked_neg()?,
                            transaction_id: Some(rf.id.clone()),
                            created_at: input.deleted_at,
                        });
                    }
                    if net_restore.is_positive() {
                        let op_ids = collect_expense_debit_ops(snapshot, &tx.id, &budget.pool_id);
                        refund_pool_exact_release(
                            snapshot,
                            &mut plan,
                            &budget.pool_id,
                            &op_ids,
                            net_restore,
                            &input.operation_id,
                            input.deleted_at,
                            &mut next_lot_order,
                            &mut seq,
                        )?;
                        reconcile_archived_budget_positive_delta(
                            snapshot,
                            &mut plan,
                            budget,
                            &input.operation_id,
                            input.deleted_at,
                            &mut next_lot_order,
                            &mut seq,
                        )?;
                    }
                    seq += 1;
                }
            }
            TransactionKind::Refund => {
                let mut del_rf = tx.clone();
                del_rf.deleted_at = Some(input.deleted_at);
                plan.transactions_to_update.push(del_rf);
                plan.trash_groups_to_add.push(TrashGroup {
                    group_id: input.group_id.clone(),
                    members: vec![TrashMemberRef {
                        kind: TrashMemberKind::Transaction,
                        id: tx.id.clone(),
                    }],
                    deleted_at: input.deleted_at,
                    purge_after,
                });

                let orig_id = tx.original_expense_id.as_deref().ok_or_else(|| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        "refund missing original_expense_id",
                    )
                })?;
                let linked_bids: Vec<&str> = snapshot
                    .expense_budget_links
                    .iter()
                    .filter(|l| l.expense_id == orig_id)
                    .map(|l| l.budget_id.as_str())
                    .collect();
                for bid in linked_bids {
                    let budget =
                        snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == bid)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{bid}' not found"),
                                )
                            })?;
                    let bal_before = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                    let bal_after_tx = bal_before.checked_sub(tx.amount)?;
                    if let Some(carried_s) = current_settlement_carried(&working_snap, budget) {
                        let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
                        if sd.delta.is_negative() {
                            let need = sd.delta.checked_neg()?;
                            used_replacement_pools.insert(budget.pool_id.clone());
                            let sels = input
                                .replacement_selections
                                .get(&budget.pool_id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            apply_settlement_clawback_leg(
                                snapshot,
                                &mut working_snap,
                                &mut plan,
                                budget,
                                need,
                                sd.target_t,
                                sd.target_t,
                                sels,
                                &input.operation_id,
                                input.deleted_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                        }
                    }
                    plan.postings_to_add.push(Posting {
                        id: format!("{}:post:{seq}", input.operation_id),
                        operation_id: input.operation_id.clone(),
                        pool_id: budget.pool_id.clone(),
                        delta: tx.amount.checked_neg()?,
                        transaction_id: Some(tx.id.clone()),
                        created_at: input.deleted_at,
                    });
                    debit_pool_fifo_then_deficit(
                        snapshot,
                        &mut plan,
                        &budget.pool_id,
                        tx.amount,
                        &input.operation_id,
                        input.deleted_at,
                        &mut seq,
                    )?;
                    sync_working_snapshot(&mut working_snap, snapshot, &plan)?;
                    let bal_after = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                    if bal_after.is_negative() {
                        plan.requires_confirmation = true;
                        plan.warnings
                            .push(PlanWarning::BudgetOverdraft(BudgetOverdraftWarning {
                                budget_id: budget.id.clone(),
                                budget_name: budget.name.clone(),
                                balance_before: bal_before,
                                deducted_amount: tx.amount,
                                balance_after: bal_after,
                                overdraft_amount: bal_after.checked_neg()?,
                            }));
                    }
                    seq += 1;
                }
            }
            TransactionKind::Income => {
                let mut del_inc = tx.clone();
                del_inc.deleted_at = Some(input.deleted_at);
                plan.transactions_to_update.push(del_inc);
                plan.trash_groups_to_add.push(TrashGroup {
                    group_id: input.group_id.clone(),
                    members: vec![TrashMemberRef {
                        kind: TrashMemberKind::Transaction,
                        id: tx.id.clone(),
                    }],
                    deleted_at: input.deleted_at,
                    purge_after,
                });

                let mut by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                for alloc in snapshot
                    .income_allocations
                    .iter()
                    .filter(|a| a.income_id == tx.id)
                {
                    let entry = by_pool
                        .entry(alloc.target_pool_id.clone())
                        .or_insert(Money::ZERO);
                    *entry = entry.checked_add(alloc.amount)?;
                }
                for (pool_id, amt) in by_pool {
                    let pool =
                        snapshot
                            .pools
                            .iter()
                            .find(|p| p.id == pool_id)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::POOL_NOT_FOUND,
                                    format!("pool '{pool_id}' not found"),
                                )
                            })?;
                    plan.postings_to_add.push(Posting {
                        id: format!("{}:post:{seq}", input.operation_id),
                        operation_id: input.operation_id.clone(),
                        pool_id: pool_id.clone(),
                        delta: amt.checked_neg()?,
                        transaction_id: Some(tx.id.clone()),
                        created_at: input.deleted_at,
                    });
                    apply_pool_withdrawal_leg(
                        snapshot,
                        &mut working_snap,
                        &mut plan,
                        pool,
                        amt,
                        &tx.id,
                        &input.replacement_selections,
                        &mut used_replacement_pools,
                        &input.operation_id,
                        input.deleted_at,
                        &mut next_lot_order,
                        &mut seq,
                    )?;
                    sync_working_snapshot(&mut working_snap, snapshot, &plan)?;
                    seq += 1;
                }
            }
        }

        reject_unused_replacement_selections(
            &input.replacement_selections,
            &used_replacement_pools,
        )?;
        Ok(plan)
    }

    pub fn preview_soft_delete_budget(
        snapshot: &LedgerSnapshot,
        budget_id: &str,
    ) -> Result<BudgetDeletePreview, CoreError> {
        let budget = find_active_or_archived_budget(snapshot, budget_id)?;
        let (remaining_balance, external_funded_remaining) =
            inspect_budget_pool_funds(snapshot, budget)?;
        let (active_linked_expense_count, trashed_linked_expense_group_count, _) =
            count_budget_dependencies(snapshot, budget);
        Ok(BudgetDeletePreview {
            budget_id: budget.id.clone(),
            budget_name: budget.name.clone(),
            remaining_balance,
            external_funded_remaining,
            active_linked_expense_count,
            trashed_linked_expense_group_count,
            requires_evacuation: remaining_balance.is_positive(),
            savings_pool_id: snapshot.savings_pool_id.clone(),
            unallocated_pool_id: snapshot.unallocated_pool_id.clone(),
        })
    }

    pub fn preview_purge_trash_group(
        snapshot: &LedgerSnapshot,
        group_id: &str,
    ) -> Result<PurgeTrashGroupPreview, CoreError> {
        let group = snapshot
            .trash_groups
            .iter()
            .find(|g| g.group_id == group_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRASH_GROUP_NOT_FOUND,
                    format!("trash group '{group_id}' not found"),
                )
            })?;
        let budget_member = group
            .members
            .iter()
            .find(|m| m.kind == TrashMemberKind::Budget)
            .and_then(|m| snapshot.budgets.iter().find(|b| b.id == m.id));
        if let Some(budget) = budget_member {
            let (remaining_balance, external_funded_remaining) =
                inspect_budget_pool_funds(snapshot, budget)?;
            let (
                active_linked_expense_count,
                trashed_linked_expense_group_count,
                trashed_allocated_income_group_count,
            ) = count_budget_dependencies(snapshot, budget);
            Ok(PurgeTrashGroupPreview {
                group_id: group.group_id.clone(),
                has_budget_member: true,
                budget_id: Some(budget.id.clone()),
                budget_name: Some(budget.name.clone()),
                remaining_balance,
                external_funded_remaining,
                active_linked_expense_count,
                trashed_linked_expense_group_count,
                trashed_allocated_income_group_count,
                requires_evacuation: remaining_balance.is_positive(),
                savings_pool_id: snapshot.savings_pool_id.clone(),
                unallocated_pool_id: snapshot.unallocated_pool_id.clone(),
            })
        } else {
            Ok(PurgeTrashGroupPreview {
                group_id: group.group_id.clone(),
                has_budget_member: false,
                budget_id: None,
                budget_name: None,
                remaining_balance: Money::ZERO,
                external_funded_remaining: Money::ZERO,
                active_linked_expense_count: 0,
                trashed_linked_expense_group_count: 0,
                trashed_allocated_income_group_count: 0,
                requires_evacuation: false,
                savings_pool_id: snapshot.savings_pool_id.clone(),
                unallocated_pool_id: snapshot.unallocated_pool_id.clone(),
            })
        }
    }

    pub fn plan_soft_delete_budget(
        snapshot: &LedgerSnapshot,
        input: &SoftDeleteBudgetInput,
    ) -> Result<ChangePlan, CoreError> {
        let budget = find_active_or_archived_budget(snapshot, &input.budget_id)?;
        let purge_after = input
            .deleted_at
            .checked_add(DEFAULT_TRASH_RETENTION_SECONDS)
            .ok_or_else(|| {
                CoreError::coded(ErrorCode::AmountOverflow, "purge_after timestamp overflow")
            })?;
        let fingerprint = fingerprint_soft_delete_budget(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);

        let empty_plan = ChangePlan::empty("", snapshot.revision, "");
        let pool_balance = effective_pool_balance(snapshot, &empty_plan, &budget.pool_id)?;
        if let Some(ref target_pool_id) = input.evacuate_to_pool_id {
            validate_evacuation_target(snapshot, target_pool_id)?;
        }
        if pool_balance.is_positive() {
            let Some(ref target_pool_id) = input.evacuate_to_pool_id else {
                return Err(CoreError::validation(
                    codes::BUDGET_HAS_POSITIVE_BALANCE,
                    format!(
                        "预算「{}」仍有剩余正余额 {}，请先显式迁出至未分配或储蓄资金池后再删除",
                        budget.name, pool_balance
                    ),
                ));
            };
            let mut next_lot_order = snapshot.next_lot_order();
            let mut seq: usize = 1;
            plan_evacuate_budget_pool(
                snapshot,
                &mut plan,
                budget,
                target_pool_id,
                &input.operation_id,
                input.deleted_at,
                &mut next_lot_order,
                &mut seq,
            )?;
        }

        let mut del_budget = budget.clone();
        del_budget.status = BudgetStatus::Deleted;
        plan.budgets_to_upsert.push(del_budget);
        plan.trash_groups_to_add.push(TrashGroup {
            group_id: input.group_id.clone(),
            members: vec![TrashMemberRef {
                kind: TrashMemberKind::Budget,
                id: budget.id.clone(),
            }],
            deleted_at: input.deleted_at,
            purge_after,
        });
        Ok(plan)
    }

    pub fn plan_restore_trash_group(
        snapshot: &LedgerSnapshot,
        input: &RestoreTrashGroupInput,
    ) -> Result<ChangePlan, CoreError> {
        let group = snapshot
            .trash_groups
            .iter()
            .find(|g| g.group_id == input.group_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRASH_GROUP_NOT_FOUND,
                    format!("trash group '{}' not found", input.group_id),
                )
            })?;

        let fingerprint = fingerprint_restore_trash_group(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        plan.trash_groups_to_delete.push(group.group_id.clone());

        let mut working_snap = snapshot.clone();
        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;
        let mut used_replacement_pools: HashSet<String> = HashSet::new();

        let tx_members: Vec<&Transaction> = group
            .members
            .iter()
            .filter(|m| m.kind == TrashMemberKind::Transaction)
            .filter_map(|m| snapshot.transactions.iter().find(|t| t.id == m.id))
            .collect();
        let budget_members: Vec<&Budget> = group
            .members
            .iter()
            .filter(|m| m.kind == TrashMemberKind::Budget)
            .filter_map(|m| snapshot.budgets.iter().find(|b| b.id == m.id))
            .collect();

        for budget in budget_members {
            let mut restored = budget.clone();
            restored.status = if current_settlement_carried(snapshot, budget).is_some() {
                BudgetStatus::Archived
            } else {
                derive_budget_status(budget.range, input.today, false)
            };
            plan.budgets_to_upsert.push(restored);
        }

        if let Some(exp) = tx_members
            .iter()
            .find(|t| t.kind == TransactionKind::Expense)
        {
            let mut restored_exp = (*exp).clone();
            restored_exp.deleted_at = None;
            plan.transactions_to_update.push(restored_exp);
            let bundled_refunds: Vec<&&Transaction> = tx_members
                .iter()
                .filter(|t| t.kind == TransactionKind::Refund)
                .collect();
            let mut total_refunded = Money::ZERO;
            for rf in &bundled_refunds {
                let mut r = (**rf).clone();
                r.deleted_at = None;
                plan.transactions_to_update.push(r);
                total_refunded = total_refunded.checked_add(rf.amount)?;
            }
            let net_debit = exp.amount.checked_sub(total_refunded)?;
            let linked_bids: Vec<&str> = snapshot
                .expense_budget_links
                .iter()
                .filter(|l| l.expense_id == exp.id)
                .map(|l| l.budget_id.as_str())
                .collect();
            for bid in linked_bids {
                let budget = snapshot
                    .budgets
                    .iter()
                    .find(|b| b.id == bid)
                    .ok_or_else(|| {
                        CoreError::validation(
                            codes::BUDGET_NOT_FOUND,
                            format!("budget '{bid}' not found"),
                        )
                    })?;
                if budget.status == BudgetStatus::Deleted {
                    if input.unlink_deleted_budgets {
                        plan.expense_budget_links_to_delete
                            .push((exp.id.clone(), bid.to_owned()));
                        continue;
                    }
                    return Err(CoreError::validation(
                        codes::BUDGET_DELETED,
                        format!("budget '{bid}' is deleted"),
                    ));
                }
                let bal_before = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                let bal_after_tx = bal_before.checked_sub(net_debit)?;
                if net_debit.is_positive() {
                    if let Some(carried_s) = current_settlement_carried(&working_snap, budget) {
                        let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
                        if sd.delta.is_negative() {
                            let need = sd.delta.checked_neg()?;
                            used_replacement_pools.insert(budget.pool_id.clone());
                            let sels = input
                                .replacement_selections
                                .get(&budget.pool_id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            apply_settlement_clawback_leg(
                                snapshot,
                                &mut working_snap,
                                &mut plan,
                                budget,
                                need,
                                sd.target_t,
                                sd.target_t,
                                sels,
                                &input.operation_id,
                                input.recorded_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                        }
                    }
                }
                plan.postings_to_add.push(Posting {
                    id: format!("{}:post:{seq}:exp", input.operation_id),
                    operation_id: input.operation_id.clone(),
                    pool_id: budget.pool_id.clone(),
                    delta: exp.amount.checked_neg()?,
                    transaction_id: Some(exp.id.clone()),
                    created_at: input.recorded_at,
                });
                for (r_idx, rf) in (1usize..).zip(&bundled_refunds) {
                    plan.postings_to_add.push(Posting {
                        id: format!("{}:post:{seq}:rf:{r_idx}", input.operation_id),
                        operation_id: input.operation_id.clone(),
                        pool_id: budget.pool_id.clone(),
                        delta: rf.amount,
                        transaction_id: Some(rf.id.clone()),
                        created_at: input.recorded_at,
                    });
                }
                if net_debit.is_positive() {
                    debit_pool_fifo_then_deficit(
                        snapshot,
                        &mut plan,
                        &budget.pool_id,
                        net_debit,
                        &input.operation_id,
                        input.recorded_at,
                        &mut seq,
                    )?;
                }
                sync_working_snapshot(&mut working_snap, snapshot, &plan)?;
                let bal_after = effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                if bal_after.is_negative() && net_debit.is_positive() {
                    plan.requires_confirmation = true;
                    plan.warnings
                        .push(PlanWarning::BudgetOverdraft(BudgetOverdraftWarning {
                            budget_id: budget.id.clone(),
                            budget_name: budget.name.clone(),
                            balance_before: bal_before,
                            deducted_amount: net_debit,
                            balance_after: bal_after,
                            overdraft_amount: bal_after.checked_neg()?,
                        }));
                }
                seq += 1;
            }
        } else {
            let mut extra_refunded_by_expense: BTreeMap<&str, Money> = BTreeMap::new();
            for tx in tx_members {
                match tx.kind {
                    TransactionKind::Refund => {
                        let orig = validate_standalone_refund_restore(
                            snapshot,
                            tx,
                            tx.original_expense_id
                                .as_deref()
                                .and_then(|id| extra_refunded_by_expense.get(id).copied())
                                .unwrap_or(Money::ZERO),
                        )?;
                        let entry = extra_refunded_by_expense
                            .entry(orig.id.as_str())
                            .or_insert(Money::ZERO);
                        *entry = entry.checked_add(tx.amount)?;

                        let mut restored = tx.clone();
                        restored.deleted_at = None;
                        plan.transactions_to_update.push(restored);

                        let linked_bids: Vec<&str> = snapshot
                            .expense_budget_links
                            .iter()
                            .filter(|l| l.expense_id == orig.id)
                            .map(|l| l.budget_id.as_str())
                            .collect();
                        for bid in linked_bids {
                            let budget =
                                snapshot
                                    .budgets
                                    .iter()
                                    .find(|b| b.id == bid)
                                    .ok_or_else(|| {
                                        CoreError::validation(
                                            codes::BUDGET_NOT_FOUND,
                                            format!("budget '{bid}' not found"),
                                        )
                                    })?;
                            plan.postings_to_add.push(Posting {
                                id: format!("{}:post:{seq}", input.operation_id),
                                operation_id: input.operation_id.clone(),
                                pool_id: budget.pool_id.clone(),
                                delta: tx.amount,
                                transaction_id: Some(tx.id.clone()),
                                created_at: input.recorded_at,
                            });
                            let op_ids =
                                collect_expense_debit_ops(snapshot, &orig.id, &budget.pool_id);
                            refund_pool_exact_release(
                                snapshot,
                                &mut plan,
                                &budget.pool_id,
                                &op_ids,
                                tx.amount,
                                &input.operation_id,
                                input.recorded_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                            reconcile_archived_budget_positive_delta(
                                snapshot,
                                &mut plan,
                                budget,
                                &input.operation_id,
                                input.recorded_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                            seq += 1;
                        }
                    }
                    TransactionKind::Income => {
                        let mut restored = tx.clone();
                        restored.deleted_at = None;
                        plan.transactions_to_update.push(restored);

                        let orig_allocs: Vec<_> = snapshot
                            .income_allocations
                            .iter()
                            .filter(|a| a.income_id == tx.id)
                            .cloned()
                            .collect();
                        let mut redirect_any = false;
                        let mut by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                        let mut redirected_allocs: Vec<IncomeAllocation> =
                            Vec::with_capacity(orig_allocs.len());
                        for alloc in orig_allocs {
                            let pool = snapshot
                                .pools
                                .iter()
                                .find(|p| p.id == alloc.target_pool_id)
                                .ok_or_else(|| {
                                    CoreError::validation(
                                        codes::POOL_NOT_FOUND,
                                        format!("pool '{}' not found", alloc.target_pool_id),
                                    )
                                })?;
                            let mut target_pool_id = alloc.target_pool_id.clone();
                            if let Some(bid) = pool.budget_id.as_deref() {
                                let budget =
                                    snapshot.budgets.iter().find(|b| b.id == bid).ok_or_else(
                                        || {
                                            CoreError::validation(
                                                codes::BUDGET_NOT_FOUND,
                                                format!("budget '{bid}' not found"),
                                            )
                                        },
                                    )?;
                                if budget.status == BudgetStatus::Deleted {
                                    if input.unlink_deleted_budgets {
                                        target_pool_id = snapshot.unallocated_pool_id.clone();
                                        redirect_any = true;
                                    } else {
                                        return Err(CoreError::validation(
                                            codes::BUDGET_DELETED,
                                            format!("budget '{bid}' is deleted"),
                                        ));
                                    }
                                }
                            }
                            let entry =
                                by_pool.entry(target_pool_id.clone()).or_insert(Money::ZERO);
                            *entry = entry.checked_add(alloc.amount)?;
                            redirected_allocs.push(IncomeAllocation {
                                id: alloc.id,
                                income_id: alloc.income_id,
                                target_pool_id,
                                amount: alloc.amount,
                            });
                        }
                        if redirect_any {
                            plan.income_allocations_to_delete_by_income
                                .push(tx.id.clone());
                            for (idx, a) in (1usize..).zip(redirected_allocs) {
                                plan.income_allocations_to_add.push(IncomeAllocation {
                                    id: format!("{}:alloc:{idx}", input.operation_id),
                                    income_id: a.income_id,
                                    target_pool_id: a.target_pool_id,
                                    amount: a.amount,
                                });
                            }
                        }
                        for (pool_id, amt) in by_pool {
                            let pool = snapshot.pools.iter().find(|p| p.id == pool_id).ok_or_else(
                                || {
                                    CoreError::validation(
                                        codes::POOL_NOT_FOUND,
                                        format!("pool '{pool_id}' not found"),
                                    )
                                },
                            )?;
                            plan.postings_to_add.push(Posting {
                                id: format!("{}:post:{seq}", input.operation_id),
                                operation_id: input.operation_id.clone(),
                                pool_id: pool_id.clone(),
                                delta: amt,
                                transaction_id: Some(tx.id.clone()),
                                created_at: input.recorded_at,
                            });
                            credit_pool_compensate_then_issue(
                                snapshot,
                                &mut plan,
                                &pool_id,
                                amt,
                                &input.operation_id,
                                input.recorded_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                            if let Some(bid) = pool.budget_id.as_deref() {
                                if let Some(budget) = snapshot.budgets.iter().find(|b| b.id == bid)
                                {
                                    reconcile_archived_budget_positive_delta(
                                        snapshot,
                                        &mut plan,
                                        budget,
                                        &input.operation_id,
                                        input.recorded_at,
                                        &mut next_lot_order,
                                        &mut seq,
                                    )?;
                                }
                            }
                            seq += 1;
                        }
                    }
                    TransactionKind::Expense => unreachable!(),
                }
            }
        }

        reject_unused_replacement_selections(
            &input.replacement_selections,
            &used_replacement_pools,
        )?;
        Ok(plan)
    }

    /// Permanently scrub recoverable payloads from a trash group while preserving de-identified
    /// economic vouchers required by foreign-key integrity.
    pub fn plan_purge_trash_group(
        snapshot: &LedgerSnapshot,
        input: &PurgeTrashGroupInput,
    ) -> Result<ChangePlan, CoreError> {
        let group = snapshot
            .trash_groups
            .iter()
            .find(|g| g.group_id == input.group_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRASH_GROUP_NOT_FOUND,
                    format!("trash group '{}' not found", input.group_id),
                )
            })?;

        let fingerprint = fingerprint_purge_trash_group(input);
        let mut plan = ChangePlan::empty(&input.operation_id, snapshot.revision, fingerprint);
        plan.trash_groups_to_delete.push(group.group_id.clone());

        if let Some(ref target_pool_id) = input.evacuate_to_pool_id {
            validate_evacuation_target(snapshot, target_pool_id)?;
        }
        let mut next_lot_order = snapshot.next_lot_order();
        let mut seq: usize = 1;

        for member in &group.members {
            match member.kind {
                TrashMemberKind::Transaction => {
                    if let Some(tx) = snapshot.transactions.iter().find(|t| t.id == member.id) {
                        let mut scrubbed = tx.clone();
                        scrubbed.note.clear();
                        scrubbed.category_id = None;
                        scrubbed.category_name_snapshot = PURGED_CATEGORY_PLACEHOLDER.to_owned();
                        plan.transactions_to_update.push(scrubbed);
                    }
                }
                TrashMemberKind::Budget => {
                    if let Some(budget) = snapshot.budgets.iter().find(|b| b.id == member.id) {
                        let pool_balance =
                            effective_pool_balance(snapshot, &plan, &budget.pool_id)?;
                        if pool_balance.is_positive() {
                            let Some(ref target_pool_id) = input.evacuate_to_pool_id else {
                                return Err(CoreError::validation(
                                    codes::BUDGET_HAS_POSITIVE_BALANCE,
                                    format!(
                                        "预算「{}」仍有剩余正余额 {}，请先显式迁出至未分配或储蓄资金池后再永久清理",
                                        budget.name, pool_balance
                                    ),
                                ));
                            };
                            plan_evacuate_budget_pool(
                                snapshot,
                                &mut plan,
                                budget,
                                target_pool_id,
                                &input.operation_id,
                                input.purged_at,
                                &mut next_lot_order,
                                &mut seq,
                            )?;
                        }
                        let mut scrubbed = budget.clone();
                        scrubbed.name = PURGED_BUDGET_PLACEHOLDER.to_owned();
                        plan.budgets_to_upsert.push(scrubbed);
                        plan.budget_changes_to_scrub_by_budget
                            .push(budget.id.clone());
                    }
                }
            }
        }
        Ok(plan)
    }

    pub fn preview_update_transaction(
        snapshot: &LedgerSnapshot,
        transaction_id: &str,
        payload: &UpdateTransactionPayload,
        recorded_at: i64,
    ) -> Result<ImpactPreview, CoreError> {
        let tx = snapshot
            .transactions
            .iter()
            .find(|t| t.id == transaction_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRANSACTION_NOT_FOUND,
                    format!("transaction '{transaction_id}' not found"),
                )
            })?;
        if tx.deleted_at.is_some() {
            return Ok(ImpactPreview::blocked("交易已删除".to_owned()));
        }
        let today = LedgerDate::from_unix_timestamp_shanghai(recorded_at)?;
        let mut preview = ImpactPreview::empty();

        match (&tx.kind, payload) {
            (
                TransactionKind::Expense,
                UpdateTransactionPayload::Expense {
                    amount,
                    timestamps,
                    budget_ids,
                    ..
                },
            ) => {
                amount.require_business_positive()?;
                validate_not_future_date(timestamps.accounting_date, recorded_at)?;
                let active_refunds: Vec<&Transaction> = snapshot
                    .transactions
                    .iter()
                    .filter(|r| {
                        r.deleted_at.is_none()
                            && r.kind == TransactionKind::Refund
                            && r.original_expense_id.as_deref() == Some(tx.id.as_str())
                    })
                    .collect();
                let mut total_refunded = Money::ZERO;
                for rf in &active_refunds {
                    total_refunded = total_refunded.checked_add(rf.amount)?;
                    if rf.accounting_date < timestamps.accounting_date {
                        return Ok(ImpactPreview::blocked(format!(
                            "支出日期不能晚于已有退款日期 {}",
                            rf.accounting_date
                        )));
                    }
                }
                if *amount < total_refunded {
                    return Ok(ImpactPreview::blocked(format!(
                        "新金额 {} 不能小于已退金额 {}",
                        amount, total_refunded
                    )));
                }
                let old_set: HashSet<&str> = snapshot
                    .expense_budget_links
                    .iter()
                    .filter(|l| l.expense_id == tx.id)
                    .map(|l| l.budget_id.as_str())
                    .collect();
                let mut new_set: HashSet<&str> = HashSet::with_capacity(budget_ids.len());
                for bid in budget_ids {
                    if !new_set.insert(bid.as_str()) {
                        return Ok(ImpactPreview::blocked(format!("存在重复关联预算 '{bid}'")));
                    }
                }
                for bid in &new_set {
                    let budget =
                        snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == *bid)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{bid}' not found"),
                                )
                            })?;
                    if budget.status == BudgetStatus::Deleted {
                        if !old_set.contains(bid) {
                            return Ok(ImpactPreview::blocked(format!(
                                "关联预算「{}」已删除，不能新增关联",
                                budget.name
                            )));
                        }
                    } else if is_budget_effectively_archived(budget, today)
                        && !budget.range.contains(timestamps.accounting_date)
                        && !(old_set.contains(bid)
                            && timestamps.accounting_date == tx.accounting_date)
                    {
                        return Ok(ImpactPreview::blocked(format!(
                            "已归档预算「{}」不包含日期 {}",
                            budget.name, timestamps.accounting_date
                        )));
                    }
                }
                let mut all_bids: Vec<&str> = old_set.union(&new_set).copied().collect();
                all_bids.sort_unstable();
                for bid in all_bids {
                    let budget =
                        snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == bid)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{bid}' not found"),
                                )
                            })?;
                    let net_delta = match (old_set.contains(bid), new_set.contains(bid)) {
                        (true, false) => tx.amount.checked_sub(total_refunded)?,
                        (false, true) => total_refunded.checked_sub(*amount)?,
                        (true, true) => tx.amount.checked_sub(*amount)?,
                        (false, false) => unreachable!(),
                    };
                    if net_delta.is_negative() {
                        let debit = net_delta.checked_neg()?;
                        preview_budget_debit_impact(snapshot, budget, debit, &mut preview)?;
                    }
                }
            }
            (
                TransactionKind::Income,
                UpdateTransactionPayload::Income {
                    amount,
                    timestamps,
                    allocations,
                    ..
                },
            ) => {
                amount.require_business_positive()?;
                validate_not_future_date(timestamps.accounting_date, recorded_at)?;
                if allocations.is_empty() {
                    return Ok(ImpactPreview::blocked(
                        "收入必须至少包含一个分配目标".to_owned(),
                    ));
                }
                let mut new_by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                let mut sum = Money::ZERO;
                for a in allocations {
                    a.amount.require_business_positive()?;
                    let pool = snapshot
                        .pools
                        .iter()
                        .find(|p| p.id == a.target_pool_id)
                        .ok_or_else(|| {
                            CoreError::validation(
                                codes::POOL_NOT_FOUND,
                                format!("target pool '{}' not found", a.target_pool_id),
                            )
                        })?;
                    if let Some(bid) = pool.budget_id.as_deref() {
                        let budget =
                            snapshot
                                .budgets
                                .iter()
                                .find(|b| b.id == bid)
                                .ok_or_else(|| {
                                    CoreError::validation(
                                        codes::BUDGET_NOT_FOUND,
                                        format!("budget '{bid}' not found"),
                                    )
                                })?;
                        let old_amt_for_pool = snapshot
                            .income_allocations
                            .iter()
                            .filter(|old| old.income_id == tx.id && old.target_pool_id == pool.id)
                            .try_fold(Money::ZERO, |acc, old| acc.checked_add(old.amount))?;
                        let old_had_pool = old_amt_for_pool.is_positive();
                        if budget.status == BudgetStatus::Deleted {
                            let new_total_for_pool = allocations
                                .iter()
                                .filter(|x| x.target_pool_id == pool.id)
                                .try_fold(Money::ZERO, |acc, x| acc.checked_add(x.amount))?;
                            if !old_had_pool || new_total_for_pool > old_amt_for_pool {
                                return Ok(ImpactPreview::blocked(format!(
                                    "不能向已删除预算「{}」新增或增加分配收入",
                                    budget.name
                                )));
                            }
                        } else if !old_had_pool && is_budget_effectively_archived(budget, today) {
                            return Ok(ImpactPreview::blocked(format!(
                                "不能向已归档预算「{}」分配收入",
                                budget.name
                            )));
                        }
                    }
                    sum = sum.checked_add(a.amount)?;
                    let e = new_by_pool
                        .entry(a.target_pool_id.clone())
                        .or_insert(Money::ZERO);
                    *e = e.checked_add(a.amount)?;
                }
                if sum != *amount {
                    return Ok(ImpactPreview::blocked(
                        "收入拆分总额必须等于收入金额".to_owned(),
                    ));
                }
                let mut old_by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                for a in snapshot
                    .income_allocations
                    .iter()
                    .filter(|a| a.income_id == tx.id)
                {
                    let e = old_by_pool
                        .entry(a.target_pool_id.clone())
                        .or_insert(Money::ZERO);
                    *e = e.checked_add(a.amount)?;
                }
                let mut pools: Vec<PoolId> = old_by_pool
                    .keys()
                    .chain(new_by_pool.keys())
                    .cloned()
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                pools.sort();
                for pool_id in pools {
                    let old_a = old_by_pool.get(&pool_id).copied().unwrap_or(Money::ZERO);
                    let new_a = new_by_pool.get(&pool_id).copied().unwrap_or(Money::ZERO);
                    if new_a < old_a {
                        let withdraw = old_a.checked_sub(new_a)?;
                        let pool =
                            snapshot
                                .pools
                                .iter()
                                .find(|p| p.id == pool_id)
                                .ok_or_else(|| {
                                    CoreError::validation(
                                        codes::POOL_NOT_FOUND,
                                        format!("pool '{pool_id}' not found"),
                                    )
                                })?;
                        preview_pool_withdrawal_impact(
                            snapshot,
                            pool,
                            withdraw,
                            &tx.id,
                            &mut preview,
                        )?;
                    }
                }
            }
            (
                TransactionKind::Refund,
                UpdateTransactionPayload::Refund {
                    amount, timestamps, ..
                },
            ) => {
                amount.require_business_positive()?;
                validate_not_future_date(timestamps.accounting_date, recorded_at)?;
                let orig_id = tx.original_expense_id.as_deref().ok_or_else(|| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        "refund missing original_expense_id",
                    )
                })?;
                let orig = snapshot
                    .transactions
                    .iter()
                    .find(|t| t.id == orig_id && t.deleted_at.is_none())
                    .ok_or_else(|| {
                        CoreError::validation(codes::EXPENSE_NOT_FOUND, "original expense missing")
                    })?;
                if timestamps.accounting_date < orig.accounting_date {
                    return Ok(ImpactPreview::blocked(
                        "退款日期不能早于原支出日期".to_owned(),
                    ));
                }
                let other = refunded_total_for_expense(orig_id, &snapshot.transactions)?
                    .checked_sub(tx.amount)?;
                if other.checked_add(*amount)? > orig.amount {
                    return Ok(ImpactPreview::blocked("累计退款超过原支出金额".to_owned()));
                }
                if *amount < tx.amount {
                    let debit = tx.amount.checked_sub(*amount)?;
                    for link in snapshot
                        .expense_budget_links
                        .iter()
                        .filter(|l| l.expense_id == orig.id)
                    {
                        let budget = snapshot
                            .budgets
                            .iter()
                            .find(|b| b.id == link.budget_id)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::BUDGET_NOT_FOUND,
                                    format!("budget '{}' not found", link.budget_id),
                                )
                            })?;
                        preview_budget_debit_impact(snapshot, budget, debit, &mut preview)?;
                    }
                }
            }
            _ => {
                return Ok(ImpactPreview::blocked(
                    "交易类型与编辑内容不匹配".to_owned(),
                ));
            }
        }

        Ok(preview)
    }

    pub fn preview_soft_delete_transaction(
        snapshot: &LedgerSnapshot,
        transaction_id: &str,
    ) -> Result<ImpactPreview, CoreError> {
        let tx = snapshot
            .transactions
            .iter()
            .find(|t| t.id == transaction_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRANSACTION_NOT_FOUND,
                    format!("transaction '{transaction_id}' not found"),
                )
            })?;
        if tx.deleted_at.is_some() {
            return Ok(ImpactPreview::blocked("交易已删除".to_owned()));
        }

        let mut preview = ImpactPreview::empty();
        match tx.kind {
            TransactionKind::Expense => {
                preview.bundled_refund_ids = snapshot
                    .transactions
                    .iter()
                    .filter(|r| {
                        r.deleted_at.is_none()
                            && r.kind == TransactionKind::Refund
                            && r.original_expense_id.as_deref() == Some(tx.id.as_str())
                    })
                    .map(|r| r.id.clone())
                    .collect();
            }
            TransactionKind::Refund => {
                let orig_id = tx.original_expense_id.as_deref().ok_or_else(|| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        "refund missing original_expense_id",
                    )
                })?;
                for link in snapshot
                    .expense_budget_links
                    .iter()
                    .filter(|l| l.expense_id == orig_id)
                {
                    let budget = snapshot
                        .budgets
                        .iter()
                        .find(|b| b.id == link.budget_id)
                        .ok_or_else(|| {
                            CoreError::validation(
                                codes::BUDGET_NOT_FOUND,
                                format!("budget '{}' not found", link.budget_id),
                            )
                        })?;
                    preview_budget_debit_impact(snapshot, budget, tx.amount, &mut preview)?;
                }
            }
            TransactionKind::Income => {
                let mut by_pool: BTreeMap<PoolId, Money> = BTreeMap::new();
                for alloc in snapshot
                    .income_allocations
                    .iter()
                    .filter(|a| a.income_id == tx.id)
                {
                    let e = by_pool
                        .entry(alloc.target_pool_id.clone())
                        .or_insert(Money::ZERO);
                    *e = e.checked_add(alloc.amount)?;
                }
                for (pool_id, amt) in by_pool {
                    let pool =
                        snapshot
                            .pools
                            .iter()
                            .find(|p| p.id == pool_id)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::POOL_NOT_FOUND,
                                    format!("pool '{pool_id}' not found"),
                                )
                            })?;
                    preview_pool_withdrawal_impact(snapshot, pool, amt, &tx.id, &mut preview)?;
                }
            }
        }
        Ok(preview)
    }

    pub fn preview_restore_trash_group(
        snapshot: &LedgerSnapshot,
        group_id: &str,
    ) -> Result<ImpactPreview, CoreError> {
        let group = snapshot
            .trash_groups
            .iter()
            .find(|g| g.group_id == group_id)
            .ok_or_else(|| {
                CoreError::validation(
                    codes::TRASH_GROUP_NOT_FOUND,
                    format!("trash group '{group_id}' not found"),
                )
            })?;

        let mut preview = ImpactPreview::empty();
        let tx_members: Vec<&Transaction> = group
            .members
            .iter()
            .filter(|m| m.kind == TrashMemberKind::Transaction)
            .filter_map(|m| snapshot.transactions.iter().find(|t| t.id == m.id))
            .collect();

        if let Some(exp) = tx_members
            .iter()
            .find(|t| t.kind == TransactionKind::Expense)
        {
            let mut total_refunded = Money::ZERO;
            for rf in tx_members
                .iter()
                .filter(|t| t.kind == TransactionKind::Refund)
            {
                preview.bundled_refund_ids.push(rf.id.clone());
                total_refunded = total_refunded.checked_add(rf.amount)?;
            }
            let net_debit = exp.amount.checked_sub(total_refunded)?;
            for link in snapshot
                .expense_budget_links
                .iter()
                .filter(|l| l.expense_id == exp.id)
            {
                let Some(budget) = snapshot.budgets.iter().find(|b| b.id == link.budget_id) else {
                    return Ok(ImpactPreview::blocked("关联预算不存在".to_owned()));
                };
                if budget.status == BudgetStatus::Deleted {
                    preview
                        .invalid_linked_budgets
                        .push((budget.id.clone(), budget.name.clone()));
                    continue;
                }
                if net_debit.is_positive() {
                    preview_budget_debit_impact(snapshot, budget, net_debit, &mut preview)?;
                }
            }
        } else {
            let mut extra_refunded_by_expense: BTreeMap<&str, Money> = BTreeMap::new();
            for tx in tx_members {
                if tx.kind == TransactionKind::Refund {
                    let extra = tx
                        .original_expense_id
                        .as_deref()
                        .and_then(|id| extra_refunded_by_expense.get(id).copied())
                        .unwrap_or(Money::ZERO);
                    match validate_standalone_refund_restore(snapshot, tx, extra) {
                        Ok(orig) => {
                            let entry = extra_refunded_by_expense
                                .entry(orig.id.as_str())
                                .or_insert(Money::ZERO);
                            *entry = entry.checked_add(tx.amount)?;
                        }
                        Err(err) if err.code() == codes::TRANSACTION_DELETED => {
                            return Ok(ImpactPreview::blocked(
                                "原支出仍在回收站中，请先恢复原支出".to_owned(),
                            ));
                        }
                        Err(err) if err.code() == codes::INVALID_DATE => {
                            let orig_date = tx
                                .original_expense_id
                                .as_deref()
                                .and_then(|id| snapshot.transactions.iter().find(|t| t.id == id))
                                .map(|t| t.accounting_date.to_iso_string())
                                .unwrap_or_default();
                            return Ok(ImpactPreview::blocked(format!(
                                "退款日期 {} 早于原支出当前日期 {}，请先调整原支出日期后再恢复",
                                tx.accounting_date, orig_date
                            )));
                        }
                        Err(err) if err.code() == codes::REFUND_EXCEEDS_EXPENSE => {
                            return Ok(ImpactPreview::blocked(
                                "恢复该退款将导致累计退款超过原支出金额，请先调整已有退款或原支出金额"
                                    .to_owned(),
                            ));
                        }
                        Err(err) => return Err(err),
                    }
                }
                if tx.kind == TransactionKind::Income {
                    for alloc in snapshot
                        .income_allocations
                        .iter()
                        .filter(|a| a.income_id == tx.id)
                    {
                        let pool = snapshot
                            .pools
                            .iter()
                            .find(|p| p.id == alloc.target_pool_id)
                            .ok_or_else(|| {
                                CoreError::validation(
                                    codes::POOL_NOT_FOUND,
                                    format!("pool '{}' not found", alloc.target_pool_id),
                                )
                            })?;
                        if let Some(bid) = pool.budget_id.as_deref() {
                            if let Some(b) = snapshot.budgets.iter().find(|b| b.id == bid) {
                                if b.status == BudgetStatus::Deleted
                                    && !preview
                                        .invalid_linked_budgets
                                        .iter()
                                        .any(|(id, _)| id == &b.id)
                                {
                                    preview
                                        .invalid_linked_budgets
                                        .push((b.id.clone(), b.name.clone()));
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(preview)
    }
}

fn validate_standalone_refund_restore<'a>(
    snapshot: &'a LedgerSnapshot,
    refund: &Transaction,
    extra_refunded: Money,
) -> Result<&'a Transaction, CoreError> {
    let orig_id = refund.original_expense_id.as_deref().ok_or_else(|| {
        CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            "refund missing original_expense_id",
        )
    })?;
    let orig = snapshot
        .transactions
        .iter()
        .find(|t| t.id == orig_id && t.deleted_at.is_none())
        .ok_or_else(|| {
            CoreError::validation(
                codes::TRANSACTION_DELETED,
                format!(
                    "cannot restore refund '{}': original expense '{orig_id}' is deleted or missing",
                    refund.id
                ),
            )
        })?;
    if refund.accounting_date < orig.accounting_date {
        return Err(CoreError::validation(
            codes::INVALID_DATE,
            format!(
                "退款日期 {} 早于原支出当前日期 {}，请先调整原支出日期后再恢复",
                refund.accounting_date, orig.accounting_date
            ),
        ));
    }
    let already =
        refunded_total_for_expense(orig_id, &snapshot.transactions)?.checked_add(extra_refunded)?;
    validate_refund_amount(orig.amount, already, refund.amount)?;
    Ok(orig)
}

fn find_active_or_archived_budget<'a>(
    snapshot: &'a LedgerSnapshot,
    budget_id: &str,
) -> Result<&'a Budget, CoreError> {
    let budget = snapshot
        .budgets
        .iter()
        .find(|b| b.id == budget_id)
        .ok_or_else(|| {
            CoreError::validation(
                codes::BUDGET_NOT_FOUND,
                format!("budget '{budget_id}' not found"),
            )
        })?;
    if budget.status == BudgetStatus::Deleted {
        return Err(CoreError::validation(
            codes::BUDGET_DELETED,
            format!("budget '{budget_id}' is deleted"),
        ));
    }
    Ok(budget)
}

fn validate_evacuation_target(
    snapshot: &LedgerSnapshot,
    target_pool_id: &str,
) -> Result<(), CoreError> {
    if target_pool_id != snapshot.unallocated_pool_id && target_pool_id != snapshot.savings_pool_id
    {
        return Err(CoreError::validation(
            codes::POOL_NOT_FOUND,
            format!(
                "evacuation target pool '{target_pool_id}' must be unallocated or savings pool"
            ),
        ));
    }
    Ok(())
}

fn inspect_budget_pool_funds(
    snapshot: &LedgerSnapshot,
    budget: &Budget,
) -> Result<(Money, Money), CoreError> {
    let empty_plan = ChangePlan::empty("", snapshot.revision, "");
    let bal = effective_pool_balance(snapshot, &empty_plan, &budget.pool_id)?;
    if !bal.is_positive() {
        return Ok((Money::ZERO, Money::ZERO));
    }
    let available = effective_available_lots_for_pool(snapshot, &empty_plan, &budget.pool_id)?;
    let mut external = Money::ZERO;
    for (lot_id, rem) in available {
        if !rem.is_positive() {
            continue;
        }
        if let Some(lot) = snapshot.fund_lots.iter().find(|l| l.id == lot_id) {
            let is_external = lot.parent_lot_id.is_some()
                || snapshot.postings.iter().any(|p| {
                    p.operation_id == lot.origin_operation_id
                        && p.pool_id == budget.pool_id
                        && p.delta.is_positive()
                        && p.transaction_id.is_some()
                });
            if is_external {
                external = external.checked_add(rem)?;
            }
        }
    }
    Ok((bal, external))
}

fn count_budget_dependencies(snapshot: &LedgerSnapshot, budget: &Budget) -> (u64, u64, u64) {
    let deleted_tx_ids: HashSet<&str> = snapshot
        .transactions
        .iter()
        .filter(|t| t.deleted_at.is_some())
        .map(|t| t.id.as_str())
        .collect();
    let linked_exp_ids: HashSet<&str> = snapshot
        .expense_budget_links
        .iter()
        .filter(|l| l.budget_id == budget.id)
        .map(|l| l.expense_id.as_str())
        .collect();
    let active_expenses = linked_exp_ids
        .iter()
        .filter(|eid| !deleted_tx_ids.contains(**eid))
        .count() as u64;
    let allocated_income_ids: HashSet<&str> = snapshot
        .income_allocations
        .iter()
        .filter(|a| a.target_pool_id == budget.pool_id)
        .map(|a| a.income_id.as_str())
        .collect();

    let mut trashed_expense_groups: u64 = 0;
    let mut trashed_income_groups: u64 = 0;
    for group in &snapshot.trash_groups {
        if group.members.iter().any(|m| {
            m.kind == TrashMemberKind::Transaction && linked_exp_ids.contains(m.id.as_str())
        }) {
            trashed_expense_groups = trashed_expense_groups.saturating_add(1);
        }
        if group.members.iter().any(|m| {
            m.kind == TrashMemberKind::Transaction && allocated_income_ids.contains(m.id.as_str())
        }) {
            trashed_income_groups = trashed_income_groups.saturating_add(1);
        }
    }
    (
        active_expenses,
        trashed_expense_groups,
        trashed_income_groups,
    )
}

#[allow(clippy::too_many_arguments)]
fn plan_evacuate_budget_pool(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    budget: &Budget,
    target_pool_id: &str,
    operation_id: &str,
    recorded_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let available = effective_available_lots_for_pool(snapshot, plan, &budget.pool_id)?;
    let total = available
        .iter()
        .try_fold(Money::ZERO, |acc, (_, rem)| acc.checked_add(*rem))?;
    if !total.is_positive() {
        return Ok(());
    }
    plan.postings_to_add.push(Posting {
        id: format!("{operation_id}:post:{seq}:evac-out"),
        operation_id: operation_id.to_owned(),
        pool_id: budget.pool_id.clone(),
        delta: total.checked_neg()?,
        transaction_id: None,
        created_at: recorded_at,
    });
    plan.postings_to_add.push(Posting {
        id: format!("{operation_id}:post:{seq}:evac-in"),
        operation_id: operation_id.to_owned(),
        pool_id: target_pool_id.to_owned(),
        delta: total,
        transaction_id: None,
        created_at: recorded_at,
    });
    let mut rem = total;
    for (lot_id, lot_rem) in available {
        if !rem.is_positive() {
            break;
        }
        let take = if rem <= lot_rem { rem } else { lot_rem };
        transfer_lot_leg(
            snapshot,
            plan,
            &lot_id,
            &budget.pool_id,
            target_pool_id,
            take,
            operation_id,
            recorded_at,
            next_lot_order,
            seq,
        )?;
        rem = rem.checked_sub(take)?;
        *seq += 1;
    }
    Ok(())
}

pub(crate) fn collect_expense_debit_ops<'a>(
    snapshot: &'a LedgerSnapshot,
    expense_id: &str,
    pool_id: &str,
) -> Vec<&'a str> {
    let mut ops = Vec::new();
    for p in &snapshot.postings {
        if p.transaction_id.as_deref() == Some(expense_id)
            && p.pool_id == pool_id
            && p.delta.is_negative()
            && !ops.contains(&p.operation_id.as_str())
        {
            ops.push(p.operation_id.as_str());
        }
    }
    ops
}

fn upsert_settlement_in_plan(
    snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    budget: &Budget,
    target_amount: Money,
    carried_amount: Money,
    operation_id: &str,
    settled_at: i64,
) {
    let id = snapshot
        .budget_settlements
        .iter()
        .find(|s| s.budget_id == budget.id && s.lifecycle_generation == budget.lifecycle_generation)
        .map_or_else(
            || format!("settle:{}:g:{}", budget.id, budget.lifecycle_generation),
            |s| s.id.clone(),
        );
    plan.budget_settlements_to_upsert.push(BudgetSettlement {
        id,
        budget_id: budget.id.clone(),
        lifecycle_generation: budget.lifecycle_generation,
        operation_id: operation_id.to_owned(),
        target_amount,
        carried_amount,
        settled_at,
    });
}

fn push_settlement_link_once(
    plan: &mut ChangePlan,
    operation_id: &str,
    budget_id: &str,
    lifecycle_generation: u32,
    direction: SettlementDirection,
) {
    let already = plan.settlement_links_to_add.iter().any(|l| {
        l.operation_id == operation_id
            && l.budget_id == budget_id
            && l.lifecycle_generation == lifecycle_generation
            && l.direction == direction
    });
    if !already {
        plan.settlement_links_to_add.push(SettlementOperationLink {
            operation_id: operation_id.to_owned(),
            budget_id: budget_id.to_owned(),
            lifecycle_generation,
            direction,
        });
    }
}

fn sync_working_snapshot(
    working_snap: &mut LedgerSnapshot,
    base_snapshot: &LedgerSnapshot,
    plan: &ChangePlan,
) -> Result<(), CoreError> {
    *working_snap = base_snapshot.clone().into_apply_plan(plan)?;
    Ok(())
}

fn reject_unused_replacement_selections(
    provided: &BTreeMap<PoolId, Vec<ReplacementSelection>>,
    used_pools: &HashSet<String>,
) -> Result<(), CoreError> {
    for (pool_id, sels) in provided {
        if !sels.is_empty() && !used_pools.contains(pool_id) {
            return Err(CoreError::validation(
                codes::INVALID_REPLACEMENT_SELECTION,
                format!("unexpected replacement selections for pool '{pool_id}'"),
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_settlement_clawback_leg(
    base_snapshot: &LedgerSnapshot,
    working_snap: &mut LedgerSnapshot,
    plan: &mut ChangePlan,
    budget: &Budget,
    need: Money,
    new_target: Money,
    new_carried: Money,
    replacement_selections: &[ReplacementSelection],
    operation_id: &str,
    recorded_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    let analysis = ProvenanceResolver::analyze_recovery(
        working_snap,
        &RecoveryRequest {
            target_pool_id: budget.pool_id.clone(),
            scope: RecoveryScope::BudgetSettlement {
                budget_id: budget.id.clone(),
                lifecycle_generation: budget.lifecycle_generation,
            },
            requested_amount: Some(need),
        },
    )?;
    execute_recovery_analysis_legs(
        base_snapshot,
        plan,
        &analysis,
        &budget.pool_id,
        replacement_selections,
        operation_id,
        recorded_at,
        next_lot_order,
        seq,
    )?;
    upsert_settlement_in_plan(
        base_snapshot,
        plan,
        budget,
        new_target,
        new_carried,
        operation_id,
        recorded_at,
    );
    push_settlement_link_once(
        plan,
        operation_id,
        &budget.id,
        budget.lifecycle_generation,
        SettlementDirection::Clawback,
    );
    sync_working_snapshot(working_snap, base_snapshot, plan)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_pool_withdrawal_leg(
    base_snapshot: &LedgerSnapshot,
    working_snap: &mut LedgerSnapshot,
    plan: &mut ChangePlan,
    pool: &Pool,
    withdraw: Money,
    income_tx_id: &str,
    replacements_by_pool: &BTreeMap<PoolId, Vec<ReplacementSelection>>,
    used_replacement_pools: &mut HashSet<String>,
    operation_id: &str,
    recorded_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
    match pool.kind {
        PoolKind::Savings | PoolKind::Unallocated => {
            let available = effective_available_lots_for_pool(base_snapshot, plan, &pool.id)?;
            let avail_total = available
                .iter()
                .try_fold(Money::ZERO, |acc, (_, rem)| acc.checked_add(*rem))?;
            if avail_total < withdraw {
                let need = withdraw.checked_sub(avail_total)?;
                used_replacement_pools.insert(pool.id.clone());
                let root_lot_ids = collect_income_lot_ids(working_snap, income_tx_id, &pool.id);
                let analysis = ProvenanceResolver::analyze_recovery(
                    working_snap,
                    &RecoveryRequest {
                        target_pool_id: pool.id.clone(),
                        scope: RecoveryScope::PoolLotsOutflows { root_lot_ids },
                        requested_amount: Some(need),
                    },
                )?;
                let sels = replacements_by_pool
                    .get(&pool.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                execute_recovery_analysis_legs(
                    base_snapshot,
                    plan,
                    &analysis,
                    &pool.id,
                    sels,
                    operation_id,
                    recorded_at,
                    next_lot_order,
                    seq,
                )?;
            }
            debit_pool_fifo_then_deficit(
                base_snapshot,
                plan,
                &pool.id,
                withdraw,
                operation_id,
                recorded_at,
                seq,
            )?;
        }
        PoolKind::Budget => {
            let bid = pool.budget_id.as_deref().ok_or_else(|| {
                CoreError::invariant(codes::INVARIANT_VIOLATION, "budget pool missing budget_id")
            })?;
            let budget = base_snapshot
                .budgets
                .iter()
                .find(|b| b.id == bid)
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::BUDGET_NOT_FOUND,
                        format!("budget '{bid}' not found"),
                    )
                })?;
            let bal_after_tx = effective_pool_balance(base_snapshot, plan, &pool.id)?;
            let bal_before = bal_after_tx.checked_add(withdraw)?;
            if let Some(carried_s) = current_settlement_carried(working_snap, budget) {
                let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
                if sd.delta.is_negative() {
                    let need = sd.delta.checked_neg()?;
                    used_replacement_pools.insert(pool.id.clone());
                    let sels = replacements_by_pool
                        .get(&pool.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    apply_settlement_clawback_leg(
                        base_snapshot,
                        working_snap,
                        plan,
                        budget,
                        need,
                        sd.target_t,
                        sd.target_t,
                        sels,
                        operation_id,
                        recorded_at,
                        next_lot_order,
                        seq,
                    )?;
                }
            }
            debit_pool_fifo_then_deficit(
                base_snapshot,
                plan,
                &pool.id,
                withdraw,
                operation_id,
                recorded_at,
                seq,
            )?;
            let bal_after = effective_pool_balance(base_snapshot, plan, &pool.id)?;
            if bal_after.is_negative() {
                plan.requires_confirmation = true;
                plan.warnings
                    .push(PlanWarning::BudgetOverdraft(BudgetOverdraftWarning {
                        budget_id: budget.id.clone(),
                        budget_name: budget.name.clone(),
                        balance_before: bal_before,
                        deducted_amount: withdraw,
                        balance_after: bal_after,
                        overdraft_amount: bal_after.checked_neg()?,
                    }));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn execute_recovery_analysis_legs(
    base_snapshot: &LedgerSnapshot,
    plan: &mut ChangePlan,
    analysis: &RecoveryAnalysis,
    target_pool_id: &str,
    replacement_selections: &[ReplacementSelection],
    operation_id: &str,
    recorded_at: i64,
    next_lot_order: &mut i64,
    seq: &mut usize,
) -> Result<(), CoreError> {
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
        if !replacement_selections.is_empty() {
            return Err(CoreError::validation(
                codes::INVALID_REPLACEMENT_SELECTION,
                "replacement selections must be empty when same-origin funds suffice",
            ));
        }
    } else {
        if replacement_selections.is_empty() {
            return Err(CoreError::validation(
                codes::REPLACEMENT_SELECTION_REQUIRED,
                format!(
                    "explicit replacement selection required for shortfall {}",
                    analysis.shortfall_amount
                ),
            ));
        }
        let candidate_map: HashMap<&str, Money> = analysis
            .replacement_candidates
            .iter()
            .map(|c| (c.lot_id.as_str(), c.available_amount))
            .collect();
        let mut seen = HashSet::with_capacity(replacement_selections.len());
        let mut total = Money::ZERO;
        for sel in replacement_selections {
            sel.amount.require_business_positive()?;
            if !seen.insert(sel.lot_id.as_str()) {
                return Err(CoreError::validation(
                    codes::INVALID_REPLACEMENT_SELECTION,
                    format!("duplicate replacement lot '{}'", sel.lot_id),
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
            total = total.checked_add(sel.amount)?;
        }
        if total != analysis.shortfall_amount {
            return Err(CoreError::validation(
                codes::INVALID_REPLACEMENT_SELECTION,
                format!(
                    "selected replacement total {} must strictly equal shortfall {}",
                    total, analysis.shortfall_amount
                ),
            ));
        }
    }

    let mut legs: Vec<(String, String, Money)> = Vec::new();
    for leg in &analysis.same_origin_legs {
        if leg.planned_amount.is_positive() {
            legs.push((leg.lot_id.clone(), leg.pool_id.clone(), leg.planned_amount));
        }
    }
    let candidate_pools: HashMap<&str, &str> = analysis
        .replacement_candidates
        .iter()
        .map(|c| (c.lot_id.as_str(), c.pool_id.as_str()))
        .collect();
    let mut sorted_repls = replacement_selections.to_vec();
    sorted_repls.sort_by(|a, b| a.lot_id.cmp(&b.lot_id));
    for sel in sorted_repls {
        let pool_id = candidate_pools
            .get(sel.lot_id.as_str())
            .copied()
            .ok_or_else(|| {
                CoreError::validation(
                    codes::INVALID_REPLACEMENT_SELECTION,
                    format!("missing pool for replacement lot '{}'", sel.lot_id),
                )
            })?;
        legs.push((sel.lot_id, pool_id.to_owned(), sel.amount));
    }

    let mut outflow_by_pool: BTreeMap<String, Money> = BTreeMap::new();
    for (_, pid, amt) in &legs {
        let e = outflow_by_pool.entry(pid.clone()).or_insert(Money::ZERO);
        *e = e.checked_add(*amt)?;
    }
    for (src_pid, amt) in outflow_by_pool {
        plan.postings_to_add.push(Posting {
            id: format!("{operation_id}:post:{seq}:recout:{src_pid}"),
            operation_id: operation_id.to_owned(),
            pool_id: src_pid,
            delta: amt.checked_neg()?,
            transaction_id: None,
            created_at: recorded_at,
        });
    }
    plan.postings_to_add.push(Posting {
        id: format!("{operation_id}:post:{seq}:recin:{target_pool_id}"),
        operation_id: operation_id.to_owned(),
        pool_id: target_pool_id.to_owned(),
        delta: analysis.requested_amount,
        transaction_id: None,
        created_at: recorded_at,
    });

    for (lot_id, src_pid, amt) in legs {
        transfer_lot_leg(
            base_snapshot,
            plan,
            &lot_id,
            &src_pid,
            target_pool_id,
            amt,
            operation_id,
            recorded_at,
            next_lot_order,
            seq,
        )?;
        *seq += 1;
    }
    Ok(())
}

fn collect_income_lot_ids(
    snapshot: &LedgerSnapshot,
    income_tx_id: &str,
    pool_id: &str,
) -> Vec<LotId> {
    let op_ids: HashSet<&str> = snapshot
        .postings
        .iter()
        .filter(|p| {
            p.transaction_id.as_deref() == Some(income_tx_id)
                && p.pool_id == pool_id
                && p.delta.is_positive()
        })
        .map(|p| p.operation_id.as_str())
        .collect();
    snapshot
        .fund_lots
        .iter()
        .filter(|l| l.pool_id == pool_id && op_ids.contains(l.origin_operation_id.as_str()))
        .map(|l| l.id.clone())
        .collect()
}

fn preview_budget_debit_impact(
    snapshot: &LedgerSnapshot,
    budget: &Budget,
    debit: Money,
    preview: &mut ImpactPreview,
) -> Result<(), CoreError> {
    let empty_plan = ChangePlan::empty("", snapshot.revision, "");
    let bal_before = effective_pool_balance(snapshot, &empty_plan, &budget.pool_id)?;
    let bal_after_tx = bal_before.checked_sub(debit)?;
    let mut eff_after = bal_after_tx;
    if let Some(carried_s) = current_settlement_carried(snapshot, budget) {
        let sd = compute_settlement_delta(bal_after_tx, carried_s)?;
        if sd.delta.is_negative() {
            let need = sd.delta.checked_neg()?;
            let analysis = ProvenanceResolver::analyze_recovery(
                snapshot,
                &RecoveryRequest {
                    target_pool_id: budget.pool_id.clone(),
                    scope: RecoveryScope::BudgetSettlement {
                        budget_id: budget.id.clone(),
                        lifecycle_generation: budget.lifecycle_generation,
                    },
                    requested_amount: Some(need),
                },
            )?;
            if !analysis.is_feasible {
                preview.is_feasible = false;
                preview.blocking_reason = Some(format!(
                    "可用或可追回资金不足，无法从已归档预算「{}」追回 {}",
                    budget.name, need
                ));
            } else if analysis.requires_replacement_selection {
                preview.requires_replacement_selection = true;
            }
            preview.recovery_analyses.push(analysis);
            eff_after = bal_after_tx.checked_add(need)?;
        }
    }
    if eff_after.is_negative() {
        preview.overdraft_warnings.push(BudgetOverdraftWarning {
            budget_id: budget.id.clone(),
            budget_name: budget.name.clone(),
            balance_before: bal_before,
            deducted_amount: debit,
            balance_after: eff_after,
            overdraft_amount: eff_after.checked_neg()?,
        });
    }
    Ok(())
}

fn preview_pool_withdrawal_impact(
    snapshot: &LedgerSnapshot,
    pool: &Pool,
    withdraw: Money,
    income_tx_id: &str,
    preview: &mut ImpactPreview,
) -> Result<(), CoreError> {
    match pool.kind {
        PoolKind::Savings | PoolKind::Unallocated => {
            let empty_plan = ChangePlan::empty("", snapshot.revision, "");
            let available = effective_available_lots_for_pool(snapshot, &empty_plan, &pool.id)?;
            let avail_total = available
                .iter()
                .try_fold(Money::ZERO, |acc, (_, rem)| acc.checked_add(*rem))?;
            if avail_total < withdraw {
                let need = withdraw.checked_sub(avail_total)?;
                let root_lot_ids = collect_income_lot_ids(snapshot, income_tx_id, &pool.id);
                let analysis = ProvenanceResolver::analyze_recovery(
                    snapshot,
                    &RecoveryRequest {
                        target_pool_id: pool.id.clone(),
                        scope: RecoveryScope::PoolLotsOutflows { root_lot_ids },
                        requested_amount: Some(need),
                    },
                )?;
                if !analysis.is_feasible {
                    preview.is_feasible = false;
                    preview.blocking_reason =
                        Some(format!("资金池可用余额与可追回来源不足，缺口 {}", need));
                } else if analysis.requires_replacement_selection {
                    preview.requires_replacement_selection = true;
                }
                preview.recovery_analyses.push(analysis);
            }
        }
        PoolKind::Budget => {
            if let Some(bid) = pool.budget_id.as_deref() {
                if let Some(budget) = snapshot.budgets.iter().find(|b| b.id == bid) {
                    preview_budget_debit_impact(snapshot, budget, withdraw, preview)?;
                }
            }
        }
    }
    Ok(())
}

fn fp_push_repl_map(buf: &mut String, map: &BTreeMap<PoolId, Vec<ReplacementSelection>>) {
    fp_push(buf, &map.len().to_string());
    for (pool_id, sels) in map {
        fp_push(buf, pool_id);
        let mut sorted: Vec<(&str, i64)> = sels
            .iter()
            .map(|s| (s.lot_id.as_str(), s.amount.cents()))
            .collect();
        sorted.sort_unstable();
        fp_push(buf, &sorted.len().to_string());
        for (lid, c) in sorted {
            fp_push(buf, lid);
            fp_push(buf, &c.to_string());
        }
    }
}

pub(crate) fn fingerprint_archive_budget(input: &ArchiveBudgetInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "archive_budget");
    fp_push(&mut buf, &input.budget_id);
    fp_push(&mut buf, &input.today.to_iso_string());
    buf
}

pub(crate) fn fingerprint_extend_budget(input: &ExtendBudgetInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "extend_budget");
    fp_push(&mut buf, &input.budget_id);
    fp_push(&mut buf, &input.new_end_date.to_iso_string());
    fp_push(&mut buf, &input.today.to_iso_string());
    let mut sorted: Vec<(&str, i64)> = input
        .replacement_selections
        .iter()
        .map(|s| (s.lot_id.as_str(), s.amount.cents()))
        .collect();
    sorted.sort_unstable();
    fp_push(&mut buf, &sorted.len().to_string());
    for (lid, c) in sorted {
        fp_push(&mut buf, lid);
        fp_push(&mut buf, &c.to_string());
    }
    buf
}

pub(crate) fn fingerprint_attach_expenses(input: &AttachExpensesToBudgetInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "attach_expenses");
    fp_push(&mut buf, &input.budget_id);
    let mut ids: Vec<&str> = input.expense_ids.iter().map(String::as_str).collect();
    ids.sort_unstable();
    fp_push(&mut buf, &ids.len().to_string());
    for id in ids {
        fp_push(&mut buf, id);
    }
    buf
}

pub(crate) fn fingerprint_retroactive_expense(input: &RetroactiveExpenseInput) -> String {
    let mut buf = fingerprint_record_expense(&input.expense);
    fp_push(&mut buf, "retro");
    fp_push_repl_map(&mut buf, &input.replacement_selections);
    buf
}

pub(crate) fn fingerprint_update_transaction(input: &UpdateTransactionInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "update_transaction");
    fp_push(&mut buf, &input.transaction_id);
    match &input.payload {
        UpdateTransactionPayload::Expense {
            amount,
            timestamps,
            category_id,
            budget_ids,
            note,
        } => {
            fp_push(&mut buf, "expense");
            fp_push(&mut buf, &amount.cents().to_string());
            fp_push(&mut buf, &timestamps.accounting_date.to_iso_string());
            fp_push_opt(&mut buf, category_id.as_deref());
            fp_push(&mut buf, note);
            let mut bids: Vec<&str> = budget_ids.iter().map(String::as_str).collect();
            bids.sort_unstable();
            fp_push(&mut buf, &bids.len().to_string());
            for bid in bids {
                fp_push(&mut buf, bid);
            }
        }
        UpdateTransactionPayload::Income {
            amount,
            timestamps,
            category_id,
            allocations,
            note,
        } => {
            fp_push(&mut buf, "income");
            fp_push(&mut buf, &amount.cents().to_string());
            fp_push(&mut buf, &timestamps.accounting_date.to_iso_string());
            fp_push_opt(&mut buf, category_id.as_deref());
            fp_push(&mut buf, note);
            let mut allocs: Vec<(&str, i64)> = allocations
                .iter()
                .map(|a| (a.target_pool_id.as_str(), a.amount.cents()))
                .collect();
            allocs.sort_unstable();
            fp_push(&mut buf, &allocs.len().to_string());
            for (pid, c) in allocs {
                fp_push(&mut buf, pid);
                fp_push(&mut buf, &c.to_string());
            }
        }
        UpdateTransactionPayload::Refund {
            amount,
            timestamps,
            note,
        } => {
            fp_push(&mut buf, "refund");
            fp_push(&mut buf, &amount.cents().to_string());
            fp_push(&mut buf, &timestamps.accounting_date.to_iso_string());
            fp_push(&mut buf, note);
        }
    }
    fp_push_repl_map(&mut buf, &input.replacement_selections);
    buf
}

pub(crate) fn fingerprint_soft_delete_tx(input: &SoftDeleteTransactionInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "soft_delete_tx");
    fp_push(&mut buf, &input.transaction_id);
    fp_push_repl_map(&mut buf, &input.replacement_selections);
    buf
}

pub(crate) fn fingerprint_soft_delete_budget(input: &SoftDeleteBudgetInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "soft_delete_budget");
    fp_push(&mut buf, &input.budget_id);
    fp_push_opt(&mut buf, input.evacuate_to_pool_id.as_deref());
    buf
}

pub(crate) fn fingerprint_restore_trash_group(input: &RestoreTrashGroupInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "restore_trash_group");
    fp_push(&mut buf, &input.group_id);
    fp_push(
        &mut buf,
        if input.unlink_deleted_budgets {
            "1"
        } else {
            "0"
        },
    );
    fp_push_repl_map(&mut buf, &input.replacement_selections);
    buf
}

pub(crate) fn fingerprint_purge_trash_group(input: &PurgeTrashGroupInput) -> String {
    let mut buf = String::new();
    fp_push(&mut buf, "purge_trash_group");
    fp_push(&mut buf, &input.group_id);
    fp_push_opt(&mut buf, input.evacuate_to_pool_id.as_deref());
    buf
}
