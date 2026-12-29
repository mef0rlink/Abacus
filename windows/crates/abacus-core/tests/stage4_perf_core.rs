use std::collections::HashMap;

use abacus_core::application::{
    CommitResult, ExecuteOrPrepareResult, LedgerCommand, LedgerCoordinator, LedgerStore,
};
use abacus_core::domain::{
    Category, ChangePlan, CreateBudgetInput, DateRange, IncomeAllocationInput, LedgerDate,
    LedgerInvariants, LedgerSnapshot, Money, RecordExpenseInput, RecordIncomeInput,
    TransactionTimestamps,
};
use abacus_core::{codes, CoreError};

const NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

struct MockStore {
    snapshot: LedgerSnapshot,
    operations: HashMap<String, (String, String, u64)>,
    load_count: u64,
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
            load_count: 0,
        }
    }
}

impl LedgerStore for MockStore {
    fn load_snapshot(&mut self) -> Result<LedgerSnapshot, CoreError> {
        self.load_count += 1;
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
                "idempotency key reused with different payload",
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
        let next = LedgerInvariants::validate_plan_into_snapshot(self.snapshot.clone(), plan)?;
        let rev = next.revision;
        self.snapshot = next;
        self.operations.insert(
            idempotency_key.to_owned(),
            (
                plan.operation_id.clone(),
                plan.command_fingerprint.clone(),
                rev,
            ),
        );
        Ok(CommitResult {
            operation_id: plan.operation_id.clone(),
            revision: rev,
            idempotent_replay: false,
        })
    }
}

#[test]
fn h5_execute_or_prepare_commits_replays_conflicts_and_detects_stale_and_overdraft() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let coord = LedgerCoordinator::new_unlocked(MockStore::new());

    // 1. Immediate commit (income)
    let inc = LedgerCommand::RecordIncome(RecordIncomeInput {
        operation_id: "op-inc-1".into(),
        transaction_id: "tx-inc-1".into(),
        amount: Money::from_cents(5_000),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: None,
        allocations: vec![IncomeAllocationInput {
            target_pool_id: "pool-unallocated".into(),
            amount: Money::from_cents(5_000),
        }],
        note: "工资".into(),
    });
    let res = coord.execute_or_prepare(&inc, "k-inc-1").unwrap();
    let rev1 = match res {
        ExecuteOrPrepareResult::Committed(r) => {
            assert!(!r.idempotent_replay);
            r.revision
        }
        ExecuteOrPrepareResult::NeedsConfirmation(_) => panic!("income must commit directly"),
    };
    assert_eq!(rev1, 1);

    // 2. Idempotent replay with same key & payload returns replay without advancing revision
    let replay = coord.execute_or_prepare(&inc, "k-inc-1").unwrap();
    match replay {
        ExecuteOrPrepareResult::Committed(r) => {
            assert!(r.idempotent_replay);
            assert_eq!(r.revision, rev1);
        }
        ExecuteOrPrepareResult::NeedsConfirmation(_) => panic!("expected replay"),
    }

    // 3. Reusing same key with different payload fails with IDEMPOTENCY_CONFLICT
    let inc_diff = LedgerCommand::RecordIncome(RecordIncomeInput {
        operation_id: "op-inc-1".into(),
        transaction_id: "tx-inc-1".into(),
        amount: Money::from_cents(9_999),
        timestamps: TransactionTimestamps::new(NOW, today, NOW),
        category_id: None,
        allocations: vec![IncomeAllocationInput {
            target_pool_id: "pool-unallocated".into(),
            amount: Money::from_cents(9_999),
        }],
        note: "改金额".into(),
    });
    let conflict = coord.execute_or_prepare(&inc_diff, "k-inc-1").unwrap_err();
    assert_eq!(conflict.code(), codes::IDEMPOTENCY_CONFLICT);

    // 4. Mismatched expected_revision fails early with STALE_PLAN and zero writes
    let stale = coord
        .execute_or_prepare_at_revision(&inc_diff, "k-stale", Some(0))
        .unwrap_err();
    assert_eq!(stale.code(), codes::STALE_PLAN);
    assert_eq!(coord.current_revision().unwrap(), 1);

    // 5. Create a small budget, then trigger overdraft NeedsConfirmation (zero writes)
    let create_budget = LedgerCommand::CreateBudget {
        input: CreateBudgetInput {
            operation_id: "op-b1".into(),
            budget_id: "b1".into(),
            pool_id: "pool-b1".into(),
            name: "小额预算".into(),
            amount: Money::from_cents(1_000),
            range: DateRange::new(today, today).unwrap(),
            recorded_at: NOW,
        },
        today,
    };
    let b_res = coord.execute_or_prepare(&create_budget, "k-b1").unwrap();
    assert!(matches!(b_res, ExecuteOrPrepareResult::Committed(_)));
    let rev_after_budget = coord.current_revision().unwrap();

    let overdraft_exp = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-exp-ov".into(),
        transaction_id: "tx-exp-ov".into(),
        amount: Money::from_cents(2_500),
        timestamps: TransactionTimestamps::new(NOW + 1, today, NOW + 1),
        category_id: Some("cat-food".into()),
        budget_ids: vec!["b1".into()],
        note: "超支测试".into(),
    });
    let ov_res = coord
        .execute_or_prepare(&overdraft_exp, "k-exp-ov")
        .unwrap();
    match ov_res {
        ExecuteOrPrepareResult::Committed(_) => panic!("overdraft must require confirmation"),
        ExecuteOrPrepareResult::NeedsConfirmation(prepared) => {
            assert!(prepared.requires_confirmation());
            assert_eq!(prepared.warnings().len(), 1);
            assert_eq!(coord.current_revision().unwrap(), rev_after_budget);
            // Explicitly confirming commits cleanly
            let committed = coord.commit(&prepared, "k-exp-ov", true).unwrap();
            assert!(!committed.idempotent_replay);
            assert_eq!(committed.revision, rev_after_budget + 1);
        }
    }
}
