use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::domain::budget::{Budget, BudgetChange, BudgetOverdraftWarning};
use crate::domain::funds::{
    BudgetId, FundLot, LotMovement, OperationId, Pool, PoolId, PoolKind, Posting, TransactionId,
};
use crate::domain::recurring::RecurringOccurrence;
use crate::domain::settlement::{BudgetSettlement, SettlementOperationLink};
use crate::domain::transaction::{Category, ExpenseBudgetLink, IncomeAllocation, Transaction};
use crate::domain::trash::{TrashGroup, PURGED_BUDGET_PLACEHOLDER};
use crate::errors::{codes, CoreError, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecurringOccurrencePlanAction {
    ConfirmPending {
        occurrence_id: String,
        transaction_id: String,
        #[serde(default)]
        expected_rule_id: Option<String>,
        #[serde(default)]
        expected_rule_fingerprint: Option<String>,
    },
    InsertRecorded(RecurringOccurrence),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanWarning {
    BudgetOverdraft(BudgetOverdraftWarning),
}

/// Pure, immutable ledger state snapshot passed into `ImpactPlanner` and `LedgerInvariants`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerSnapshot {
    pub revision: u64,
    pub savings_pool_id: PoolId,
    pub unallocated_pool_id: PoolId,
    pub categories: Vec<Category>,
    pub budgets: Vec<Budget>,
    pub budget_changes: Vec<BudgetChange>,
    pub pools: Vec<Pool>,
    pub transactions: Vec<Transaction>,
    pub expense_budget_links: Vec<ExpenseBudgetLink>,
    pub income_allocations: Vec<IncomeAllocation>,
    pub postings: Vec<Posting>,
    pub fund_lots: Vec<FundLot>,
    pub lot_movements: Vec<LotMovement>,
    /// Maps `recover_funds` operation ID to the source transfer operation ID it settled.
    #[serde(default)]
    pub recovery_links: BTreeMap<OperationId, OperationId>,
    #[serde(default)]
    pub budget_settlements: Vec<BudgetSettlement>,
    #[serde(default)]
    pub settlement_operation_links: Vec<SettlementOperationLink>,
    #[serde(default)]
    pub trash_groups: Vec<TrashGroup>,
}

impl LedgerSnapshot {
    pub fn new_empty(
        savings_pool_id: impl Into<PoolId>,
        unallocated_pool_id: impl Into<PoolId>,
    ) -> Self {
        let savings_id = savings_pool_id.into();
        let unallocated_id = unallocated_pool_id.into();
        Self {
            revision: 0,
            savings_pool_id: savings_id.clone(),
            unallocated_pool_id: unallocated_id.clone(),
            categories: Vec::new(),
            budgets: Vec::new(),
            budget_changes: Vec::new(),
            pools: vec![
                Pool {
                    id: savings_id,
                    kind: PoolKind::Savings,
                    budget_id: None,
                },
                Pool {
                    id: unallocated_id,
                    kind: PoolKind::Unallocated,
                    budget_id: None,
                },
            ],
            transactions: Vec::new(),
            expense_budget_links: Vec::new(),
            income_allocations: Vec::new(),
            postings: Vec::new(),
            fund_lots: Vec::new(),
            lot_movements: Vec::new(),
            recovery_links: BTreeMap::new(),
            budget_settlements: Vec::new(),
            settlement_operation_links: Vec::new(),
            trash_groups: Vec::new(),
        }
    }

    pub fn next_lot_order(&self) -> i64 {
        self.fund_lots
            .iter()
            .map(|l| l.created_order)
            .max()
            .map_or(1, |m| m + 1)
    }

    /// Apply a `ChangePlan` onto a cloned snapshot and increment `revision`.
    pub fn apply_plan(&self, plan: &ChangePlan) -> Result<Self, CoreError> {
        self.clone().into_apply_plan(plan)
    }

    /// Consume `self` and apply a `ChangePlan` in place without cloning the full snapshot.
    pub fn into_apply_plan(mut self, plan: &ChangePlan) -> Result<Self, CoreError> {
        if plan.expected_revision != self.revision {
            return Err(CoreError::coded(
                ErrorCode::StalePlan,
                format!(
                    "expected revision {}, actual {}",
                    plan.expected_revision, self.revision
                ),
            ));
        }

        self.revision = self.revision.checked_add(1).ok_or_else(|| {
            CoreError::coded(ErrorCode::AmountOverflow, "ledger revision overflow")
        })?;

        for updated in &plan.categories_to_upsert {
            if let Some(existing) = self.categories.iter_mut().find(|c| c.id == updated.id) {
                *existing = updated.clone();
            } else {
                self.categories.push(updated.clone());
            }
        }
        for updated in &plan.budgets_to_upsert {
            if let Some(existing) = self.budgets.iter_mut().find(|b| b.id == updated.id) {
                *existing = updated.clone();
            } else {
                self.budgets.push(updated.clone());
            }
        }
        self.budget_changes
            .extend(plan.budget_changes_to_add.iter().cloned());
        if !plan.budget_changes_to_scrub_by_budget.is_empty() {
            for chg in &mut self.budget_changes {
                if plan
                    .budget_changes_to_scrub_by_budget
                    .iter()
                    .any(|bid| bid == &chg.budget_id)
                {
                    chg.old_name = PURGED_BUDGET_PLACEHOLDER.to_owned();
                    chg.new_name = PURGED_BUDGET_PLACEHOLDER.to_owned();
                }
            }
        }
        self.pools.extend(plan.pools_to_add.iter().cloned());
        for updated in &plan.transactions_to_update {
            let existing = self
                .transactions
                .iter_mut()
                .find(|tx| tx.id == updated.id)
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::TRANSACTION_NOT_FOUND,
                        format!("transaction '{}' not found for update", updated.id),
                    )
                })?;
            *existing = updated.clone();
        }
        self.transactions
            .extend(plan.transactions_to_add.iter().cloned());
        if !plan.expense_budget_links_to_delete.is_empty() {
            self.expense_budget_links.retain(|link| {
                !plan
                    .expense_budget_links_to_delete
                    .iter()
                    .any(|(eid, bid)| eid == &link.expense_id && bid == &link.budget_id)
            });
        }
        for updated in &plan.expense_budget_links_to_update {
            if let Some(existing) = self
                .expense_budget_links
                .iter_mut()
                .find(|l| l.expense_id == updated.expense_id && l.budget_id == updated.budget_id)
            {
                existing.deducted_amount = updated.deducted_amount;
            } else {
                self.expense_budget_links.push(updated.clone());
            }
        }
        self.expense_budget_links
            .extend(plan.expense_budget_links_to_add.iter().cloned());
        if !plan.income_allocations_to_delete_by_income.is_empty() {
            self.income_allocations.retain(|alloc| {
                !plan
                    .income_allocations_to_delete_by_income
                    .iter()
                    .any(|id| id == &alloc.income_id)
            });
        }
        self.income_allocations
            .extend(plan.income_allocations_to_add.iter().cloned());
        self.postings.extend(plan.postings_to_add.iter().cloned());
        self.fund_lots.extend(plan.fund_lots_to_add.iter().cloned());
        self.lot_movements
            .extend(plan.lot_movements_to_add.iter().cloned());
        for updated in &plan.budget_settlements_to_upsert {
            if let Some(existing) = self.budget_settlements.iter_mut().find(|s| {
                s.budget_id == updated.budget_id
                    && s.lifecycle_generation == updated.lifecycle_generation
            }) {
                *existing = updated.clone();
            } else {
                self.budget_settlements.push(updated.clone());
            }
        }
        self.settlement_operation_links
            .extend(plan.settlement_links_to_add.iter().cloned());
        if !plan.trash_groups_to_delete.is_empty() {
            self.trash_groups
                .retain(|g| !plan.trash_groups_to_delete.contains(&g.group_id));
        }
        self.trash_groups
            .extend(plan.trash_groups_to_add.iter().cloned());
        if let Some(src_op_id) = &plan.recovered_source_operation_id {
            self.recovery_links
                .insert(plan.operation_id.clone(), src_op_id.clone());
        }
        Ok(self)
    }
}

/// Atomic pure mutation plan compiled by `ImpactPlanner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangePlan {
    pub operation_id: String,
    pub expected_revision: u64,
    pub command_fingerprint: String,
    pub warnings: Vec<PlanWarning>,
    pub requires_confirmation: bool,
    pub categories_to_upsert: Vec<Category>,
    pub budgets_to_upsert: Vec<Budget>,
    pub budget_changes_to_add: Vec<BudgetChange>,
    #[serde(default)]
    pub budget_changes_to_scrub_by_budget: Vec<BudgetId>,
    pub pools_to_add: Vec<Pool>,
    pub transactions_to_add: Vec<Transaction>,
    #[serde(default)]
    pub transactions_to_update: Vec<Transaction>,
    pub expense_budget_links_to_add: Vec<ExpenseBudgetLink>,
    #[serde(default)]
    pub expense_budget_links_to_delete: Vec<(TransactionId, BudgetId)>,
    #[serde(default)]
    pub expense_budget_links_to_update: Vec<ExpenseBudgetLink>,
    pub income_allocations_to_add: Vec<IncomeAllocation>,
    #[serde(default)]
    pub income_allocations_to_delete_by_income: Vec<TransactionId>,
    pub postings_to_add: Vec<Posting>,
    pub fund_lots_to_add: Vec<FundLot>,
    pub lot_movements_to_add: Vec<LotMovement>,
    #[serde(default)]
    pub budget_settlements_to_upsert: Vec<BudgetSettlement>,
    #[serde(default)]
    pub settlement_links_to_add: Vec<SettlementOperationLink>,
    #[serde(default)]
    pub trash_groups_to_add: Vec<TrashGroup>,
    #[serde(default)]
    pub trash_groups_to_delete: Vec<String>,
    #[serde(default)]
    pub recovered_source_operation_id: Option<OperationId>,
    #[serde(default)]
    pub recurring_occurrence_action: Option<RecurringOccurrencePlanAction>,
}

impl ChangePlan {
    pub fn empty(
        operation_id: impl Into<String>,
        expected_revision: u64,
        command_fingerprint: impl Into<String>,
    ) -> Self {
        Self {
            operation_id: operation_id.into(),
            expected_revision,
            command_fingerprint: command_fingerprint.into(),
            warnings: Vec::new(),
            requires_confirmation: false,
            categories_to_upsert: Vec::new(),
            budgets_to_upsert: Vec::new(),
            budget_changes_to_add: Vec::new(),
            budget_changes_to_scrub_by_budget: Vec::new(),
            pools_to_add: Vec::new(),
            transactions_to_add: Vec::new(),
            transactions_to_update: Vec::new(),
            expense_budget_links_to_add: Vec::new(),
            expense_budget_links_to_delete: Vec::new(),
            expense_budget_links_to_update: Vec::new(),
            income_allocations_to_add: Vec::new(),
            income_allocations_to_delete_by_income: Vec::new(),
            postings_to_add: Vec::new(),
            fund_lots_to_add: Vec::new(),
            lot_movements_to_add: Vec::new(),
            budget_settlements_to_upsert: Vec::new(),
            settlement_links_to_add: Vec::new(),
            trash_groups_to_add: Vec::new(),
            trash_groups_to_delete: Vec::new(),
            recovered_source_operation_id: None,
            recurring_occurrence_action: None,
        }
    }
}
