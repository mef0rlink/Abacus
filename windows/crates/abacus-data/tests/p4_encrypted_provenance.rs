use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{LedgerCommand, LedgerCoordinator, LedgerStore};
use abacus_core::domain::{
    ChangePlan, CreateBudgetInput, DateRange, IncomeAllocationInput, LedgerDate, LedgerInvariants,
    LotMovement, LotMovementKind, Money, RecordExpenseInput, RecordIncomeInput, RecordRefundInput,
    RecoverFundsInput, RecoveryRequest, RecoveryScope, ReplacementSelection, TransactionTimestamps,
    TransferFundsInput,
};
use abacus_core::{codes, ErrorCode};
use abacus_data::{
    Dek, LedgerSchema, SqlCipherDatabase, SqlCipherLedgerStore, SAVINGS_POOL_ID,
    UNALLOCATED_POOL_ID,
};

const FIXTURE_NOW: i64 = 1_790_049_600;

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p4-data-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn date(s: &str) -> LedgerDate {
    LedgerDate::parse(s).unwrap()
}

fn yuan(s: &str) -> Money {
    Money::from_yuan_str(s).unwrap()
}

fn ts(d: &str, t: i64) -> TransactionTimestamps {
    TransactionTimestamps::new(t, date(d), t)
}

#[test]
fn encrypted_multi_hop_transfer_recovery_exact_refund_and_no_auto_archive() {
    let dir = unique_dir("multi-hop");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let today = date("2026-09-22");
    let r = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    {
        let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();
        let coord = LedgerCoordinator::new_unlocked(store);

        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-ba".into(),
                        budget_id: "b-a".into(),
                        pool_id: "pool-a".into(),
                        name: "预算甲".into(),
                        amount: yuan("100.00"),
                        range: r,
                        recorded_at: FIXTURE_NOW,
                    },
                    today,
                },
                "k-ba",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-bb".into(),
                        budget_id: "b-b".into(),
                        pool_id: "pool-b".into(),
                        name: "预算乙".into(),
                        amount: yuan("20.00"),
                        range: r,
                        recorded_at: FIXTURE_NOW + 1,
                    },
                    today,
                },
                "k-bb",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::RecordIncome(RecordIncomeInput {
                    operation_id: "op-inc".into(),
                    transaction_id: "tx-inc".into(),
                    amount: yuan("50.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + 2),
                    category_id: None,
                    allocations: vec![IncomeAllocationInput {
                        target_pool_id: UNALLOCATED_POOL_ID.into(),
                        amount: yuan("50.00"),
                    }],
                    note: "备用金_9921".into(),
                }),
                "k-inc",
                false,
            )
            .unwrap();

        // A -> savings (100) -> B (70) -> spend 40 -> B -> savings (25)
        coord
            .execute(
                &LedgerCommand::TransferFunds(TransferFundsInput {
                    operation_id: "op-a-sav".into(),
                    from_pool_id: "pool-a".into(),
                    to_pool_id: SAVINGS_POOL_ID.into(),
                    amount: yuan("100.00"),
                    recorded_at: FIXTURE_NOW + 3,
                }),
                "k-a-sav",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::TransferFunds(TransferFundsInput {
                    operation_id: "op-sav-b".into(),
                    from_pool_id: SAVINGS_POOL_ID.into(),
                    to_pool_id: "pool-b".into(),
                    amount: yuan("70.00"),
                    recorded_at: FIXTURE_NOW + 4,
                }),
                "k-sav-b",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: "op-exp-b".into(),
                    transaction_id: "tx-exp-b".into(),
                    amount: yuan("40.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + 5),
                    category_id: None,
                    budget_ids: vec!["b-b".into()],
                    note: "餐饮_8812".into(),
                }),
                "k-exp-b",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::TransferFunds(TransferFundsInput {
                    operation_id: "op-b-sav".into(),
                    from_pool_id: "pool-b".into(),
                    to_pool_id: SAVINGS_POOL_ID.into(),
                    amount: yuan("25.00"),
                    recorded_at: FIXTURE_NOW + 6,
                }),
                "k-b-sav",
                false,
            )
            .unwrap();

        // Preview recovery (zero writes)
        let rev_before = coord.current_revision().unwrap();
        let req = RecoveryRequest {
            target_pool_id: "pool-a".into(),
            scope: RecoveryScope::TransferOperation {
                operation_id: "op-a-sav".into(),
            },
            requested_amount: None,
        };
        let preview = coord.with_store(|s| s.preview_fund_recovery(&req)).unwrap();
        assert_eq!(coord.current_revision().unwrap(), rev_before);
        assert_eq!(preview.shortfall_amount_cents, 2_000);
        assert!(preview.requires_replacement_selection);
        assert_eq!(preview.same_origin_legs.len(), 3);

        // Concurrent spend of unallocated lot triggers STALE_PLAN / zero write
        let stale_prep = coord
            .prepare(&LedgerCommand::RecoverFunds(RecoverFundsInput {
                operation_id: "op-rec-stale".into(),
                request: req.clone(),
                replacement_selections: vec![ReplacementSelection {
                    lot_id: "op-inc:lot:1".into(),
                    amount: yuan("20.00"),
                }],
                recorded_at: FIXTURE_NOW + 7,
            }))
            .unwrap();
        // Move 40 out of unallocated so only 10 remains -> advance revision
        coord
            .execute(
                &LedgerCommand::TransferFunds(TransferFundsInput {
                    operation_id: "op-drain".into(),
                    from_pool_id: UNALLOCATED_POOL_ID.into(),
                    to_pool_id: SAVINGS_POOL_ID.into(),
                    amount: yuan("40.00"),
                    recorded_at: FIXTURE_NOW + 8,
                }),
                "k-drain",
                false,
            )
            .unwrap();
        let counts_before = coord
            .with_store(|s| Ok(s.table_row_counts().unwrap()))
            .unwrap();
        let stale_err = coord.commit(&stale_prep, "k-rec-stale", false).unwrap_err();
        assert_eq!(stale_err.code(), codes::STALE_PLAN);
        assert_eq!(
            coord
                .with_store(|s| Ok(s.table_row_counts().unwrap()))
                .unwrap(),
            counts_before
        );

        // Re-prepare with stale replacement amount 20 from original lot (only 10 left!) -> fails, zero write
        let insuf_err = coord
            .execute(
                &LedgerCommand::RecoverFunds(RecoverFundsInput {
                    operation_id: "op-rec-insuf".into(),
                    request: req.clone(),
                    replacement_selections: vec![ReplacementSelection {
                        lot_id: "op-inc:lot:1".into(),
                        amount: yuan("20.00"),
                    }],
                    recorded_at: FIXTURE_NOW + 9,
                }),
                "k-rec-insuf",
                false,
            )
            .unwrap_err();
        assert_eq!(
            insuf_err.code(),
            ErrorCode::InsufficientRecoverableFunds.as_str()
        );
        assert_eq!(
            coord
                .with_store(|s| Ok(s.table_row_counts().unwrap()))
                .unwrap(),
            counts_before
        );

        // Recover with explicit selection across original unallocated lot (10) + savings child lot (10)
        let drain_child_id = coord
            .snapshot()
            .unwrap()
            .fund_lots
            .into_iter()
            .find(|l| l.origin_operation_id == "op-drain")
            .unwrap()
            .id;
        coord
            .execute(
                &LedgerCommand::RecoverFunds(RecoverFundsInput {
                    operation_id: "op-rec-ok".into(),
                    request: req,
                    replacement_selections: vec![
                        ReplacementSelection {
                            lot_id: "op-inc:lot:1".into(),
                            amount: yuan("10.00"),
                        },
                        ReplacementSelection {
                            lot_id: drain_child_id,
                            amount: yuan("10.00"),
                        },
                    ],
                    recorded_at: FIXTURE_NOW + 10,
                }),
                "k-rec-ok",
                false,
            )
            .unwrap();

        // Refund tx-exp-b in two partial refunds -> verify exact Release movements persisted
        coord
            .execute(
                &LedgerCommand::RecordRefund(RecordRefundInput {
                    operation_id: "op-ref-1".into(),
                    transaction_id: "tx-ref-1".into(),
                    original_expense_id: "tx-exp-b".into(),
                    amount: yuan("15.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + 11),
                    note: "退款1".into(),
                }),
                "k-ref-1",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::RecordRefund(RecordRefundInput {
                    operation_id: "op-ref-2".into(),
                    transaction_id: "tx-ref-2".into(),
                    original_expense_id: "tx-exp-b".into(),
                    amount: yuan("25.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + 12),
                    note: "退款2".into(),
                }),
                "k-ref-2",
                false,
            )
            .unwrap();

        // Check FundsView and zero budget_settlements (real auto-archive still disabled in P4)
        let funds_view = coord.with_store(|s| s.query_funds_view(today)).unwrap();
        assert_eq!(funds_view.savings_balance_cents, 3_000); // 40 drain - 10 used as replacement
        assert_eq!(funds_view.unallocated_balance_cents, 0);
        assert!(!funds_view.recent_transfers.is_empty());

        let counts = coord
            .with_store(|s| Ok(s.table_row_counts().unwrap()))
            .unwrap();
        assert_eq!(counts["budget_settlements"], 0);
    }

    // Reopen and validate all invariants + release rows + persisted recovery_links + duplicate release zero-write + zero plaintext
    let mut reopened =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW + 20).unwrap();
    let snap = reopened.load_snapshot().unwrap();
    LedgerInvariants::validate_snapshot(&snap).unwrap();
    assert!(snap
        .lot_movements
        .iter()
        .any(|m| m.kind == LotMovementKind::Release && m.source_movement_id.is_some()));

    // Verify replacement-funded recovery prevents double recovery across DB reopen
    let re_preview = reopened
        .preview_fund_recovery(&RecoveryRequest {
            target_pool_id: "pool-a".into(),
            scope: RecoveryScope::TransferOperation {
                operation_id: "op-a-sav".into(),
            },
            requested_amount: None,
        })
        .unwrap();
    assert_eq!(re_preview.already_returned_to_target_cents, 10_000);
    assert_eq!(re_preview.outstanding_outflow_cents, 0);
    assert!(!re_preview.is_feasible);

    // Inject duplicate/over-release ChangePlan directly into commit_plan -> DUPLICATE_RELEASE & zero write
    let counts_before_dup = reopened.table_row_counts().unwrap();
    let sample_rel = snap
        .lot_movements
        .iter()
        .find(|m| m.kind == LotMovementKind::Release && m.source_movement_id.is_some())
        .unwrap()
        .clone();
    let mut dup_plan = ChangePlan::empty("op-dup-rel", snap.revision, "dup_rel_fp");
    dup_plan.lot_movements_to_add.push(LotMovement {
        id: "mv-dup-rel-injected".into(),
        operation_id: "op-dup-rel".into(),
        pool_id: sample_rel.pool_id,
        lot_id: sample_rel.lot_id,
        kind: LotMovementKind::Release,
        amount: yuan("0.01"),
        source_movement_id: sample_rel.source_movement_id,
        created_at: FIXTURE_NOW + 25,
    });
    let dup_err = reopened
        .commit_plan(&dup_plan, "record_refund", "k-dup-rel", FIXTURE_NOW + 25)
        .unwrap_err();
    assert_eq!(dup_err.code(), codes::DUPLICATE_RELEASE);
    assert_eq!(reopened.table_row_counts().unwrap(), counts_before_dup);

    let db_bytes = fs::read(&db_path).unwrap();
    for secret in ["备用金_9921", "餐饮_8812"] {
        assert!(!db_bytes
            .windows(secret.len())
            .any(|w| w == secret.as_bytes()));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn v4_to_v5_migration_backfills_baseline_lots_and_deficits_idempotently() {
    let dir = unique_dir("migrate-v4");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();

    // Bootstrap v5 schema, then construct a realistic v4 DB:
    // rebuild ledger_meta with CHECK (schema_version >= 1) and version 4, drop fund_lots/lot_movements, seed postings.
    let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    LedgerSchema::migrate(&mut db, FIXTURE_NOW).unwrap();
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; \
             DROP TABLE lot_movements; \
             DROP TABLE fund_lots; \
             DROP TABLE ledger_meta; \
             CREATE TABLE ledger_meta ( \
                 id INTEGER PRIMARY KEY CHECK (id = 1), \
                 schema_version INTEGER NOT NULL CHECK (schema_version >= 1), \
                 revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0), \
                 created_at INTEGER NOT NULL, \
                 updated_at INTEGER NOT NULL \
             ); \
             INSERT INTO ledger_meta (id, schema_version, revision, created_at, updated_at) \
                 VALUES (1, 4, 3, 100, 100); \
             INSERT INTO operations (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
                 VALUES ('op-legacy', 'op-legacy', 'legacy', 'legacy', 'legacy', 3, 100); \
             INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                 VALUES ('b-pos', 'pool-b-pos', '正预算', 1000, '2026-09-01', '2026-09-30', 'active', 1, 100, 100); \
             INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                 VALUES ('b-neg', 'pool-b-neg', '超支预算', 1000, '2026-09-01', '2026-09-30', 'active', 1, 100, 100); \
             INSERT INTO pools (id, kind, budget_id) VALUES ('pool-b-pos', 'budget', 'b-pos'); \
             INSERT INTO pools (id, kind, budget_id) VALUES ('pool-b-neg', 'budget', 'b-neg'); \
             INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                 VALUES ('p1', 'op-legacy', 'pool-savings', 5000, NULL, 100); \
             INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                 VALUES ('p2', 'op-legacy', 'pool-b-pos', 1000, NULL, 100); \
             INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                 VALUES ('p3', 'op-legacy', 'pool-b-neg', -250, NULL, 100); \
             PRAGMA user_version = 4; \
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

    LedgerSchema::migrate(&mut db, FIXTURE_NOW + 10).unwrap();
    assert_eq!(db.user_version().unwrap(), 5);
    let meta_ver: i64 = db
        .connection()
        .query_row(
            "SELECT schema_version FROM ledger_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(meta_ver, 5);

    let mut store = SqlCipherLedgerStore::from_database(db).unwrap();
    let snap = store.load_snapshot().unwrap();
    LedgerInvariants::validate_snapshot(&snap).unwrap();
    assert_eq!(snap.fund_lots.len(), 2);
    assert_eq!(
        snap.lot_movements
            .iter()
            .filter(|m| m.kind == LotMovementKind::Deficit)
            .count(),
        1
    );

    // Re-running migrate is strictly idempotent
    drop(store);
    let mut reopened =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW + 20).unwrap();
    let snap2 = reopened.load_snapshot().unwrap();
    assert_eq!(snap2.fund_lots.len(), 2);
    assert_eq!(snap2.lot_movements.len(), snap.lot_movements.len());
    assert_eq!(snap2.revision, 3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn queries_resolve_non_default_singleton_pool_ids() {
    let dir = unique_dir("custom-singletons");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let today = date("2026-09-22");

    let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    LedgerSchema::migrate(&mut db, FIXTURE_NOW).unwrap();
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; \
             UPDATE pools SET id = 'custom-sav-id' WHERE kind = 'savings'; \
             UPDATE pools SET id = 'custom-unal-id' WHERE kind = 'unallocated'; \
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();

    let store = SqlCipherLedgerStore::from_database(db).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);
    coord
        .execute(
            &LedgerCommand::RecordIncome(RecordIncomeInput {
                operation_id: "op-i".into(),
                transaction_id: "tx-i".into(),
                amount: yuan("88.00"),
                timestamps: ts("2026-09-22", FIXTURE_NOW + 1),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "custom-sav-id".into(),
                    amount: yuan("88.00"),
                }],
                note: "自定义池ID".into(),
            }),
            "k-i",
            false,
        )
        .unwrap();

    let ov = coord.with_store(|s| s.query_overview(today)).unwrap();
    assert_eq!(ov.savings_balance_cents, 8_800);
    let fv = coord.with_store(|s| s.query_funds_view(today)).unwrap();
    assert_eq!(fv.savings_pool_id, "custom-sav-id");
    assert_eq!(fv.unallocated_pool_id, "custom-unal-id");
    assert_eq!(fv.savings_balance_cents, 8_800);

    let _ = fs::remove_dir_all(&dir);
}
