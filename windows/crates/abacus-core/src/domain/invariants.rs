use std::collections::{HashMap, HashSet};

use crate::domain::budget::BudgetStatus;
use crate::domain::change_plan::{ChangePlan, LedgerSnapshot};
use crate::domain::funds::{
    compute_all_lot_remainings, compute_compensated_by_deficit, compute_released_by_consume,
    LotMovement, LotMovementKind, PoolKind,
};
use crate::domain::money::Money;
use crate::domain::provenance::validate_provenance_dag;
use crate::domain::transaction::{
    ExpenseBudgetLink, IncomeAllocation, TransactionKind, UNCATEGORIZED_LABEL,
};
use crate::domain::trash::TrashMemberKind;
use crate::errors::{codes, CoreError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantViolation {
    pub code: &'static str,
    pub message: String,
}

impl InvariantViolation {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Pure ledger invariant validator enforcing balance, refund, allocation, and lot conservation rules.
pub struct LedgerInvariants;

impl LedgerInvariants {
    pub fn check_snapshot(snapshot: &LedgerSnapshot) -> Vec<InvariantViolation> {
        let mut violations = Vec::new();

        // 0. Categories validity (unique IDs, non-empty names)
        let mut seen_category_ids = HashSet::with_capacity(snapshot.categories.len());
        for category in &snapshot.categories {
            if !seen_category_ids.insert(category.id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate category id '{}'", category.id),
                ));
            }
            if category.name.trim().is_empty() {
                violations.push(InvariantViolation::new(
                    codes::EMPTY_NAME,
                    format!("category '{}' has empty name", category.id),
                ));
            } else if category.name.trim() == UNCATEGORIZED_LABEL {
                violations.push(InvariantViolation::new(
                    codes::RESERVED_CATEGORY_NAME,
                    format!(
                        "category '{}' must not use reserved name '{UNCATEGORIZED_LABEL}'",
                        category.id
                    ),
                ));
            }
        }

        // 1. Pools uniqueness and singleton savings/unallocated rules
        let mut pool_by_id = HashMap::with_capacity(snapshot.pools.len());
        let mut savings_count = 0usize;
        let mut unallocated_count = 0usize;
        let mut budget_pool_by_budget_id: HashMap<&str, usize> = HashMap::new();

        for pool in &snapshot.pools {
            if pool_by_id.insert(pool.id.as_str(), pool).is_some() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate pool id '{}'", pool.id),
                ));
            }
            match pool.kind {
                PoolKind::Savings => {
                    savings_count += 1;
                    if pool.budget_id.is_some() {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!("savings pool '{}' must not reference a budget", pool.id),
                        ));
                    }
                }
                PoolKind::Unallocated => {
                    unallocated_count += 1;
                    if pool.budget_id.is_some() {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!("unallocated pool '{}' must not reference a budget", pool.id),
                        ));
                    }
                }
                PoolKind::Budget => {
                    if let Some(bid) = pool.budget_id.as_deref() {
                        *budget_pool_by_budget_id.entry(bid).or_insert(0) += 1;
                    } else {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!("budget pool '{}' missing budget_id", pool.id),
                        ));
                    }
                }
            }
        }
        if savings_count != 1 {
            violations.push(InvariantViolation::new(
                codes::INVARIANT_VIOLATION,
                format!("expected exactly 1 savings pool, found {savings_count}"),
            ));
        }
        if unallocated_count != 1 {
            violations.push(InvariantViolation::new(
                codes::INVARIANT_VIOLATION,
                format!("expected exactly 1 unallocated pool, found {unallocated_count}"),
            ));
        }
        match pool_by_id.get(snapshot.savings_pool_id.as_str()) {
            Some(pool) if pool.kind == PoolKind::Savings => {}
            _ => violations.push(InvariantViolation::new(
                codes::INVARIANT_VIOLATION,
                format!(
                    "snapshot.savings_pool_id '{}' must reference a savings pool",
                    snapshot.savings_pool_id
                ),
            )),
        }
        match pool_by_id.get(snapshot.unallocated_pool_id.as_str()) {
            Some(pool) if pool.kind == PoolKind::Unallocated => {}
            _ => violations.push(InvariantViolation::new(
                codes::INVARIANT_VIOLATION,
                format!(
                    "snapshot.unallocated_pool_id '{}' must reference an unallocated pool",
                    snapshot.unallocated_pool_id
                ),
            )),
        }

        // 1b. Budget change IDs unique
        let mut seen_change_ids = HashSet::with_capacity(snapshot.budget_changes.len());
        for change in &snapshot.budget_changes {
            if !seen_change_ids.insert(change.id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate budget_change id '{}'", change.id),
                ));
            }
        }

        // 2. Budgets validity & 1:1 mapping with budget pools
        let mut budget_by_id = HashMap::with_capacity(snapshot.budgets.len());
        for budget in &snapshot.budgets {
            if budget_by_id.insert(budget.id.as_str(), budget).is_some() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate budget id '{}'", budget.id),
                ));
            }
            if budget.name.trim().is_empty() {
                violations.push(InvariantViolation::new(
                    codes::EMPTY_NAME,
                    format!("budget '{}' has empty name", budget.id),
                ));
            }
            if !budget.amount.is_positive() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("budget '{}' must have amount > 0", budget.id),
                ));
            } else if budget.amount > Money::MAX_BUSINESS_AMOUNT {
                violations.push(InvariantViolation::new(
                    codes::AMOUNT_OVERFLOW,
                    format!(
                        "budget '{}' amount {} exceeds max business amount {}",
                        budget.id,
                        budget.amount,
                        Money::MAX_BUSINESS_AMOUNT
                    ),
                ));
            }
            if budget.range.start() > budget.range.end_inclusive() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_DATE_RANGE,
                    format!("budget '{}' has start > end", budget.id),
                ));
            }
            if budget.lifecycle_generation < 1 {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("budget '{}' must have lifecycle_generation >= 1", budget.id),
                ));
            }
            match pool_by_id.get(budget.pool_id.as_str()) {
                Some(pool)
                    if pool.kind == PoolKind::Budget
                        && pool.budget_id.as_deref() == Some(budget.id.as_str()) => {}
                _ => {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "budget '{}' pool '{}' mismatch or missing",
                            budget.id, budget.pool_id
                        ),
                    ));
                }
            }
            let mapped = budget_pool_by_budget_id
                .get(budget.id.as_str())
                .copied()
                .unwrap_or(0);
            if mapped != 1 {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("budget '{}' expected 1 pool, found {mapped}", budget.id),
                ));
            }
        }
        for bid in budget_pool_by_budget_id.keys() {
            if !budget_by_id.contains_key(bid) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("orphan budget pool referencing missing budget '{bid}'"),
                ));
            }
        }

        // 3. Transactions validity & refund constraints
        let mut tx_by_id = HashMap::with_capacity(snapshot.transactions.len());
        let mut refunded_by_expense: HashMap<&str, Money> = HashMap::new();
        for tx in &snapshot.transactions {
            if tx_by_id.insert(tx.id.as_str(), tx).is_some() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate transaction id '{}'", tx.id),
                ));
            }
            if !tx.amount.is_positive() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("transaction '{}' must have amount > 0", tx.id),
                ));
            } else if tx.amount > Money::MAX_BUSINESS_AMOUNT {
                violations.push(InvariantViolation::new(
                    codes::AMOUNT_OVERFLOW,
                    format!(
                        "transaction '{}' amount {} exceeds max business amount {}",
                        tx.id,
                        tx.amount,
                        Money::MAX_BUSINESS_AMOUNT
                    ),
                ));
            }
            if tx.category_name_snapshot.trim().is_empty() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("transaction '{}' missing category_name_snapshot", tx.id),
                ));
            }
            let is_refund = tx.kind == TransactionKind::Refund;
            if is_refund != tx.original_expense_id.is_some() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "transaction '{}' violates (kind == refund) == original_expense_id.is_some()",
                        tx.id
                    ),
                ));
            }
        }

        for tx in &snapshot.transactions {
            if tx.kind == TransactionKind::Refund {
                if let Some(orig_id) = tx.original_expense_id.as_deref() {
                    match tx_by_id.get(orig_id) {
                        Some(orig) if orig.kind == TransactionKind::Expense => {
                            if tx.deleted_at.is_none() && orig.deleted_at.is_some() {
                                violations.push(InvariantViolation::new(
                                    codes::INVARIANT_VIOLATION,
                                    format!(
                                        "active refund '{}' cannot reference deleted expense '{orig_id}'",
                                        tx.id
                                    ),
                                ));
                            } else if tx.deleted_at.is_none() && orig.deleted_at.is_none() {
                                if tx.accounting_date < orig.accounting_date {
                                    violations.push(InvariantViolation::new(
                                        codes::INVALID_DATE,
                                        format!(
                                            "refund '{}' accounting_date {} precedes original expense '{orig_id}' date {}",
                                            tx.id, tx.accounting_date, orig.accounting_date
                                        ),
                                    ));
                                }
                                let entry =
                                    refunded_by_expense.entry(orig_id).or_insert(Money::ZERO);
                                match entry.checked_add(tx.amount) {
                                    Ok(sum) => *entry = sum,
                                    Err(err) => violations
                                        .push(InvariantViolation::new(err.code(), err.to_string())),
                                }
                            }
                        }
                        Some(_) => violations.push(InvariantViolation::new(
                            codes::ORIGINAL_NOT_EXPENSE,
                            format!(
                                "refund '{}' references non-expense transaction '{orig_id}'",
                                tx.id
                            ),
                        )),
                        None => violations.push(InvariantViolation::new(
                            codes::EXPENSE_NOT_FOUND,
                            format!(
                                "refund '{}' references missing original expense '{orig_id}'",
                                tx.id
                            ),
                        )),
                    }
                }
            }
        }
        for (expense_id, refunded_total) in refunded_by_expense {
            if let Some(orig) = tx_by_id.get(expense_id) {
                if refunded_total > orig.amount {
                    violations.push(InvariantViolation::new(
                        codes::REFUND_EXCEEDS_EXPENSE,
                        format!(
                            "expense '{expense_id}' cumulative refunds {} exceed expense amount {}",
                            refunded_total, orig.amount
                        ),
                    ));
                }
            }
        }

        // 4. Expense-budget links: unique PK, valid FKs, full deduction (never prorated)
        let mut seen_links = HashSet::with_capacity(snapshot.expense_budget_links.len());
        for link in &snapshot.expense_budget_links {
            if !seen_links.insert((link.expense_id.as_str(), link.budget_id.as_str())) {
                violations.push(InvariantViolation::new(
                    codes::DUPLICATE_BUDGET_LINK,
                    format!(
                        "duplicate expense_budget_link ({}, {})",
                        link.expense_id, link.budget_id
                    ),
                ));
            }
            if !budget_by_id.contains_key(link.budget_id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::BUDGET_NOT_FOUND,
                    format!(
                        "expense_budget_link references missing budget '{}'",
                        link.budget_id
                    ),
                ));
            }
            match tx_by_id.get(link.expense_id.as_str()) {
                Some(tx) if tx.kind == TransactionKind::Expense => {
                    if link.deducted_amount != tx.amount {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "expense '{}' budget '{}' deducted {} != full expense amount {}",
                                link.expense_id, link.budget_id, link.deducted_amount, tx.amount
                            ),
                        ));
                    }
                }
                _ => violations.push(InvariantViolation::new(
                    codes::EXPENSE_NOT_FOUND,
                    format!(
                        "expense_budget_link references invalid expense '{}'",
                        link.expense_id
                    ),
                )),
            }
        }

        // 5. Income allocations: unique IDs, positive, valid FKs, sum equals income amount
        //    (including zero allocations for active income)
        let mut seen_alloc_ids = HashSet::with_capacity(snapshot.income_allocations.len());
        let mut alloc_totals: HashMap<&str, Money> = HashMap::new();
        for alloc in &snapshot.income_allocations {
            if !seen_alloc_ids.insert(alloc.id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate income_allocation id '{}'", alloc.id),
                ));
            }
            if !alloc.amount.is_positive() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("income allocation '{}' must have amount > 0", alloc.id),
                ));
            } else if alloc.amount > Money::MAX_BUSINESS_AMOUNT {
                violations.push(InvariantViolation::new(
                    codes::AMOUNT_OVERFLOW,
                    format!(
                        "income allocation '{}' amount {} exceeds max business amount {}",
                        alloc.id,
                        alloc.amount,
                        Money::MAX_BUSINESS_AMOUNT
                    ),
                ));
            }
            if !pool_by_id.contains_key(alloc.target_pool_id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::POOL_NOT_FOUND,
                    format!(
                        "income allocation '{}' references missing pool '{}'",
                        alloc.id, alloc.target_pool_id
                    ),
                ));
            }
            match tx_by_id.get(alloc.income_id.as_str()) {
                Some(tx) if tx.kind == TransactionKind::Income => {
                    let entry = alloc_totals
                        .entry(alloc.income_id.as_str())
                        .or_insert(Money::ZERO);
                    match entry.checked_add(alloc.amount) {
                        Ok(sum) => *entry = sum,
                        Err(err) => {
                            violations.push(InvariantViolation::new(err.code(), err.to_string()))
                        }
                    }
                }
                _ => violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "income allocation '{}' references invalid income '{}'",
                        alloc.id, alloc.income_id
                    ),
                )),
            }
        }
        for tx in &snapshot.transactions {
            if tx.kind == TransactionKind::Income && tx.deleted_at.is_none() {
                let sum = alloc_totals
                    .get(tx.id.as_str())
                    .copied()
                    .unwrap_or(Money::ZERO);
                if sum != tx.amount {
                    violations.push(InvariantViolation::new(
                        codes::INCOME_ALLOCATION_MISMATCH,
                        format!(
                            "income '{}' allocation sum {} != income amount {}",
                            tx.id, sum, tx.amount
                        ),
                    ));
                }
            }
        }

        // 6. Postings validity & unique IDs
        let mut seen_posting_ids = HashSet::with_capacity(snapshot.postings.len());
        let mut actual_postings_by_tx: HashMap<&str, HashMap<&str, Money>> = HashMap::new();
        for posting in &snapshot.postings {
            if !seen_posting_ids.insert(posting.id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate posting id '{}'", posting.id),
                ));
            }
            if posting.delta.is_zero() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("posting '{}' delta must not be zero", posting.id),
                ));
            }
            if !pool_by_id.contains_key(posting.pool_id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::POOL_NOT_FOUND,
                    format!(
                        "posting '{}' references missing pool '{}'",
                        posting.id, posting.pool_id
                    ),
                ));
            }
            if let Some(tx_id) = posting.transaction_id.as_deref() {
                if !tx_by_id.contains_key(tx_id) {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "posting '{}' references missing transaction '{tx_id}'",
                            posting.id
                        ),
                    ));
                } else {
                    let pool_map = actual_postings_by_tx.entry(tx_id).or_default();
                    let entry = pool_map
                        .entry(posting.pool_id.as_str())
                        .or_insert(Money::ZERO);
                    match entry.checked_add(posting.delta) {
                        Ok(sum) => *entry = sum,
                        Err(err) => {
                            violations.push(InvariantViolation::new(err.code(), err.to_string()))
                        }
                    }
                }
            }
        }

        // 6b. Transaction <-> postings reconciliation (O(T + P))
        let mut expense_links_by_expense: HashMap<&str, Vec<&ExpenseBudgetLink>> = HashMap::new();
        for link in &snapshot.expense_budget_links {
            expense_links_by_expense
                .entry(link.expense_id.as_str())
                .or_default()
                .push(link);
        }
        let mut income_allocs_by_income: HashMap<&str, Vec<&IncomeAllocation>> = HashMap::new();
        for alloc in &snapshot.income_allocations {
            income_allocs_by_income
                .entry(alloc.income_id.as_str())
                .or_default()
                .push(alloc);
        }
        for tx in &snapshot.transactions {
            if tx.deleted_at.is_some() {
                if let Some(act_map) = actual_postings_by_tx.get(tx.id.as_str()) {
                    for (pool_id, act_delta) in act_map {
                        if !act_delta.is_zero() {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "deleted transaction '{}' must net to 0 on pool '{pool_id}', actual {act_delta}",
                                    tx.id
                                ),
                            ));
                        }
                    }
                }
                continue;
            }
            let mut expected: HashMap<&str, Money> = HashMap::new();
            match tx.kind {
                TransactionKind::Expense => {
                    if let Some(links) = expense_links_by_expense.get(tx.id.as_str()) {
                        for link in links {
                            if let Some(budget) = budget_by_id.get(link.budget_id.as_str()) {
                                match link.deducted_amount.checked_neg() {
                                    Ok(neg) => {
                                        let entry = expected
                                            .entry(budget.pool_id.as_str())
                                            .or_insert(Money::ZERO);
                                        match entry.checked_add(neg) {
                                            Ok(sum) => *entry = sum,
                                            Err(err) => violations.push(InvariantViolation::new(
                                                err.code(),
                                                err.to_string(),
                                            )),
                                        }
                                    }
                                    Err(err) => violations
                                        .push(InvariantViolation::new(err.code(), err.to_string())),
                                }
                            }
                        }
                    }
                }
                TransactionKind::Income => {
                    if let Some(allocs) = income_allocs_by_income.get(tx.id.as_str()) {
                        for alloc in allocs {
                            let entry = expected
                                .entry(alloc.target_pool_id.as_str())
                                .or_insert(Money::ZERO);
                            match entry.checked_add(alloc.amount) {
                                Ok(sum) => *entry = sum,
                                Err(err) => violations
                                    .push(InvariantViolation::new(err.code(), err.to_string())),
                            }
                        }
                    }
                }
                TransactionKind::Refund => {
                    if let Some(orig_id) = tx.original_expense_id.as_deref() {
                        if let Some(orig) = tx_by_id.get(orig_id) {
                            if orig.kind == TransactionKind::Expense && orig.deleted_at.is_none() {
                                if let Some(links) = expense_links_by_expense.get(orig_id) {
                                    for link in links {
                                        if let Some(budget) =
                                            budget_by_id.get(link.budget_id.as_str())
                                        {
                                            let entry = expected
                                                .entry(budget.pool_id.as_str())
                                                .or_insert(Money::ZERO);
                                            match entry.checked_add(tx.amount) {
                                                Ok(sum) => *entry = sum,
                                                Err(err) => {
                                                    violations.push(InvariantViolation::new(
                                                        err.code(),
                                                        err.to_string(),
                                                    ))
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let actual = actual_postings_by_tx.get(tx.id.as_str());
            for (pool_id, exp_delta) in &expected {
                let act_delta = actual
                    .and_then(|m| m.get(pool_id))
                    .copied()
                    .unwrap_or(Money::ZERO);
                if act_delta != *exp_delta {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "transaction '{}' posting mismatch on pool '{pool_id}': expected {exp_delta}, actual {act_delta}",
                            tx.id
                        ),
                    ));
                }
            }
            if let Some(act_map) = actual {
                for (pool_id, act_delta) in act_map {
                    if !expected.contains_key(pool_id) && !act_delta.is_zero() {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "transaction '{}' has unexpected posting on pool '{pool_id}': {act_delta}",
                                tx.id
                            ),
                        ));
                    }
                }
            }
        }

        // 7. Lots and movements integrity (O(L + M))
        let mut lot_by_id = HashMap::with_capacity(snapshot.fund_lots.len());
        for lot in &snapshot.fund_lots {
            if lot_by_id.insert(lot.id.as_str(), lot).is_some() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate fund_lot id '{}'", lot.id),
                ));
            }
            if !lot.initial_amount.is_positive() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("fund_lot '{}' must have initial_amount > 0", lot.id),
                ));
            }
            if !pool_by_id.contains_key(lot.pool_id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::POOL_NOT_FOUND,
                    format!(
                        "fund_lot '{}' references missing pool '{}'",
                        lot.id, lot.pool_id
                    ),
                ));
            }
        }

        let mut mv_by_id: HashMap<&str, &LotMovement> =
            HashMap::with_capacity(snapshot.lot_movements.len());
        let mut init_movement_counts: HashMap<&str, usize> = HashMap::new();
        let mut transfer_out_settled: HashMap<&str, Money> = HashMap::new();
        let mut deficit_by_pool: HashMap<&str, Money> = HashMap::new();
        for mv in &snapshot.lot_movements {
            if mv_by_id.insert(mv.id.as_str(), mv).is_some() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate lot_movement id '{}'", mv.id),
                ));
            }
            if !mv.amount.is_positive() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("lot_movement '{}' must have amount > 0", mv.id),
                ));
            }
            if !pool_by_id.contains_key(mv.pool_id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::POOL_NOT_FOUND,
                    format!(
                        "lot_movement '{}' references missing pool '{}'",
                        mv.id, mv.pool_id
                    ),
                ));
            }
            if mv.kind.is_pool_deficit_kind() {
                if mv.lot_id.is_some() {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "pool deficit/compensate movement '{}' must not set lot_id",
                            mv.id
                        ),
                    ));
                }
                let entry = deficit_by_pool
                    .entry(mv.pool_id.as_str())
                    .or_insert(Money::ZERO);
                let next = if mv.kind == LotMovementKind::Deficit {
                    entry.checked_add(mv.amount)
                } else {
                    entry.checked_sub(mv.amount)
                };
                match next {
                    Ok(v) => *entry = v,
                    Err(err) => {
                        violations.push(InvariantViolation::new(err.code(), err.to_string()))
                    }
                }
            } else if let Some(lot_id) = mv.lot_id.as_deref() {
                match lot_by_id.get(lot_id) {
                    Some(lot) => {
                        if lot.pool_id != mv.pool_id {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "lot_movement '{}' pool '{}' mismatches lot '{}' pool '{}'",
                                    mv.id, mv.pool_id, lot.id, lot.pool_id
                                ),
                            ));
                        }
                        if matches!(
                            mv.kind,
                            LotMovementKind::Issue | LotMovementKind::TransferIn
                        ) {
                            *init_movement_counts.entry(lot_id).or_insert(0) += 1;
                            if mv.amount != lot.initial_amount {
                                violations.push(InvariantViolation::new(
                                    codes::INVARIANT_VIOLATION,
                                    format!(
                                        "lot '{}' initial movement '{}' amount {} != initial_amount {}",
                                        lot.id, mv.id, mv.amount, lot.initial_amount
                                    ),
                                ));
                            }
                        }
                    }
                    None => violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!("lot_movement '{}' references missing lot '{lot_id}'", mv.id),
                    )),
                }
            } else {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "lot_movement '{}' of kind '{}' requires lot_id",
                        mv.id,
                        mv.kind.as_str()
                    ),
                ));
            }
        }

        // 7b. Provenance DAG integrity (parent_lot_id & source_movement_id acyclicity + monotonicity)
        if let Err(err) = validate_provenance_dag(&snapshot.fund_lots, &snapshot.lot_movements) {
            violations.push(InvariantViolation::new(err.code(), err.to_string()));
        }

        // 7c. Exact release, directed compensate, and transfer conservation checks
        for mv in &snapshot.lot_movements {
            match mv.kind {
                LotMovementKind::Release => match mv.source_movement_id.as_deref() {
                    None => violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!("release movement '{}' must specify source_movement_id", mv.id),
                    )),
                    Some(src_id) => match mv_by_id.get(src_id) {
                        Some(src)
                            if src.kind == LotMovementKind::Consume
                                && src.pool_id == mv.pool_id
                                && src.lot_id == mv.lot_id => {}
                        Some(src) => violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "release '{}' source '{}' must be matching consume on same pool/lot (got kind={})",
                                mv.id,
                                src_id,
                                src.kind.as_str()
                            ),
                        )),
                        None => violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "release '{}' references missing source movement '{src_id}'",
                                mv.id
                            ),
                        )),
                    },
                },
                LotMovementKind::TransferIn => match mv.source_movement_id.as_deref() {
                    None => violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "transferIn movement '{}' must specify source_movement_id",
                            mv.id
                        ),
                    )),
                    Some(src_id) => match mv_by_id.get(src_id) {
                        Some(src)
                            if src.kind == LotMovementKind::TransferOut
                                && src.operation_id == mv.operation_id =>
                        {
                            if let Some(child_id) = mv.lot_id.as_deref() {
                                if let Some(child) = lot_by_id.get(child_id) {
                                    if child.parent_lot_id != src.lot_id {
                                        violations.push(InvariantViolation::new(
                                            codes::INVARIANT_VIOLATION,
                                            format!(
                                                "transferIn lot '{}' parent_lot_id {:?} must equal transferOut lot {:?}",
                                                child.id, child.parent_lot_id, src.lot_id
                                            ),
                                        ));
                                    }
                                }
                            }
                            let entry = transfer_out_settled.entry(src_id).or_insert(Money::ZERO);
                            match entry.checked_add(mv.amount) {
                                Ok(sum) => *entry = sum,
                                Err(err) => violations
                                    .push(InvariantViolation::new(err.code(), err.to_string())),
                            }
                        }
                        Some(_) => violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "transferIn '{}' source '{src_id}' must be same-operation transferOut",
                                mv.id
                            ),
                        )),
                        None => violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "transferIn '{}' references missing source movement '{src_id}'",
                                mv.id
                            ),
                        )),
                    },
                },
                LotMovementKind::Compensate => {
                    if let Some(src_id) = mv.source_movement_id.as_deref() {
                        match mv_by_id.get(src_id) {
                            Some(src)
                                if src.kind == LotMovementKind::Deficit
                                    && src.pool_id == mv.pool_id => {}
                            Some(src)
                                if src.kind == LotMovementKind::TransferOut
                                    && src.operation_id == mv.operation_id =>
                            {
                                let entry =
                                    transfer_out_settled.entry(src_id).or_insert(Money::ZERO);
                                match entry.checked_add(mv.amount) {
                                    Ok(sum) => *entry = sum,
                                    Err(err) => violations
                                        .push(InvariantViolation::new(err.code(), err.to_string())),
                                }
                            }
                            Some(src) => violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "compensate '{}' source '{src_id}' must be same-pool deficit or same-operation transferOut (got {})",
                                    mv.id,
                                    src.kind.as_str()
                                ),
                            )),
                            None => violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "compensate '{}' references missing source movement '{src_id}'",
                                    mv.id
                                ),
                            )),
                        }
                    }
                }
                _ => {}
            }
        }

        // Duplicate / over-release guard
        match compute_released_by_consume(&snapshot.lot_movements) {
            Ok(released_map) => {
                for (src_id, released) in released_map {
                    if let Some(src) = mv_by_id.get(src_id) {
                        if src.kind == LotMovementKind::Consume && released > src.amount {
                            violations.push(InvariantViolation::new(
                                codes::DUPLICATE_RELEASE,
                                format!(
                                    "consume movement '{src_id}' over-released: released {} > consumed {}",
                                    released, src.amount
                                ),
                            ));
                        }
                    }
                }
            }
            Err(err) => violations.push(InvariantViolation::new(err.code(), err.to_string())),
        }

        // Directed deficit compensation bound check
        match compute_compensated_by_deficit(&snapshot.lot_movements) {
            Ok(comp_map) => {
                for (src_id, compensated) in comp_map {
                    if let Some(src) = mv_by_id.get(src_id) {
                        if src.kind == LotMovementKind::Deficit && compensated > src.amount {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "deficit movement '{src_id}' over-compensated: {} > {}",
                                    compensated, src.amount
                                ),
                            ));
                        }
                    }
                }
            }
            Err(err) => violations.push(InvariantViolation::new(err.code(), err.to_string())),
        }

        // TransferOut conservation: SUM(transferIn + compensate with source=mo) == mo.amount
        for mv in &snapshot.lot_movements {
            if mv.kind == LotMovementKind::TransferOut {
                let settled = transfer_out_settled
                    .get(mv.id.as_str())
                    .copied()
                    .unwrap_or(Money::ZERO);
                if settled != mv.amount {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "transferOut movement '{}' conservation failed: out {} != settled {}",
                            mv.id, mv.amount, settled
                        ),
                    ));
                }
            }
        }

        // Single-pass lot remainings (O(L + M))
        let mut remaining_by_pool: HashMap<&str, Money> = HashMap::new();
        match compute_all_lot_remainings(&snapshot.fund_lots, &snapshot.lot_movements) {
            Ok(lot_remainings) => {
                for lot in &snapshot.fund_lots {
                    let init_count = init_movement_counts
                        .get(lot.id.as_str())
                        .copied()
                        .unwrap_or(0);
                    if init_count != 1 {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "lot '{}' expected exactly 1 issue/transferIn movement, found {init_count}",
                                lot.id
                            ),
                        ));
                    }
                    let remaining = lot_remainings
                        .get(lot.id.as_str())
                        .copied()
                        .unwrap_or(Money::ZERO);
                    if remaining.is_negative() || remaining > lot.initial_amount {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "lot '{}' remaining {} out of bounds [0, {}]",
                                lot.id, remaining, lot.initial_amount
                            ),
                        ));
                    }
                    let entry = remaining_by_pool
                        .entry(lot.pool_id.as_str())
                        .or_insert(Money::ZERO);
                    match entry.checked_add(remaining) {
                        Ok(sum) => *entry = sum,
                        Err(err) => {
                            violations.push(InvariantViolation::new(err.code(), err.to_string()))
                        }
                    }
                }
            }
            Err(err) => violations.push(InvariantViolation::new(err.code(), err.to_string())),
        }

        // 8. Pool conservation identity: balance == sum(lot_remaining) - pool_deficit
        //    and savings/unallocated balance >= 0 & deficit == 0 (single-pass balances)
        let mut balance_by_pool: HashMap<&str, Money> =
            HashMap::with_capacity(snapshot.pools.len());
        for posting in &snapshot.postings {
            let entry = balance_by_pool
                .entry(posting.pool_id.as_str())
                .or_insert(Money::ZERO);
            match entry.checked_add(posting.delta) {
                Ok(sum) => *entry = sum,
                Err(err) => violations.push(InvariantViolation::new(err.code(), err.to_string())),
            }
        }

        for pool in &snapshot.pools {
            let balance = balance_by_pool
                .get(pool.id.as_str())
                .copied()
                .unwrap_or(Money::ZERO);
            let deficit = deficit_by_pool
                .get(pool.id.as_str())
                .copied()
                .unwrap_or(Money::ZERO);
            if deficit.is_negative() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("pool '{}' deficit must be >= 0, got {}", pool.id, deficit),
                ));
            }
            if matches!(pool.kind, PoolKind::Savings | PoolKind::Unallocated) {
                if balance.is_negative() {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "{} pool '{}' balance must be >= 0, got {}",
                            pool.kind.as_str(),
                            pool.id,
                            balance
                        ),
                    ));
                }
                if !deficit.is_zero() {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "{} pool '{}' deficit must be 0, got {}",
                            pool.kind.as_str(),
                            pool.id,
                            deficit
                        ),
                    ));
                }
            }
            let total_lot_remaining = remaining_by_pool
                .get(pool.id.as_str())
                .copied()
                .unwrap_or(Money::ZERO);
            if total_lot_remaining.is_positive() && deficit.is_positive() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "pool '{}' must not hold both positive lot_remaining {} and positive deficit {}",
                        pool.id, total_lot_remaining, deficit
                    ),
                ));
            }
            match total_lot_remaining.checked_sub(deficit) {
                Ok(expected) if expected != balance => {
                    violations.push(InvariantViolation::new(
                        codes::INVARIANT_VIOLATION,
                        format!(
                            "pool '{}' conservation failed: balance {} != lot_remaining {} - deficit {}",
                            pool.id, balance, total_lot_remaining, deficit
                        ),
                    ));
                }
                Ok(_) => {}
                Err(err) => violations.push(InvariantViolation::new(err.code(), err.to_string())),
            }
        }

        // 9. budget_settlements integrity
        let mut seen_settlement_keys: HashSet<(&str, u32)> =
            HashSet::with_capacity(snapshot.budget_settlements.len());
        let mut seen_settlement_ids: HashSet<&str> =
            HashSet::with_capacity(snapshot.budget_settlements.len());
        for s in &snapshot.budget_settlements {
            if !seen_settlement_ids.insert(s.id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate budget_settlement id '{}'", s.id),
                ));
            }
            if !seen_settlement_keys.insert((s.budget_id.as_str(), s.lifecycle_generation)) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "duplicate budget_settlement for ({}, gen={})",
                        s.budget_id, s.lifecycle_generation
                    ),
                ));
            }
            if s.target_amount.is_negative() || s.carried_amount.is_negative() {
                violations.push(InvariantViolation::new(
                    codes::INVALID_AMOUNT,
                    format!("budget_settlement '{}' amounts must be >= 0", s.id),
                ));
            }
            match budget_by_id.get(s.budget_id.as_str()) {
                None => violations.push(InvariantViolation::new(
                    codes::BUDGET_NOT_FOUND,
                    format!(
                        "budget_settlement '{}' references missing budget '{}'",
                        s.id, s.budget_id
                    ),
                )),
                Some(budget) => {
                    if s.lifecycle_generation < 1
                        || s.lifecycle_generation > budget.lifecycle_generation
                    {
                        violations.push(InvariantViolation::new(
                            codes::INVARIANT_VIOLATION,
                            format!(
                                "budget_settlement '{}' generation {} out of range [1, {}]",
                                s.id, s.lifecycle_generation, budget.lifecycle_generation
                            ),
                        ));
                    } else if s.lifecycle_generation < budget.lifecycle_generation {
                        if !s.carried_amount.is_zero() {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "superseded budget_settlement '{}' (gen {} < {}) must have carried_amount == 0, got {}",
                                    s.id, s.lifecycle_generation, budget.lifecycle_generation, s.carried_amount
                                ),
                            ));
                        }
                    } else if budget.status != BudgetStatus::Deleted {
                        if s.carried_amount != s.target_amount {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "current budget_settlement '{}' carried {} != target {}",
                                    s.id, s.carried_amount, s.target_amount
                                ),
                            ));
                        }
                        let bal = balance_by_pool
                            .get(budget.pool_id.as_str())
                            .copied()
                            .unwrap_or(Money::ZERO);
                        if bal.is_positive() {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "settled budget '{}' pool '{}' must have balance <= 0, got {}",
                                    budget.id, budget.pool_id, bal
                                ),
                            ));
                        }
                        if s.carried_amount.is_positive() && !bal.is_zero() {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "settled budget '{}' with carried {} must have balance == 0, got {}",
                                    budget.id, s.carried_amount, bal
                                ),
                            ));
                        }
                    }
                }
            }
        }

        // 10. trash_groups integrity
        let mut seen_group_ids: HashSet<&str> = HashSet::with_capacity(snapshot.trash_groups.len());
        let mut seen_trashed_txs: HashSet<&str> = HashSet::new();
        let mut seen_trashed_budgets: HashSet<&str> = HashSet::new();
        for g in &snapshot.trash_groups {
            if !seen_group_ids.insert(g.group_id.as_str()) {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("duplicate trash_group id '{}'", g.group_id),
                ));
            }
            if g.members.is_empty() {
                violations.push(InvariantViolation::new(
                    codes::INVARIANT_VIOLATION,
                    format!("trash_group '{}' must not be empty", g.group_id),
                ));
            }
            if g.purge_after < g.deleted_at {
                violations.push(InvariantViolation::new(
                    codes::INVALID_DATE,
                    format!("trash_group '{}' has purge_after < deleted_at", g.group_id),
                ));
            }
            for member in &g.members {
                match member.kind {
                    TrashMemberKind::Transaction => {
                        if !seen_trashed_txs.insert(member.id.as_str()) {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "transaction '{}' appears in multiple trash groups",
                                    member.id
                                ),
                            ));
                        }
                        match tx_by_id.get(member.id.as_str()) {
                            Some(tx) if tx.deleted_at.is_some() => {}
                            Some(_) => violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "trash_group '{}' references non-deleted transaction '{}'",
                                    g.group_id, member.id
                                ),
                            )),
                            None => violations.push(InvariantViolation::new(
                                codes::TRANSACTION_NOT_FOUND,
                                format!(
                                    "trash_group '{}' references missing transaction '{}'",
                                    g.group_id, member.id
                                ),
                            )),
                        }
                    }
                    TrashMemberKind::Budget => {
                        if !seen_trashed_budgets.insert(member.id.as_str()) {
                            violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!("budget '{}' appears in multiple trash groups", member.id),
                            ));
                        }
                        match budget_by_id.get(member.id.as_str()) {
                            Some(b) if b.status == BudgetStatus::Deleted => {}
                            Some(_) => violations.push(InvariantViolation::new(
                                codes::INVARIANT_VIOLATION,
                                format!(
                                    "trash_group '{}' references non-deleted budget '{}'",
                                    g.group_id, member.id
                                ),
                            )),
                            None => violations.push(InvariantViolation::new(
                                codes::BUDGET_NOT_FOUND,
                                format!(
                                    "trash_group '{}' references missing budget '{}'",
                                    g.group_id, member.id
                                ),
                            )),
                        }
                    }
                }
            }
        }

        violations
    }

    pub fn validate_snapshot(snapshot: &LedgerSnapshot) -> Result<(), CoreError> {
        let violations = Self::check_snapshot(snapshot);
        if let Some(first) = violations.first() {
            return Err(CoreError::invariant(first.code, first.message.clone()));
        }
        Ok(())
    }

    pub fn validate_plan_on_snapshot(
        snapshot: &LedgerSnapshot,
        plan: &ChangePlan,
    ) -> Result<LedgerSnapshot, CoreError> {
        Self::validate_plan_into_snapshot(snapshot.clone(), plan)
    }

    pub fn validate_plan_into_snapshot(
        snapshot: LedgerSnapshot,
        plan: &ChangePlan,
    ) -> Result<LedgerSnapshot, CoreError> {
        let next = snapshot.into_apply_plan(plan)?;
        Self::validate_snapshot(&next)?;

        // Verify plan cannot suppress overdraft confirmation when debiting a budget into negative balance.
        if !plan.requires_confirmation && !plan.postings_to_add.is_empty() {
            let mut plan_delta_by_pool: HashMap<&str, Money> = HashMap::new();
            for post in &plan.postings_to_add {
                let entry = plan_delta_by_pool
                    .entry(post.pool_id.as_str())
                    .or_insert(Money::ZERO);
                *entry = entry.checked_add(post.delta)?;
            }
            let debited_budget_pools: HashSet<&str> = next
                .pools
                .iter()
                .filter(|p| {
                    p.kind == PoolKind::Budget
                        && plan_delta_by_pool
                            .get(p.id.as_str())
                            .is_some_and(|d| d.is_negative())
                })
                .map(|p| p.id.as_str())
                .collect();
            if !debited_budget_pools.is_empty() {
                let mut balance_by_pool: HashMap<&str, Money> = HashMap::new();
                for post in &next.postings {
                    if debited_budget_pools.contains(post.pool_id.as_str()) {
                        let entry = balance_by_pool
                            .entry(post.pool_id.as_str())
                            .or_insert(Money::ZERO);
                        *entry = entry.checked_add(post.delta)?;
                    }
                }
                for pool_id in debited_budget_pools {
                    let balance = balance_by_pool.get(pool_id).copied().unwrap_or(Money::ZERO);
                    if balance.is_negative() {
                        return Err(CoreError::validation(
                            codes::CONFIRMATION_REQUIRED,
                            format!(
                                "plan debits budget pool '{pool_id}' into negative balance {balance} without requires_confirmation"
                            ),
                        ));
                    }
                }
            }
        }

        Ok(next)
    }
}
