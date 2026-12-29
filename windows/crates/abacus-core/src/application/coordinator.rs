use std::sync::{Mutex, MutexGuard};

use crate::application::store_port::{CommitResult, ExecuteOrPrepareResult, LedgerStore};
use crate::domain::change_plan::{
    ChangePlan, LedgerSnapshot, PlanWarning, RecurringOccurrencePlanAction,
};
use crate::domain::date::LedgerDate;
use crate::domain::impact::{
    fingerprint_create_budget, fingerprint_create_category, fingerprint_delete_category,
    fingerprint_record_expense, fingerprint_record_income, fingerprint_record_refund,
    fingerprint_recover_funds, fingerprint_rename_category, fingerprint_transfer_funds,
    fingerprint_update_budget, CreateBudgetInput, CreateCategoryInput, DeleteCategoryInput,
    ImpactPlanner, RecordExpenseInput, RecordIncomeInput, RecordRefundInput, RecoverFundsInput,
    RenameCategoryInput, TransferFundsInput, UpdateBudgetInput,
};
use crate::domain::lifecycle::{
    fingerprint_archive_budget, fingerprint_attach_expenses, fingerprint_extend_budget,
    fingerprint_purge_trash_group, fingerprint_restore_trash_group,
    fingerprint_retroactive_expense, fingerprint_soft_delete_budget, fingerprint_soft_delete_tx,
    fingerprint_update_transaction, ArchiveBudgetInput, AttachExpensesToBudgetInput,
    ExtendBudgetInput, PurgeTrashGroupInput, RestoreTrashGroupInput, RetroactiveExpenseInput,
    SoftDeleteBudgetInput, SoftDeleteTransactionInput, UpdateTransactionInput,
};
use crate::errors::{codes, CoreError, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerCommand {
    CreateCategory(CreateCategoryInput),
    RenameCategory(RenameCategoryInput),
    DeleteCategory(DeleteCategoryInput),
    CreateBudget {
        input: CreateBudgetInput,
        today: LedgerDate,
    },
    UpdateBudget {
        input: UpdateBudgetInput,
        today: LedgerDate,
    },
    ArchiveBudget(ArchiveBudgetInput),
    ExtendBudget(ExtendBudgetInput),
    AttachExpensesToBudget(AttachExpensesToBudgetInput),
    RecordExpense(RecordExpenseInput),
    RecordExpenseRetroactive(RetroactiveExpenseInput),
    RecordIncome(RecordIncomeInput),
    RecordRefund(RecordRefundInput),
    UpdateTransaction(UpdateTransactionInput),
    SoftDeleteTransaction(SoftDeleteTransactionInput),
    SoftDeleteBudget(SoftDeleteBudgetInput),
    RestoreTrashGroup(RestoreTrashGroupInput),
    PurgeTrashGroup(PurgeTrashGroupInput),
    TransferFunds(TransferFundsInput),
    RecoverFunds(RecoverFundsInput),
}

impl LedgerCommand {
    pub const fn command_kind(&self) -> &'static str {
        match self {
            Self::CreateCategory(_) => "create_category",
            Self::RenameCategory(_) => "rename_category",
            Self::DeleteCategory(_) => "delete_category",
            Self::CreateBudget { .. } => "create_budget",
            Self::UpdateBudget { .. } => "update_budget",
            Self::ArchiveBudget(_) => "archive_budget",
            Self::ExtendBudget(_) => "extend_budget",
            Self::AttachExpensesToBudget(_) => "attach_expenses_to_budget",
            Self::RecordExpense(_) => "record_expense",
            Self::RecordExpenseRetroactive(_) => "record_expense_retroactive",
            Self::RecordIncome(_) => "record_income",
            Self::RecordRefund(_) => "record_refund",
            Self::UpdateTransaction(_) => "update_transaction",
            Self::SoftDeleteTransaction(_) => "soft_delete_transaction",
            Self::SoftDeleteBudget(_) => "soft_delete_budget",
            Self::RestoreTrashGroup(_) => "restore_trash_group",
            Self::PurgeTrashGroup(_) => "purge_trash_group",
            Self::TransferFunds(_) => "transfer_funds",
            Self::RecoverFunds(_) => "recover_funds",
        }
    }

    pub const fn recorded_at(&self) -> i64 {
        match self {
            Self::CreateCategory(input) => input.recorded_at,
            Self::RenameCategory(input) => input.recorded_at,
            Self::DeleteCategory(input) => input.deleted_at,
            Self::CreateBudget { input, .. } => input.recorded_at,
            Self::UpdateBudget { input, .. } => input.recorded_at,
            Self::ArchiveBudget(input) => input.recorded_at,
            Self::ExtendBudget(input) => input.recorded_at,
            Self::AttachExpensesToBudget(input) => input.recorded_at,
            Self::RecordExpense(input) => input.timestamps.recorded_at,
            Self::RecordExpenseRetroactive(input) => input.expense.timestamps.recorded_at,
            Self::RecordIncome(input) => input.timestamps.recorded_at,
            Self::RecordRefund(input) => input.timestamps.recorded_at,
            Self::UpdateTransaction(input) => input.recorded_at,
            Self::SoftDeleteTransaction(input) => input.deleted_at,
            Self::SoftDeleteBudget(input) => input.deleted_at,
            Self::RestoreTrashGroup(input) => input.recorded_at,
            Self::PurgeTrashGroup(input) => input.purged_at,
            Self::TransferFunds(input) => input.recorded_at,
            Self::RecoverFunds(input) => input.recorded_at,
        }
    }

    pub fn command_fingerprint(&self) -> String {
        match self {
            Self::CreateCategory(input) => fingerprint_create_category(input),
            Self::RenameCategory(input) => fingerprint_rename_category(input),
            Self::DeleteCategory(input) => fingerprint_delete_category(input),
            Self::CreateBudget { input, .. } => fingerprint_create_budget(input),
            Self::UpdateBudget { input, .. } => fingerprint_update_budget(input),
            Self::ArchiveBudget(input) => fingerprint_archive_budget(input),
            Self::ExtendBudget(input) => fingerprint_extend_budget(input),
            Self::AttachExpensesToBudget(input) => fingerprint_attach_expenses(input),
            Self::RecordExpense(input) => fingerprint_record_expense(input),
            Self::RecordExpenseRetroactive(input) => fingerprint_retroactive_expense(input),
            Self::RecordIncome(input) => fingerprint_record_income(input),
            Self::RecordRefund(input) => fingerprint_record_refund(input),
            Self::UpdateTransaction(input) => fingerprint_update_transaction(input),
            Self::SoftDeleteTransaction(input) => fingerprint_soft_delete_tx(input),
            Self::SoftDeleteBudget(input) => fingerprint_soft_delete_budget(input),
            Self::RestoreTrashGroup(input) => fingerprint_restore_trash_group(input),
            Self::PurgeTrashGroup(input) => fingerprint_purge_trash_group(input),
            Self::TransferFunds(input) => fingerprint_transfer_funds(input),
            Self::RecoverFunds(input) => fingerprint_recover_funds(input),
        }
    }

    pub fn plan_on(&self, snapshot: &LedgerSnapshot) -> Result<ChangePlan, CoreError> {
        match self {
            Self::CreateCategory(input) => ImpactPlanner::plan_create_category(snapshot, input),
            Self::RenameCategory(input) => ImpactPlanner::plan_rename_category(snapshot, input),
            Self::DeleteCategory(input) => ImpactPlanner::plan_delete_category(snapshot, input),
            Self::CreateBudget { input, today } => {
                ImpactPlanner::plan_create_budget(snapshot, input, *today)
            }
            Self::UpdateBudget { input, today } => {
                ImpactPlanner::plan_update_budget(snapshot, input, *today)
            }
            Self::ArchiveBudget(input) => ImpactPlanner::plan_archive_budget(snapshot, input),
            Self::ExtendBudget(input) => ImpactPlanner::plan_extend_budget(snapshot, input),
            Self::AttachExpensesToBudget(input) => {
                ImpactPlanner::plan_attach_expenses_to_budget(snapshot, input)
            }
            Self::RecordExpense(input) => ImpactPlanner::plan_record_expense(snapshot, input),
            Self::RecordExpenseRetroactive(input) => {
                ImpactPlanner::plan_record_expense_retroactive(snapshot, input)
            }
            Self::RecordIncome(input) => ImpactPlanner::plan_record_income(snapshot, input),
            Self::RecordRefund(input) => ImpactPlanner::plan_record_refund(snapshot, input),
            Self::UpdateTransaction(input) => {
                ImpactPlanner::plan_update_transaction(snapshot, input)
            }
            Self::SoftDeleteTransaction(input) => {
                ImpactPlanner::plan_soft_delete_transaction(snapshot, input)
            }
            Self::SoftDeleteBudget(input) => {
                ImpactPlanner::plan_soft_delete_budget(snapshot, input)
            }
            Self::RestoreTrashGroup(input) => {
                ImpactPlanner::plan_restore_trash_group(snapshot, input)
            }
            Self::PurgeTrashGroup(input) => ImpactPlanner::plan_purge_trash_group(snapshot, input),
            Self::TransferFunds(input) => ImpactPlanner::plan_transfer_funds(snapshot, input),
            Self::RecoverFunds(input) => ImpactPlanner::plan_recover_funds(snapshot, input),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedPlan {
    command_kind: &'static str,
    recorded_at: i64,
    plan: ChangePlan,
}

impl PreparedPlan {
    pub const fn new(command_kind: &'static str, recorded_at: i64, plan: ChangePlan) -> Self {
        Self {
            command_kind,
            recorded_at,
            plan,
        }
    }

    pub const fn command_kind(&self) -> &'static str {
        self.command_kind
    }

    pub const fn recorded_at(&self) -> i64 {
        self.recorded_at
    }

    pub fn plan(&self) -> &ChangePlan {
        &self.plan
    }

    pub fn requires_confirmation(&self) -> bool {
        self.plan.requires_confirmation
    }

    pub fn expected_revision(&self) -> u64 {
        self.plan.expected_revision
    }

    pub fn warnings(&self) -> &[PlanWarning] {
        &self.plan.warnings
    }

    pub fn with_recurring_occurrence_action(
        mut self,
        action: RecurringOccurrencePlanAction,
    ) -> Self {
        self.plan.recurring_occurrence_action = Some(action);
        self
    }
}

/// Serialized write barrier enforcing locked-state rejection, `prepare -> commit`,
/// explicit overdraft confirmation, and idempotent plan submission.
pub struct LedgerCoordinator<S: LedgerStore> {
    inner: Mutex<Option<S>>,
}

impl<S: LedgerStore> LedgerCoordinator<S> {
    pub fn new_unlocked(store: S) -> Self {
        Self {
            inner: Mutex::new(Some(store)),
        }
    }

    pub fn new_locked() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    fn acquire(&self) -> Result<MutexGuard<'_, Option<S>>, CoreError> {
        self.inner
            .lock()
            .map_err(|_| CoreError::Storage("ledger coordinator lock poisoned".to_owned()))
    }

    fn require_store(guard: &mut Option<S>) -> Result<&mut S, CoreError> {
        guard
            .as_mut()
            .ok_or_else(|| CoreError::coded(ErrorCode::DatabaseLocked, "database is locked"))
    }

    pub fn unlock(&self, store: S) -> Result<(), CoreError> {
        let mut guard = self.acquire()?;
        *guard = Some(store);
        Ok(())
    }

    /// Immediately drops the active store/connection on lock.
    pub fn lock(&self) -> Result<(), CoreError> {
        let mut guard = self.acquire()?;
        *guard = None;
        Ok(())
    }

    pub fn is_unlocked(&self) -> Result<bool, CoreError> {
        let guard = self.acquire()?;
        Ok(guard.is_some())
    }

    pub fn into_inner(self) -> Result<Option<S>, CoreError> {
        self.inner
            .into_inner()
            .map_err(|_| CoreError::Storage("ledger coordinator lock poisoned".to_owned()))
    }

    pub fn snapshot(&self) -> Result<LedgerSnapshot, CoreError> {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        store.load_snapshot()
    }

    pub fn current_revision(&self) -> Result<u64, CoreError> {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        store.current_revision()
    }

    /// Execute a closure against the active store while holding the coordinator lock.
    /// Returns `DATABASE_LOCKED` immediately if the session is locked.
    pub fn with_store<T, F>(&self, f: F) -> Result<T, CoreError>
    where
        F: FnOnce(&mut S) -> Result<T, CoreError>,
    {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        f(store)
    }

    /// Read-only preview phase: validates unlocked state and compiles a `ChangePlan` with zero writes.
    pub fn prepare(&self, command: &LedgerCommand) -> Result<PreparedPlan, CoreError> {
        self.prepare_at_revision(command, None)
    }

    /// Read-only preview phase with optional optimistic revision pinning.
    /// Returns `STALE_PLAN` immediately if `expected_revision` differs from current ledger revision.
    pub fn prepare_at_revision(
        &self,
        command: &LedgerCommand,
        expected_revision: Option<u64>,
    ) -> Result<PreparedPlan, CoreError> {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        let snapshot = store.load_snapshot()?;
        if let Some(expected) = expected_revision {
            if snapshot.revision != expected {
                return Err(CoreError::coded(
                    ErrorCode::StalePlan,
                    format!("expected revision {expected}, actual {}", snapshot.revision),
                ));
            }
        }
        let plan = command.plan_on(&snapshot)?;
        Ok(PreparedPlan {
            command_kind: command.command_kind(),
            recorded_at: command.recorded_at(),
            plan,
        })
    }

    /// Commit phase: validates unlocked state first, then idempotency key and confirmation flag,
    /// and persists atomically.
    pub fn commit(
        &self,
        prepared: &PreparedPlan,
        idempotency_key: &str,
        confirmed: bool,
    ) -> Result<CommitResult, CoreError> {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        let trimmed_key = validate_idempotency_key(idempotency_key)?;
        if (prepared.plan.requires_confirmation || !prepared.plan.warnings.is_empty()) && !confirmed
        {
            return Err(CoreError::validation(
                codes::CONFIRMATION_REQUIRED,
                "plan requires explicit user confirmation before commit",
            ));
        }
        store.commit_plan(
            &prepared.plan,
            prepared.command_kind,
            trimmed_key,
            prepared.recorded_at,
        )
    }

    /// Single-lock convenience path: unlocked check -> idempotency check -> `prepare` -> confirmation check -> `commit`.
    pub fn execute(
        &self,
        command: &LedgerCommand,
        idempotency_key: &str,
        confirmed: bool,
    ) -> Result<CommitResult, CoreError> {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        let trimmed_key = validate_idempotency_key(idempotency_key)?;
        store.execute_command(command, trimmed_key, confirmed)
    }

    /// Single-snapshot interactive save path (H5): commits directly when no confirmation is needed,
    /// otherwise returns `NeedsConfirmation` with a `PreparedPlan` and zero writes.
    pub fn execute_or_prepare(
        &self,
        command: &LedgerCommand,
        idempotency_key: &str,
    ) -> Result<ExecuteOrPrepareResult, CoreError> {
        self.execute_or_prepare_at_revision(command, idempotency_key, None)
    }

    /// Single-snapshot interactive save path with optional optimistic revision pinning (H5 + W04).
    pub fn execute_or_prepare_at_revision(
        &self,
        command: &LedgerCommand,
        idempotency_key: &str,
        expected_revision: Option<u64>,
    ) -> Result<ExecuteOrPrepareResult, CoreError> {
        let mut guard = self.acquire()?;
        let store = Self::require_store(&mut guard)?;
        let trimmed_key = validate_idempotency_key(idempotency_key)?;
        store.execute_or_prepare_at_revision(command, trimmed_key, expected_revision)
    }
}

fn validate_idempotency_key(idempotency_key: &str) -> Result<&str, CoreError> {
    let trimmed = idempotency_key.trim();
    if trimmed.is_empty() {
        return Err(CoreError::validation(
            codes::EMPTY_IDEMPOTENCY_KEY,
            "idempotency key must not be empty",
        ));
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::domain::date::{DateRange, LedgerDate, TransactionTimestamps};
    use crate::domain::impact::IncomeAllocationInput;
    use crate::domain::invariants::LedgerInvariants;
    use crate::domain::money::Money;
    use crate::domain::transaction::Category;

    struct MockStore {
        snapshot: LedgerSnapshot,
        operations: HashMap<String, (String, String, u64)>,
    }

    impl MockStore {
        fn new() -> Self {
            let mut snapshot = LedgerSnapshot::new_empty("pool-savings", "pool-unallocated");
            snapshot.categories.push(Category {
                id: "cat-food".to_owned(),
                name: "餐饮".to_owned(),
                is_preset: true,
                deleted_at: None,
            });
            Self {
                snapshot,
                operations: HashMap::new(),
            }
        }
    }

    impl LedgerStore for MockStore {
        fn load_snapshot(&mut self) -> Result<LedgerSnapshot, CoreError> {
            Ok(self.snapshot.clone())
        }

        fn current_revision(&mut self) -> Result<u64, CoreError> {
            Ok(self.snapshot.revision)
        }

        fn check_idempotency(
            &mut self,
            idempotency_key: &str,
            command_fingerprint: &str,
        ) -> Result<Option<CommitResult>, CoreError> {
            if let Some((op_id, fp, rev)) = self.operations.get(idempotency_key) {
                if fp == command_fingerprint {
                    return Ok(Some(CommitResult {
                        operation_id: op_id.clone(),
                        revision: *rev,
                        idempotent_replay: true,
                    }));
                }
                return Err(CoreError::validation(
                    codes::IDEMPOTENCY_CONFLICT,
                    "idempotency key reused with different fingerprint",
                ));
            }
            Ok(None)
        }

        fn commit_plan(
            &mut self,
            plan: &ChangePlan,
            _command_kind: &str,
            idempotency_key: &str,
            _recorded_at: i64,
        ) -> Result<CommitResult, CoreError> {
            if let Some((op_id, fp, rev)) = self.operations.get(idempotency_key) {
                if fp == &plan.command_fingerprint {
                    return Ok(CommitResult {
                        operation_id: op_id.clone(),
                        revision: *rev,
                        idempotent_replay: true,
                    });
                }
                return Err(CoreError::validation(
                    codes::IDEMPOTENCY_CONFLICT,
                    "idempotency key reused with different fingerprint",
                ));
            }

            let next = LedgerInvariants::validate_plan_on_snapshot(&self.snapshot, plan)?;
            self.operations.insert(
                idempotency_key.to_owned(),
                (
                    plan.operation_id.clone(),
                    plan.command_fingerprint.clone(),
                    next.revision,
                ),
            );
            let rev = next.revision;
            self.snapshot = next;
            Ok(CommitResult {
                operation_id: plan.operation_id.clone(),
                revision: rev,
                idempotent_replay: false,
            })
        }
    }

    const TEST_BASE_TS: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

    fn ts(date: &str, recorded_at: i64) -> TransactionTimestamps {
        let d = LedgerDate::parse(date).unwrap();
        TransactionTimestamps::new(recorded_at, d, recorded_at)
    }

    #[test]
    fn locked_coordinator_rejects_all_operations() {
        let coord: LedgerCoordinator<MockStore> = LedgerCoordinator::new_locked();
        assert!(!coord.is_unlocked().unwrap());
        assert_eq!(coord.snapshot().unwrap_err().code(), codes::DATABASE_LOCKED);
        assert_eq!(
            coord.current_revision().unwrap_err().code(),
            codes::DATABASE_LOCKED
        );
        let cmd = LedgerCommand::CreateCategory(CreateCategoryInput {
            operation_id: "op-1".to_owned(),
            category_id: "cat-1".to_owned(),
            name: "咖啡".to_owned(),
            recorded_at: 100,
        });
        assert_eq!(
            coord.prepare(&cmd).unwrap_err().code(),
            codes::DATABASE_LOCKED
        );
        assert_eq!(
            coord.execute(&cmd, "key-1", false).unwrap_err().code(),
            codes::DATABASE_LOCKED
        );
        // Empty idempotency key while locked must still return DATABASE_LOCKED first
        assert_eq!(
            coord.execute(&cmd, "   ", false).unwrap_err().code(),
            codes::DATABASE_LOCKED
        );

        coord.unlock(MockStore::new()).unwrap();
        assert!(coord.is_unlocked().unwrap());
        let prepared = coord.prepare(&cmd).unwrap();
        coord.lock().unwrap();
        assert_eq!(
            coord.commit(&prepared, "key-1", false).unwrap_err().code(),
            codes::DATABASE_LOCKED
        );
        assert_eq!(
            coord.commit(&prepared, "", false).unwrap_err().code(),
            codes::DATABASE_LOCKED
        );
    }

    #[test]
    fn prepare_commit_overdraft_confirmation_idempotency_and_stale_plan() {
        let coord = LedgerCoordinator::new_unlocked(MockStore::new());
        let today = LedgerDate::parse("2026-09-22").unwrap();
        let range = DateRange::new(
            LedgerDate::parse("2026-09-01").unwrap(),
            LedgerDate::parse("2026-09-30").unwrap(),
        )
        .unwrap();

        let create_budget = LedgerCommand::CreateBudget {
            input: CreateBudgetInput {
                operation_id: "op-b1".to_owned(),
                budget_id: "b1".to_owned(),
                pool_id: "pool-b1".to_owned(),
                name: "月度餐饮".to_owned(),
                amount: Money::from_cents(10_000),
                range,
                recorded_at: 1_000,
            },
            today,
        };
        let r1 = coord.execute(&create_budget, "key-b1", false).unwrap();
        assert_eq!(r1.revision, 1);
        assert!(!r1.idempotent_replay);

        // Two overlapping prepares at revision 1
        let exp_a = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e1".to_owned(),
            transaction_id: "tx-e1".to_owned(),
            amount: Money::from_cents(12_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 10),
            category_id: Some("cat-food".to_owned()),
            budget_ids: vec!["b1".to_owned()],
            note: "聚餐".to_owned(),
        });
        let exp_b = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e2".to_owned(),
            transaction_id: "tx-e2".to_owned(),
            amount: Money::from_cents(2_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 20),
            category_id: Some("cat-food".to_owned()),
            budget_ids: vec!["b1".to_owned()],
            note: "早餐".to_owned(),
        });

        let prep_a = coord.prepare(&exp_a).unwrap();
        let prep_b = coord.prepare(&exp_b).unwrap();
        assert!(prep_a.requires_confirmation());
        assert!(!prep_b.requires_confirmation());

        // Empty idempotency key rejected
        assert_eq!(
            coord.commit(&prep_a, "   ", true).unwrap_err().code(),
            codes::EMPTY_IDEMPOTENCY_KEY
        );
        // Unconfirmed overdraft rejected
        assert_eq!(
            coord.commit(&prep_a, "key-e1", false).unwrap_err().code(),
            codes::CONFIRMATION_REQUIRED
        );

        let r2 = coord.commit(&prep_a, "key-e1", true).unwrap();
        assert_eq!(r2.revision, 2);

        // Idempotent replay succeeds with same revision
        let r2_replay = coord.commit(&prep_a, "key-e1", true).unwrap();
        assert_eq!(r2_replay.revision, 2);
        assert!(r2_replay.idempotent_replay);

        // Reusing key with different fingerprint is rejected
        assert_eq!(
            coord.commit(&prep_b, "key-e1", false).unwrap_err().code(),
            codes::IDEMPOTENCY_CONFLICT
        );

        // Stale plan with fresh key is rejected
        assert_eq!(
            coord.commit(&prep_b, "key-e2", false).unwrap_err().code(),
            codes::STALE_PLAN
        );
    }

    #[test]
    fn category_rename_and_delete_preserve_historical_transaction_snapshot() {
        let coord = LedgerCoordinator::new_unlocked(MockStore::new());
        let create = LedgerCommand::CreateCategory(CreateCategoryInput {
            operation_id: "op-c1".to_owned(),
            category_id: "cat-coffee".to_owned(),
            name: "咖啡".to_owned(),
            recorded_at: 100,
        });
        coord.execute(&create, "k-c1", false).unwrap();

        // Duplicate name rejected
        let dup = LedgerCommand::CreateCategory(CreateCategoryInput {
            operation_id: "op-c2".to_owned(),
            category_id: "cat-coffee-2".to_owned(),
            name: " 咖啡 ".to_owned(),
            recorded_at: 101,
        });
        assert_eq!(
            coord.execute(&dup, "k-c2", false).unwrap_err().code(),
            codes::DUPLICATE_CATEGORY_NAME
        );

        let expense = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e1".to_owned(),
            transaction_id: "tx-1".to_owned(),
            amount: Money::from_cents(3_500),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 110),
            category_id: Some("cat-coffee".to_owned()),
            budget_ids: vec![],
            note: "拿铁".to_owned(),
        });
        coord.execute(&expense, "k-e1", false).unwrap();

        let rename = LedgerCommand::RenameCategory(RenameCategoryInput {
            operation_id: "op-c3".to_owned(),
            category_id: "cat-coffee".to_owned(),
            new_name: "饮品".to_owned(),
            recorded_at: 120,
        });
        coord.execute(&rename, "k-c3", false).unwrap();

        let delete = LedgerCommand::DeleteCategory(DeleteCategoryInput {
            operation_id: "op-c4".to_owned(),
            category_id: "cat-coffee".to_owned(),
            deleted_at: 130,
        });
        coord.execute(&delete, "k-c4", false).unwrap();

        let snap = coord.snapshot().unwrap();
        assert_eq!(snap.transactions[0].category_name_snapshot, "咖啡");
        let cat = snap
            .categories
            .iter()
            .find(|c| c.id == "cat-coffee")
            .unwrap();
        assert_eq!(cat.name, "饮品");
        assert_eq!(cat.deleted_at, Some(130));
    }

    #[test]
    fn execute_idempotency_replay_and_note_or_category_conflict() {
        let coord = LedgerCoordinator::new_unlocked(MockStore::new());
        let today = LedgerDate::parse("2026-09-22").unwrap();
        let range = DateRange::new(
            LedgerDate::parse("2026-09-01").unwrap(),
            LedgerDate::parse("2026-09-30").unwrap(),
        )
        .unwrap();
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-b".to_owned(),
                        budget_id: "b1".to_owned(),
                        pool_id: "pool-b1".to_owned(),
                        name: "日常".to_owned(),
                        amount: Money::from_cents(50_000),
                        range,
                        recorded_at: TEST_BASE_TS,
                    },
                    today,
                },
                "k-b",
                false,
            )
            .unwrap();

        let exp = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e".to_owned(),
            transaction_id: "tx-e".to_owned(),
            amount: Money::from_cents(1_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 1),
            category_id: Some("cat-food".to_owned()),
            budget_ids: vec!["b1".to_owned()],
            note: "午饭".to_owned(),
        });
        let r1 = coord.execute(&exp, "k-exp", false).unwrap();
        assert!(!r1.idempotent_replay);
        // Same ID & same idempotency key replays without DUPLICATE_ID
        let replay = coord.execute(&exp, "k-exp", false).unwrap();
        assert!(replay.idempotent_replay);
        assert_eq!(replay.revision, r1.revision);

        // Same key with changed note -> IDEMPOTENCY_CONFLICT
        let exp_diff_note = LedgerCommand::RecordExpense(RecordExpenseInput {
            operation_id: "op-e".to_owned(),
            transaction_id: "tx-e".to_owned(),
            amount: Money::from_cents(1_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 1),
            category_id: Some("cat-food".to_owned()),
            budget_ids: vec!["b1".to_owned()],
            note: "晚饭".to_owned(),
        });
        assert_eq!(
            coord
                .execute(&exp_diff_note, "k-exp", false)
                .unwrap_err()
                .code(),
            codes::IDEMPOTENCY_CONFLICT
        );

        // Income replay & category/note conflict
        let inc = LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i".to_owned(),
            transaction_id: "tx-i".to_owned(),
            amount: Money::from_cents(2_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 2),
            category_id: Some("cat-food".to_owned()),
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-savings".to_owned(),
                amount: Money::from_cents(2_000),
            }],
            note: "报销".to_owned(),
        });
        let inc_r1 = coord.execute(&inc, "k-inc", false).unwrap();
        let inc_replay = coord.execute(&inc, "k-inc", false).unwrap();
        assert!(inc_replay.idempotent_replay);
        assert_eq!(inc_replay.revision, inc_r1.revision);

        let inc_diff_cat = LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i".to_owned(),
            transaction_id: "tx-i".to_owned(),
            amount: Money::from_cents(2_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 2),
            category_id: None,
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-savings".to_owned(),
                amount: Money::from_cents(2_000),
            }],
            note: "报销".to_owned(),
        });
        assert_eq!(
            coord
                .execute(&inc_diff_cat, "k-inc", false)
                .unwrap_err()
                .code(),
            codes::IDEMPOTENCY_CONFLICT
        );

        let inc_diff_note = LedgerCommand::RecordIncome(RecordIncomeInput {
            operation_id: "op-i".to_owned(),
            transaction_id: "tx-i".to_owned(),
            amount: Money::from_cents(2_000),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 2),
            category_id: Some("cat-food".to_owned()),
            allocations: vec![IncomeAllocationInput {
                target_pool_id: "pool-savings".to_owned(),
                amount: Money::from_cents(2_000),
            }],
            note: "补贴".to_owned(),
        });
        assert_eq!(
            coord
                .execute(&inc_diff_note, "k-inc", false)
                .unwrap_err()
                .code(),
            codes::IDEMPOTENCY_CONFLICT
        );

        // Refund replay & note conflict
        let ref_cmd = LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-r".to_owned(),
            transaction_id: "tx-r".to_owned(),
            original_expense_id: "tx-e".to_owned(),
            amount: Money::from_cents(500),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 3),
            note: "退一半".to_owned(),
        });
        let ref_r1 = coord.execute(&ref_cmd, "k-ref", false).unwrap();
        let ref_replay = coord.execute(&ref_cmd, "k-ref", false).unwrap();
        assert!(ref_replay.idempotent_replay);
        assert_eq!(ref_replay.revision, ref_r1.revision);

        let ref_diff_note = LedgerCommand::RecordRefund(RecordRefundInput {
            operation_id: "op-r".to_owned(),
            transaction_id: "tx-r".to_owned(),
            original_expense_id: "tx-e".to_owned(),
            amount: Money::from_cents(500),
            timestamps: ts("2026-09-22", TEST_BASE_TS + 3),
            note: "商家补偿".to_owned(),
        });
        assert_eq!(
            coord
                .execute(&ref_diff_note, "k-ref", false)
                .unwrap_err()
                .code(),
            codes::IDEMPOTENCY_CONFLICT
        );
    }
}
