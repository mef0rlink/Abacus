use abacus_core::application::{LedgerCommand, LedgerCoordinator};
use abacus_core::domain::{
    compute_period_summary, compute_pool_balance, compute_pool_deficit,
    compute_released_by_consume, Category, CreateBudgetInput, DateRange, FundLot, ImpactPlanner,
    IncomeAllocationInput, LedgerDate, LedgerInvariants, LedgerSnapshot, LotMovement,
    LotMovementKind, Money, ProvenanceResolver, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, RecoverFundsInput, RecoveryRequest, RecoveryScope, ReplacementSelection,
    TransactionTimestamps, TransferFundsInput,
};
use abacus_core::{codes, ErrorCode, EXPECTED_PRESET_CATEGORIES};

const FIXTURE_NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00
const SAVINGS: &str = "pool-savings";
const UNALLOCATED: &str = "pool-unallocated";

fn date(s: &str) -> LedgerDate {
    LedgerDate::parse(s).unwrap()
}

fn range(start: &str, end: &str) -> DateRange {
    DateRange::new(date(start), date(end)).unwrap()
}

fn yuan(s: &str) -> Money {
    Money::from_yuan_str(s).unwrap()
}

fn ts(d: &str, t: i64) -> TransactionTimestamps {
    TransactionTimestamps::new(t, date(d), t)
}

fn base_snapshot() -> LedgerSnapshot {
    let mut snap = LedgerSnapshot::new_empty(SAVINGS, UNALLOCATED);
    for (idx, name) in EXPECTED_PRESET_CATEGORIES.iter().enumerate() {
        snap.categories.push(Category {
            id: format!("cat-{}", idx + 1),
            name: (*name).to_owned(),
            is_preset: true,
            deleted_at: None,
        });
    }
    snap
}

fn apply(snap: &LedgerSnapshot, plan: &abacus_core::domain::ChangePlan) -> LedgerSnapshot {
    LedgerInvariants::validate_plan_on_snapshot(snap, plan).expect("plan must keep invariants")
}

#[test]
fn fifo_transfer_preserves_single_parent_lots_and_ignores_income_expense_totals() {
    let mut snap = base_snapshot();
    // Create budget A (100) and budget B (50)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-a".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "预算A".into(),
                amount: yuan("100.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b-b".into(),
                pool_id: "pool-b".into(),
                name: "预算B".into(),
                amount: yuan("50.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW + 1,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    // Add second lot to pool-a via split income (60)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_income(
            &snap,
            &RecordIncomeInput {
                operation_id: "op-inc".into(),
                transaction_id: "tx-inc".into(),
                amount: yuan("60.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 2),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-a".into(),
                    amount: yuan("60.00"),
                }],
                note: "奖金".into(),
            },
        )
        .unwrap(),
    );
    // Overdraw budget B by 30 -> deficit = 30
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-od".into(),
                transaction_id: "tx-od".into(),
                amount: yuan("80.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 3),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-b".into()],
                note: "聚餐".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_deficit("pool-b", &snap.lot_movements).unwrap(),
        yuan("30.00")
    );

    // Transfer 120 from pool-a (lot1=100, lot2=60) to pool-b (deficit=30)
    // Expect: lot1 -> tout(100) => comp(30) + child1(70, parent=lot1)
    //         lot2 -> tout(20)  => child2(20, parent=lot2)
    let tx_before = snap.transactions.len();
    let tr_plan = ImpactPlanner::plan_transfer_funds(
        &snap,
        &TransferFundsInput {
            operation_id: "op-tr-1".into(),
            from_pool_id: "pool-a".into(),
            to_pool_id: "pool-b".into(),
            amount: yuan("120.00"),
            recorded_at: FIXTURE_NOW + 4,
        },
    )
    .unwrap();
    assert!(tr_plan.transactions_to_add.is_empty());
    snap = apply(&snap, &tr_plan);
    assert_eq!(snap.transactions.len(), tx_before);

    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        yuan("40.00")
    );
    assert_eq!(
        compute_pool_balance("pool-b", &snap.postings).unwrap(),
        yuan("90.00")
    );
    assert_eq!(
        compute_pool_deficit("pool-b", &snap.lot_movements).unwrap(),
        Money::ZERO
    );

    let b_children: Vec<&FundLot> = snap
        .fund_lots
        .iter()
        .filter(|l| l.pool_id == "pool-b" && l.origin_operation_id == "op-tr-1")
        .collect();
    assert_eq!(
        b_children.len(),
        2,
        "two distinct source lots must never be merged"
    );
    assert_eq!(b_children[0].parent_lot_id.as_deref(), Some("op-a:lot:1"));
    assert_eq!(b_children[0].initial_amount, yuan("70.00"));
    assert_eq!(b_children[1].parent_lot_id.as_deref(), Some("op-inc:lot:1"));
    assert_eq!(b_children[1].initial_amount, yuan("20.00"));

    // Income / expense summary is strictly unchanged by transfers
    let summary =
        compute_period_summary(&snap.transactions, range("2026-09-01", "2026-09-30")).unwrap();
    assert_eq!(summary.total_income, yuan("60.00"));
    assert_eq!(summary.net_expense, yuan("80.00"));

    // Same-pool transfer rejected
    let same_err = ImpactPlanner::plan_transfer_funds(
        &snap,
        &TransferFundsInput {
            operation_id: "op-same".into(),
            from_pool_id: "pool-a".into(),
            to_pool_id: "pool-a".into(),
            amount: yuan("1.00"),
            recorded_at: FIXTURE_NOW + 5,
        },
    )
    .unwrap_err();
    assert_eq!(same_err.code(), codes::SAME_POOL_TRANSFER);

    // Over-transfer rejected (savings/unallocated/pool-a never go negative via transfer)
    let over_err = ImpactPlanner::plan_transfer_funds(
        &snap,
        &TransferFundsInput {
            operation_id: "op-over".into(),
            from_pool_id: "pool-a".into(),
            to_pool_id: SAVINGS.into(),
            amount: yuan("40.01"),
            recorded_at: FIXTURE_NOW + 5,
        },
    )
    .unwrap_err();
    assert_eq!(
        over_err.code(),
        ErrorCode::InsufficientRecoverableFunds.as_str()
    );

    // Dirty negative savings / unallocated pool rejected by invariants
    let mut dirty = snap.clone();
    dirty.postings.push(abacus_core::domain::Posting {
        id: "post-dirty".into(),
        operation_id: "op-dirty".into(),
        pool_id: SAVINGS.into(),
        delta: yuan("-1.00"),
        transaction_id: None,
        created_at: FIXTURE_NOW + 10,
    });
    assert!(LedgerInvariants::validate_snapshot(&dirty).is_err());
}

#[test]
fn multi_hop_recovery_with_same_origin_and_explicit_replacement_and_shortfall_guard() {
    let mut snap = base_snapshot();
    // Budget A = 100, Budget B = 0 (create 10 then expense 10? easier: create B=20, spend 20)
    // Plus Unallocated has 50 income (potential replacement source).
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-a".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "预算A".into(),
                amount: yuan("100.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b-b".into(),
                pool_id: "pool-b".into(),
                name: "预算B".into(),
                amount: yuan("20.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW + 1,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_income(
            &snap,
            &RecordIncomeInput {
                operation_id: "op-unal".into(),
                transaction_id: "tx-unal".into(),
                amount: yuan("50.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 2),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: UNALLOCATED.into(),
                    amount: yuan("50.00"),
                }],
                note: "零钱".into(),
            },
        )
        .unwrap(),
    );

    // Multi-hop: A -> savings (100) -> B (70) -> spend 40 in B -> B -> savings (25)
    // Savings holds: hop1 remainder = 30 (from A->sav), hop3 remainder = 25 (from B->sav)
    // B holds: hop2 remainder = 5 (from sav->B), original B lot = 20
    snap = apply(
        &snap,
        &ImpactPlanner::plan_transfer_funds(
            &snap,
            &TransferFundsInput {
                operation_id: "op-a-to-sav".into(),
                from_pool_id: "pool-a".into(),
                to_pool_id: SAVINGS.into(),
                amount: yuan("100.00"),
                recorded_at: FIXTURE_NOW + 3,
            },
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_transfer_funds(
            &snap,
            &TransferFundsInput {
                operation_id: "op-sav-to-b".into(),
                from_pool_id: SAVINGS.into(),
                to_pool_id: "pool-b".into(),
                amount: yuan("70.00"),
                recorded_at: FIXTURE_NOW + 4,
            },
        )
        .unwrap(),
    );
    // Spend 40 in B: consumes original B lot (20) + 20 from transferred lot (70 -> 50)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-b-spend".into(),
                transaction_id: "tx-b-spend".into(),
                amount: yuan("40.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 5),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-b".into()],
                note: "餐饮".into(),
            },
        )
        .unwrap(),
    );
    // Transfer 25 from B back to savings (FIFO uses remaining 50 of hop2 lot -> 25 left in B, 25 in savings hop3!)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_transfer_funds(
            &snap,
            &TransferFundsInput {
                operation_id: "op-b-to-sav".into(),
                from_pool_id: "pool-b".into(),
                to_pool_id: SAVINGS.into(),
                amount: yuan("25.00"),
                recorded_at: FIXTURE_NOW + 6,
            },
        )
        .unwrap(),
    );

    // Analyze full recovery of op-a-to-sav (100.00) back to pool-a:
    // same-origin across A->sav->B->sav: 30 (hop1 savings) + 25 (hop2 B) + 25 (hop3 savings) = 80
    // shortfall = 20 (consumed in B), replacement candidate available = 50 (unallocated)
    let req = RecoveryRequest {
        target_pool_id: "pool-a".into(),
        scope: RecoveryScope::TransferOperation {
            operation_id: "op-a-to-sav".into(),
        },
        requested_amount: None,
    };
    let analysis = ProvenanceResolver::analyze_recovery(&snap, &req).unwrap();
    assert_eq!(analysis.original_outflow, yuan("100.00"));
    assert_eq!(analysis.same_origin_available_total, yuan("80.00"));
    assert_eq!(analysis.shortfall_amount, yuan("20.00"));
    assert_eq!(analysis.max_recoverable_amount, yuan("100.00"));
    assert!(analysis.is_feasible);
    assert!(analysis.requires_replacement_selection);
    assert_eq!(analysis.same_origin_legs.len(), 3);
    assert_eq!(analysis.receiving_shortfalls.len(), 1);
    assert_eq!(analysis.receiving_shortfalls[0].pool_id, "pool-b");
    assert_eq!(
        analysis.receiving_shortfalls[0].consumed_amount,
        yuan("20.00")
    );
    assert_eq!(analysis.replacement_candidates.len(), 1);
    assert_eq!(analysis.replacement_candidates[0].pool_id, UNALLOCATED);

    // Missing replacement selection rejected
    let missing_err = ImpactPlanner::plan_recover_funds(
        &snap,
        &RecoverFundsInput {
            operation_id: "op-rec-bad-1".into(),
            request: req.clone(),
            replacement_selections: vec![],
            recorded_at: FIXTURE_NOW + 7,
        },
    )
    .unwrap_err();
    assert_eq!(missing_err.code(), codes::REPLACEMENT_SELECTION_REQUIRED);

    // Wrong replacement amount rejected (never silently overridden)
    let mismatch_err = ImpactPlanner::plan_recover_funds(
        &snap,
        &RecoverFundsInput {
            operation_id: "op-rec-bad-2".into(),
            request: req.clone(),
            replacement_selections: vec![ReplacementSelection {
                lot_id: "op-unal:lot:1".into(),
                amount: yuan("19.99"),
            }],
            recorded_at: FIXTURE_NOW + 7,
        },
    )
    .unwrap_err();
    assert_eq!(mismatch_err.code(), codes::INVALID_REPLACEMENT_SELECTION);

    // Explicit replacement selection succeeds and restores exact 100.00 to pool-a
    let rec_plan = ImpactPlanner::plan_recover_funds(
        &snap,
        &RecoverFundsInput {
            operation_id: "op-rec-ok".into(),
            request: req.clone(),
            replacement_selections: vec![ReplacementSelection {
                lot_id: "op-unal:lot:1".into(),
                amount: yuan("20.00"),
            }],
            recorded_at: FIXTURE_NOW + 8,
        },
    )
    .unwrap();
    snap = apply(&snap, &rec_plan);
    assert_eq!(
        compute_pool_balance("pool-a", &snap.postings).unwrap(),
        yuan("100.00")
    );
    assert_eq!(
        compute_pool_balance(SAVINGS, &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance("pool-b", &snap.postings).unwrap(),
        Money::ZERO
    );
    assert_eq!(
        compute_pool_balance(UNALLOCATED, &snap.postings).unwrap(),
        yuan("30.00")
    );

    // Re-analyzing after full recovery reports already_returned_to_target = 100, outstanding = 0, not feasible
    let after = ProvenanceResolver::analyze_recovery(&snap, &req).unwrap();
    assert_eq!(after.already_returned_to_target, yuan("100.00"));
    assert_eq!(after.outstanding_outflow, Money::ZERO);
    assert!(!after.is_feasible);
}

#[test]
fn partial_refunds_release_exact_consumes_and_duplicate_release_is_rejected() {
    let mut snap = base_snapshot();
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b1".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "生活".into(),
                amount: yuan("50.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_income(
            &snap,
            &RecordIncomeInput {
                operation_id: "op-i1".into(),
                transaction_id: "tx-i1".into(),
                amount: yuan("30.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 1),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-b1".into(),
                    amount: yuan("30.00"),
                }],
                note: "补贴".into(),
            },
        )
        .unwrap(),
    );
    // Spend 100 (consumes lot1=50, lot2=30, deficit=20)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-e1".into(),
                transaction_id: "tx-e1".into(),
                amount: yuan("100.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 2),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b1".into()],
                note: "采购".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_deficit("pool-b1", &snap.lot_movements).unwrap(),
        yuan("20.00")
    );

    // Refund #1: 35 -> compensates 20 deficit (directed source_movement_id) + releases 15 from lot2
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-r1".into(),
                transaction_id: "tx-r1".into(),
                original_expense_id: "tx-e1".into(),
                amount: yuan("35.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 3),
                note: "部分退1".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_deficit("pool-b1", &snap.lot_movements).unwrap(),
        Money::ZERO
    );
    let rel1 = snap
        .lot_movements
        .iter()
        .find(|m| m.operation_id == "op-r1" && m.kind == LotMovementKind::Release)
        .unwrap()
        .clone();
    assert_eq!(rel1.amount, yuan("15.00"));
    assert_eq!(rel1.lot_id.as_deref(), Some("op-i1:lot:1"));
    assert!(rel1.source_movement_id.is_some());

    let comp1 = snap
        .lot_movements
        .iter()
        .find(|m| m.operation_id == "op-r1" && m.kind == LotMovementKind::Compensate)
        .unwrap();
    assert_eq!(comp1.amount, yuan("20.00"));
    assert!(comp1.source_movement_id.is_some());

    // Refund #2: 65 -> releases remaining 15 from lot2 + full 50 from lot1
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-r2".into(),
                transaction_id: "tx-r2".into(),
                original_expense_id: "tx-e1".into(),
                amount: yuan("65.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 4),
                note: "部分退2".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("80.00")
    );
    let released_map = compute_released_by_consume(&snap.lot_movements).unwrap();
    assert_eq!(
        released_map
            .values()
            .fold(Money::ZERO, |a, b| a.checked_add(*b).unwrap()),
        yuan("80.00")
    );

    // Duplicate/over-release injection must be caught with DUPLICATE_RELEASE
    let mut dup_snap = snap.clone();
    dup_snap.lot_movements.push(LotMovement {
        id: "mv-dup-rel".into(),
        operation_id: "op-r2".into(),
        pool_id: "pool-b1".into(),
        lot_id: rel1.lot_id.clone(),
        kind: LotMovementKind::Release,
        amount: yuan("1.00"),
        source_movement_id: rel1.source_movement_id.clone(),
        created_at: FIXTURE_NOW + 5,
    });
    let err = LedgerInvariants::validate_snapshot(&dup_snap).unwrap_err();
    assert_eq!(err.code(), codes::DUPLICATE_RELEASE);
}

#[test]
fn refund_after_deficit_already_repaid_by_income_uses_issue_fallback() {
    let mut snap = base_snapshot();
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "B1".into(),
                amount: yuan("10.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    // Spend 40 -> consume 10, deficit 30
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-e".into(),
                transaction_id: "tx-e".into(),
                amount: yuan("40.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 1),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b1".into()],
                note: "超支".into(),
            },
        )
        .unwrap(),
    );
    // Income 30 repays entire deficit beforehand
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_income(
            &snap,
            &RecordIncomeInput {
                operation_id: "op-i".into(),
                transaction_id: "tx-i".into(),
                amount: yuan("30.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 2),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-b1".into(),
                    amount: yuan("30.00"),
                }],
                note: "补平".into(),
            },
        )
        .unwrap(),
    );
    // Full refund 40 -> releases 10 + issues fresh 30 lot
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-r".into(),
                transaction_id: "tx-r".into(),
                original_expense_id: "tx-e".into(),
                amount: yuan("40.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 3),
                note: "全退".into(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        compute_pool_balance("pool-b1", &snap.postings).unwrap(),
        yuan("40.00")
    );
    assert!(snap.lot_movements.iter().any(|m| m.operation_id == "op-r"
        && m.kind == LotMovementKind::Release
        && m.amount == yuan("10.00")));
    assert!(snap.lot_movements.iter().any(|m| m.operation_id == "op-r"
        && m.kind == LotMovementKind::Issue
        && m.amount == yuan("30.00")));
}

#[test]
fn pool_loop_terminates_and_injected_cycles_are_blocked() {
    let mut snap = base_snapshot();
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-a".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "A".into(),
                amount: yuan("100.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b-b".into(),
                pool_id: "pool-b".into(),
                name: "B".into(),
                amount: yuan("10.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW + 1,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    // Legitimate pool-level loop: A -> B (60) -> A (40)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_transfer_funds(
            &snap,
            &TransferFundsInput {
                operation_id: "op-a-b".into(),
                from_pool_id: "pool-a".into(),
                to_pool_id: "pool-b".into(),
                amount: yuan("60.00"),
                recorded_at: FIXTURE_NOW + 2,
            },
        )
        .unwrap(),
    );
    // Consume original B lot (10) first via FIFO, leaving 60 transferred lot intact
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-b-use".into(),
                transaction_id: "tx-b-use".into(),
                amount: yuan("10.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 3),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-b".into()],
                note: "消耗B".into(),
            },
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_transfer_funds(
            &snap,
            &TransferFundsInput {
                operation_id: "op-b-a".into(),
                from_pool_id: "pool-b".into(),
                to_pool_id: "pool-a".into(),
                amount: yuan("40.00"),
                recorded_at: FIXTURE_NOW + 4,
            },
        )
        .unwrap(),
    );

    let analysis = ProvenanceResolver::analyze_recovery(
        &snap,
        &RecoveryRequest {
            target_pool_id: "pool-a".into(),
            scope: RecoveryScope::TransferOperation {
                operation_id: "op-a-b".into(),
            },
            requested_amount: None,
        },
    )
    .unwrap();
    assert_eq!(analysis.already_returned_to_target, yuan("40.00"));
    assert_eq!(analysis.outstanding_outflow, yuan("20.00"));
    assert_eq!(analysis.same_origin_available_total, yuan("20.00"));
    assert!(analysis.is_feasible);
    assert!(!analysis.requires_replacement_selection);
    assert!(analysis.trace_nodes.iter().any(|n| n.returned_to_target));

    // Inject self-referencing parent_lot_id -> PROVENANCE_CYCLE
    let mut self_loop = snap.clone();
    self_loop.fund_lots[0].parent_lot_id = Some(self_loop.fund_lots[0].id.clone());
    assert_eq!(
        LedgerInvariants::validate_snapshot(&self_loop)
            .unwrap_err()
            .code(),
        codes::PROVENANCE_CYCLE
    );

    // Inject monotonic order violation (2-cycle / child order <= parent order) -> PROVENANCE_CYCLE
    let mut two_cycle = snap.clone();
    let child_idx = two_cycle
        .fund_lots
        .iter()
        .position(|l| l.parent_lot_id.is_some())
        .unwrap();
    let parent_id = two_cycle.fund_lots[child_idx]
        .parent_lot_id
        .clone()
        .unwrap();
    let child_id = two_cycle.fund_lots[child_idx].id.clone();
    let parent_idx = two_cycle
        .fund_lots
        .iter()
        .position(|l| l.id == parent_id)
        .unwrap();
    two_cycle.fund_lots[parent_idx].parent_lot_id = Some(child_id);
    assert_eq!(
        LedgerInvariants::validate_snapshot(&two_cycle)
            .unwrap_err()
            .code(),
        codes::PROVENANCE_CYCLE
    );

    // Inject source_movement_id cycle -> PROVENANCE_CYCLE
    let mut mv_cycle = snap.clone();
    let m1 = mv_cycle.lot_movements[0].id.clone();
    let m2 = mv_cycle.lot_movements[1].id.clone();
    mv_cycle.lot_movements[0].source_movement_id = Some(m2);
    mv_cycle.lot_movements[1].source_movement_id = Some(m1);
    assert_eq!(
        LedgerInvariants::validate_snapshot(&mv_cycle)
            .unwrap_err()
            .code(),
        codes::PROVENANCE_CYCLE
    );
}

#[test]
fn prepare_at_revision_rejects_stale_and_insufficient_total_fails() {
    use std::collections::HashMap;
    struct MemStore {
        snap: LedgerSnapshot,
        ops: HashMap<String, (String, String, u64)>,
    }
    impl abacus_core::application::LedgerStore for MemStore {
        fn load_snapshot(&mut self) -> Result<LedgerSnapshot, abacus_core::CoreError> {
            Ok(self.snap.clone())
        }
        fn current_revision(&mut self) -> Result<u64, abacus_core::CoreError> {
            Ok(self.snap.revision)
        }
        fn check_idempotency(
            &mut self,
            key: &str,
            command_fingerprint: &str,
        ) -> Result<Option<abacus_core::application::CommitResult>, abacus_core::CoreError>
        {
            if let Some((op_id, fp, rev)) = self.ops.get(key) {
                if fp == command_fingerprint {
                    return Ok(Some(abacus_core::application::CommitResult {
                        operation_id: op_id.clone(),
                        revision: *rev,
                        idempotent_replay: true,
                    }));
                }
                return Err(abacus_core::CoreError::validation(
                    codes::IDEMPOTENCY_CONFLICT,
                    "idempotency conflict",
                ));
            }
            Ok(None)
        }
        fn commit_plan(
            &mut self,
            plan: &abacus_core::domain::ChangePlan,
            _kind: &str,
            key: &str,
            _at: i64,
        ) -> Result<abacus_core::application::CommitResult, abacus_core::CoreError> {
            if let Some((op_id, fp, rev)) = self.ops.get(key) {
                if fp == &plan.command_fingerprint {
                    return Ok(abacus_core::application::CommitResult {
                        operation_id: op_id.clone(),
                        revision: *rev,
                        idempotent_replay: true,
                    });
                }
                return Err(abacus_core::CoreError::validation(
                    codes::IDEMPOTENCY_CONFLICT,
                    "idempotency conflict",
                ));
            }
            let next = LedgerInvariants::validate_plan_on_snapshot(&self.snap, plan)?;
            self.ops.insert(
                key.to_owned(),
                (
                    plan.operation_id.clone(),
                    plan.command_fingerprint.clone(),
                    next.revision,
                ),
            );
            let rev = next.revision;
            self.snap = next;
            Ok(abacus_core::application::CommitResult {
                operation_id: plan.operation_id.clone(),
                revision: rev,
                idempotent_replay: false,
            })
        }
    }

    let coord = LedgerCoordinator::new_unlocked(MemStore {
        snap: base_snapshot(),
        ops: HashMap::new(),
    });
    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-a".into(),
                    budget_id: "b-a".into(),
                    pool_id: "pool-a".into(),
                    name: "A".into(),
                    amount: yuan("50.00"),
                    range: range("2026-09-01", "2026-09-30"),
                    recorded_at: FIXTURE_NOW,
                },
                today: date("2026-09-22"),
            },
            "k-a",
            false,
        )
        .unwrap();
    let err = coord
        .prepare_at_revision(
            &LedgerCommand::TransferFunds(TransferFundsInput {
                operation_id: "op-t".into(),
                from_pool_id: "pool-a".into(),
                to_pool_id: SAVINGS.into(),
                amount: yuan("10.00"),
                recorded_at: FIXTURE_NOW + 1,
            }),
            Some(0),
        )
        .unwrap_err();
    assert_eq!(err.code(), codes::STALE_PLAN);

    // W27: execute() idempotent replay & conflict for TransferFunds and RecoverFunds (including requested_amount: None after balance drained)
    let transfer_cmd = LedgerCommand::TransferFunds(TransferFundsInput {
        operation_id: "op-tr-idem".into(),
        from_pool_id: "pool-a".into(),
        to_pool_id: SAVINGS.into(),
        amount: yuan("50.00"),
        recorded_at: FIXTURE_NOW + 2,
    });
    let tr_r1 = coord.execute(&transfer_cmd, "k-tr-idem", false).unwrap();
    assert!(!tr_r1.idempotent_replay);
    let tr_replay = coord.execute(&transfer_cmd, "k-tr-idem", false).unwrap();
    assert!(tr_replay.idempotent_replay);
    assert_eq!(tr_replay.revision, tr_r1.revision);

    let transfer_diff_amt = LedgerCommand::TransferFunds(TransferFundsInput {
        operation_id: "op-tr-idem".into(),
        from_pool_id: "pool-a".into(),
        to_pool_id: SAVINGS.into(),
        amount: yuan("49.00"),
        recorded_at: FIXTURE_NOW + 2,
    });
    assert_eq!(
        coord
            .execute(&transfer_diff_amt, "k-tr-idem", false)
            .unwrap_err()
            .code(),
        codes::IDEMPOTENCY_CONFLICT
    );

    let recover_cmd = LedgerCommand::RecoverFunds(RecoverFundsInput {
        operation_id: "op-rec-idem".into(),
        request: RecoveryRequest {
            target_pool_id: "pool-a".into(),
            scope: RecoveryScope::TransferOperation {
                operation_id: "op-tr-idem".into(),
            },
            requested_amount: None,
        },
        replacement_selections: vec![],
        recorded_at: FIXTURE_NOW + 3,
    });
    let rec_r1 = coord.execute(&recover_cmd, "k-rec-idem", false).unwrap();
    assert!(!rec_r1.idempotent_replay);
    // Replay after full recovery (outstanding_outflow == 0) must still return idempotent_replay == true
    let rec_replay = coord.execute(&recover_cmd, "k-rec-idem", false).unwrap();
    assert!(rec_replay.idempotent_replay);
    assert_eq!(rec_replay.revision, rec_r1.revision);

    let recover_diff_sel = LedgerCommand::RecoverFunds(RecoverFundsInput {
        operation_id: "op-rec-idem".into(),
        request: RecoveryRequest {
            target_pool_id: "pool-a".into(),
            scope: RecoveryScope::TransferOperation {
                operation_id: "op-tr-idem".into(),
            },
            requested_amount: None,
        },
        replacement_selections: vec![ReplacementSelection {
            lot_id: "op-a:lot:1".into(),
            amount: yuan("10.00"),
        }],
        recorded_at: FIXTURE_NOW + 3,
    });
    assert_eq!(
        coord
            .execute(&recover_diff_sel, "k-rec-idem", false)
            .unwrap_err()
            .code(),
        codes::IDEMPOTENCY_CONFLICT
    );
}

#[test]
fn partial_recovery_does_not_double_count_same_origin_lots() {
    let mut snap = base_snapshot();
    // Budget A (100) transfers 100 to Budget B (0 other funds), B spends 40 -> only 60 remains in B.
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-a".into(),
                budget_id: "b-a".into(),
                pool_id: "pool-a".into(),
                name: "A".into(),
                amount: yuan("100.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b-b".into(),
                pool_id: "pool-b".into(),
                name: "B".into(),
                amount: yuan("10.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW + 1,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    snap = apply(
        &snap,
        &ImpactPlanner::plan_transfer_funds(
            &snap,
            &TransferFundsInput {
                operation_id: "op-a-to-b".into(),
                from_pool_id: "pool-a".into(),
                to_pool_id: "pool-b".into(),
                amount: yuan("100.00"),
                recorded_at: FIXTURE_NOW + 2,
            },
        )
        .unwrap(),
    );
    // Spend 50 in B: consumes original 10 + 40 of transferred 100 -> 60 same-origin remains, 0 replacement.
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-b-exp".into(),
                transaction_id: "tx-b-exp".into(),
                amount: yuan("50.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 3),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b-b".into()],
                note: "消耗".into(),
            },
        )
        .unwrap(),
    );

    let partial = ProvenanceResolver::analyze_recovery(
        &snap,
        &RecoveryRequest {
            target_pool_id: "pool-a".into(),
            scope: RecoveryScope::TransferOperation {
                operation_id: "op-a-to-b".into(),
            },
            requested_amount: Some(yuan("30.00")),
        },
    )
    .unwrap();
    assert_eq!(partial.same_origin_available_total, yuan("60.00"));
    assert_eq!(partial.max_replacement_available, Money::ZERO);
    assert_eq!(partial.max_recoverable_amount, yuan("60.00"));
    assert!(partial.replacement_candidates.is_empty());
    assert!(partial.is_feasible);
    assert!(!partial.requires_replacement_selection);

    let over_req = RecoveryRequest {
        target_pool_id: "pool-a".into(),
        scope: RecoveryScope::TransferOperation {
            operation_id: "op-a-to-b".into(),
        },
        requested_amount: Some(yuan("70.00")),
    };
    let over_analysis = ProvenanceResolver::analyze_recovery(&snap, &over_req).unwrap();
    assert!(!over_analysis.is_feasible);
    assert_eq!(over_analysis.max_recoverable_amount, yuan("60.00"));
    let over_err = ImpactPlanner::plan_recover_funds(
        &snap,
        &RecoverFundsInput {
            operation_id: "op-rec-over".into(),
            request: over_req,
            replacement_selections: vec![],
            recorded_at: FIXTURE_NOW + 4,
        },
    )
    .unwrap_err();
    assert_eq!(
        over_err.code(),
        ErrorCode::InsufficientRecoverableFunds.as_str()
    );
}

#[test]
fn refund_releases_more_than_ten_lots_in_exact_reverse_fifo_order() {
    let mut snap = base_snapshot();
    snap = apply(
        &snap,
        &ImpactPlanner::plan_create_budget(
            &snap,
            &CreateBudgetInput {
                operation_id: "op-b".into(),
                budget_id: "b1".into(),
                pool_id: "pool-b1".into(),
                name: "B1".into(),
                amount: yuan("10.00"),
                range: range("2026-09-01", "2026-09-30"),
                recorded_at: FIXTURE_NOW,
            },
            date("2026-09-22"),
        )
        .unwrap(),
    );
    // Add 11 more lots (total 12 lots of 10.00 each, created_order 1..=12)
    for i in 1..=11 {
        snap = apply(
            &snap,
            &ImpactPlanner::plan_record_income(
                &snap,
                &RecordIncomeInput {
                    operation_id: format!("op-lot-{i}"),
                    transaction_id: format!("tx-lot-{i}"),
                    amount: yuan("10.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + i),
                    category_id: None,
                    allocations: vec![IncomeAllocationInput {
                        target_pool_id: "pool-b1".into(),
                        amount: yuan("10.00"),
                    }],
                    note: format!("lot {i}"),
                },
            )
            .unwrap(),
        );
    }
    // Single expense of 120 consumes all 12 lots (cons:1..=cons:12)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_expense(
            &snap,
            &RecordExpenseInput {
                operation_id: "op-e-12".into(),
                transaction_id: "tx-e-12".into(),
                amount: yuan("120.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 20),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b1".into()],
                note: "12片段".into(),
            },
        )
        .unwrap(),
    );
    // Refund 15.00 must release 10.00 from lot #12 (op-lot-11:lot:1) and 5.00 from lot #11 (op-lot-10:lot:1)
    snap = apply(
        &snap,
        &ImpactPlanner::plan_record_refund(
            &snap,
            &RecordRefundInput {
                operation_id: "op-ref-15".into(),
                transaction_id: "tx-ref-15".into(),
                original_expense_id: "tx-e-12".into(),
                amount: yuan("15.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 21),
                note: "逆序退".into(),
            },
        )
        .unwrap(),
    );
    let releases: Vec<&LotMovement> = snap
        .lot_movements
        .iter()
        .filter(|m| m.operation_id == "op-ref-15" && m.kind == LotMovementKind::Release)
        .collect();
    assert_eq!(releases.len(), 2);
    assert_eq!(releases[0].lot_id.as_deref(), Some("op-lot-11:lot:1"));
    assert_eq!(releases[0].amount, yuan("10.00"));
    assert_eq!(releases[1].lot_id.as_deref(), Some("op-lot-10:lot:1"));
    assert_eq!(releases[1].amount, yuan("5.00"));
}
