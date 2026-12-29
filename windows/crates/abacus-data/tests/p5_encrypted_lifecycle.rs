use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{
    LedgerCommand, LedgerCoordinator, LedgerFilter, LedgerStore, StatisticsGranularity,
};
use abacus_core::domain::{
    ArchiveBudgetInput, AttachExpensesToBudgetInput, CreateBudgetInput, DateRange,
    ExtendBudgetInput, IncomeAllocationInput, LedgerDate, LedgerInvariants, Money,
    PurgeTrashGroupInput, RecordExpenseInput, RecordIncomeInput, RecordRefundInput,
    ReplacementSelection, RetroactiveExpenseInput, SoftDeleteTransactionInput, TransactionKind,
    TransactionTimestamps, TransferFundsInput, UpdateBudgetInput, DEFAULT_TRASH_RETENTION_SECONDS,
};
use abacus_data::{
    Dek, SqlCipherLedgerStore, SAVINGS_POOL_ID, UNALLOCATED_POOL_ID, UNCATEGORIZED_FILTER_KEY,
};

const FIXTURE_NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p5-data-{label}-{}-{nanos}",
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
fn encrypted_scenarios_d_e_purge_zero_plaintext_and_statistics() {
    let dir = unique_dir("de-stats");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let sep_today = date("2026-09-22");
    let aug_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();
    let sep_range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    {
        let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();
        let coord = LedgerCoordinator::new_unlocked(store);

        // Create expired Aug budget (100) and archive it -> savings = 100
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-ba".into(),
                        budget_id: "b-a".into(),
                        pool_id: "pool-a".into(),
                        name: "八月旅行".into(),
                        amount: yuan("100.00"),
                        range: aug_range,
                        recorded_at: FIXTURE_NOW - 40 * 86_400,
                    },
                    today: date("2026-08-10"),
                },
                "k-ba",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
                    operation_id: "op-arch-a".into(),
                    budget_id: "b-a".into(),
                    today: sep_today,
                    recorded_at: FIXTURE_NOW - 10,
                }),
                "k-arch-a",
                false,
            )
            .unwrap();

        // Transfer 60 from savings -> budget B (Sep), spend 40 (consumes 40 of A's money)
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-bb".into(),
                        budget_id: "b-b".into(),
                        pool_id: "pool-b".into(),
                        name: "九月预算".into(),
                        amount: yuan("0.01"),
                        range: sep_range,
                        recorded_at: FIXTURE_NOW - 9,
                    },
                    today: sep_today,
                },
                "k-bb",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::TransferFunds(TransferFundsInput {
                    operation_id: "op-sav-b".into(),
                    from_pool_id: SAVINGS_POOL_ID.into(),
                    to_pool_id: "pool-b".into(),
                    amount: yuan("60.00"),
                    recorded_at: FIXTURE_NOW - 8,
                }),
                "k-sav-b",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: "op-eb".into(),
                    transaction_id: "tx-eb".into(),
                    amount: yuan("40.01"),
                    timestamps: ts("2026-09-10", FIXTURE_NOW - 7),
                    category_id: Some("cat-preset-01".into()),
                    budget_ids: vec!["b-b".into()],
                    note: "餐饮聚会".into(),
                }),
                "k-eb",
                false,
            )
            .unwrap();

        // Uncategorized Aug expense (20) backfilled into archived b-a -> triggers clawback of 20
        coord
            .execute(
                &LedgerCommand::RecordExpenseRetroactive(RetroactiveExpenseInput {
                    expense: RecordExpenseInput {
                        operation_id: "op-retro".into(),
                        transaction_id: "tx-retro".into(),
                        amount: yuan("20.00"),
                        timestamps: ts("2026-08-25", FIXTURE_NOW - 6),
                        category_id: None,
                        budget_ids: vec!["b-a".into()],
                        note: "八月补记".into(),
                    },
                    replacement_selections: BTreeMap::new(),
                }),
                "k-retro",
                false,
            )
            .unwrap();

        // Cross-month refund arriving in September for August expense
        coord
            .execute(
                &LedgerCommand::RecordRefund(RecordRefundInput {
                    operation_id: "op-rf-aug".into(),
                    transaction_id: "tx-rf-aug".into(),
                    original_expense_id: "tx-retro".into(),
                    amount: yuan("5.00"),
                    timestamps: ts("2026-09-21", FIXTURE_NOW - 5),
                    note: "跨月退差".into(),
                }),
                "k-rf-aug",
                false,
            )
            .unwrap();

        // Income to unallocated (50) as replacement candidate for re-extending b-a
        coord
            .execute(
                &LedgerCommand::RecordIncome(RecordIncomeInput {
                    operation_id: "op-inc".into(),
                    transaction_id: "tx-inc".into(),
                    amount: yuan("50.00"),
                    timestamps: ts("2026-09-20", FIXTURE_NOW - 4),
                    category_id: None,
                    allocations: vec![IncomeAllocationInput {
                        target_pool_id: UNALLOCATED_POOL_ID.into(),
                        amount: yuan("50.00"),
                    }],
                    note: "兼职收入".into(),
                }),
                "k-inc",
                false,
            )
            .unwrap();

        // Re-extend b-a to 2026-09-30 (carried is 85, same-origin: savings=25 + b-b=20 = 45, shortfall=40)
        let ext_prev = coord
            .with_store(|s| s.preview_extend_budget("b-a", date("2026-09-30"), sep_today))
            .unwrap();
        assert!(ext_prev.is_feasible);
        assert!(ext_prev.requires_replacement_selection);
        assert_eq!(ext_prev.recovery_previews[0].shortfall_amount_cents, 4_000);

        coord
            .execute(
                &LedgerCommand::ExtendBudget(ExtendBudgetInput {
                    operation_id: "op-ext".into(),
                    budget_id: "b-a".into(),
                    new_end_date: date("2026-09-30"),
                    today: sep_today,
                    replacement_selections: vec![ReplacementSelection {
                        lot_id: "op-inc:lot:1".into(),
                        amount: yuan("40.00"),
                    }],
                    recorded_at: FIXTURE_NOW,
                }),
                "k-ext",
                false,
            )
            .unwrap();

        // Missed-period expense query returns tx-eb (2026-09-10)
        let missed = coord
            .with_store(|s| s.query_missed_expenses_for_budget("b-a", None, None, 30, 0))
            .unwrap();
        assert_eq!(missed.items.len(), 1);
        assert_eq!(missed.items[0].id, "tx-eb");

        // Attach tx-eb manually
        coord
            .execute(
                &LedgerCommand::AttachExpensesToBudget(AttachExpensesToBudgetInput {
                    operation_id: "op-att".into(),
                    budget_id: "b-a".into(),
                    expense_ids: vec!["tx-eb".into()],
                    today: sep_today,
                    recorded_at: FIXTURE_NOW + 1,
                }),
                "k-att",
                false,
            )
            .unwrap();

        // Secret expense -> soft delete -> 30d purge -> verify de-identified & scrubbed
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: "op-sec".into(),
                    transaction_id: "tx-sec".into(),
                    amount: yuan("12.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + 2),
                    category_id: Some("cat-preset-02".into()),
                    budget_ids: vec![],
                    note: "绝密销毁备注_7731".into(),
                }),
                "k-sec",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
                    operation_id: "op-del-sec".into(),
                    group_id: "grp-sec".into(),
                    transaction_id: "tx-sec".into(),
                    replacement_selections: BTreeMap::new(),
                    deleted_at: FIXTURE_NOW + 3,
                }),
                "k-del-sec",
                false,
            )
            .unwrap();
        let tv = coord
            .with_store(|s| s.query_trash_view(FIXTURE_NOW + 3))
            .unwrap();
        assert_eq!(tv.groups.len(), 1);
        assert_eq!(tv.groups[0].remaining_days, 30);

        let (exp_b, exp_t) = coord
            .with_store(|s| {
                s.query_maintenance_candidates(
                    sep_today,
                    FIXTURE_NOW + 3 + DEFAULT_TRASH_RETENTION_SECONDS,
                )
            })
            .unwrap();
        assert!(exp_b.is_empty());
        assert_eq!(exp_t, vec!["grp-sec"]);

        coord
            .execute(
                &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
                    operation_id: "op-purge-sec".into(),
                    group_id: "grp-sec".into(),
                    evacuate_to_pool_id: None,
                    purged_at: FIXTURE_NOW + 3 + DEFAULT_TRASH_RETENTION_SECONDS,
                }),
                "k-purge-sec",
                false,
            )
            .unwrap();

        // Filtered ledger: uncategorized filter isolates tx-retro & tx-inc
        let uncat = coord
            .with_store(|s| {
                s.query_ledger_filtered(
                    &LedgerFilter {
                        category_id: Some(UNCATEGORIZED_FILTER_KEY.into()),
                        ..LedgerFilter::default()
                    },
                    20,
                    0,
                )
            })
            .unwrap();
        assert!(uncat.items.iter().any(|t| t.id == "tx-retro"));
        assert!(uncat.items.iter().all(|t| t.category_id.is_none()));

        // Statistics across granularities
        let month_stats = coord
            .with_store(|s| s.query_statistics(StatisticsGranularity::Month, sep_today, None, None))
            .unwrap();
        assert_eq!(month_stats.start_date, date("2026-09-01"));
        assert_eq!(month_stats.end_date, date("2026-09-30"));
        assert_eq!(month_stats.totals.total_income_cents, 5_000);
        assert_eq!(month_stats.totals.period_refund_arrivals_cents, 500);
        assert_eq!(month_stats.totals.net_expense_cents, 4_001);
        assert_eq!(month_stats.totals.retroactive_refunds_cents, 0);
        assert_eq!(month_stats.category_breakdown.len(), 1);
        assert_eq!(month_stats.category_breakdown[0].share_bps, 10_000);
        assert_eq!(month_stats.monthly_savings.len(), 6);

        let aug_stats = coord
            .with_store(|s| {
                s.query_statistics(StatisticsGranularity::Month, date("2026-08-15"), None, None)
            })
            .unwrap();
        assert_eq!(aug_stats.totals.gross_expense_cents, 2_000);
        assert_eq!(aug_stats.totals.retroactive_refunds_cents, 500);
        assert_eq!(aug_stats.totals.net_expense_cents, 1_500);
        assert_eq!(aug_stats.category_breakdown[0].category_name, "未分类");

        let week_stats = coord
            .with_store(|s| s.query_statistics(StatisticsGranularity::Week, sep_today, None, None))
            .unwrap();
        assert_eq!(week_stats.start_date, date("2026-09-21"));
        assert_eq!(week_stats.end_date, date("2026-09-27"));

        let year_stats = coord
            .with_store(|s| s.query_statistics(StatisticsGranularity::Year, sep_today, None, None))
            .unwrap();
        assert_eq!(year_stats.trend.len(), 12);
    }

    // Reopen and validate all invariants + zero plaintext for purged note
    let mut reopened =
        SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW + 100).unwrap();
    let snap = reopened.load_snapshot().unwrap();
    LedgerInvariants::validate_snapshot(&snap).unwrap();

    let db_bytes = fs::read(&db_path).unwrap();
    assert!(!db_bytes
        .windows("绝密销毁备注_7731".len())
        .any(|w| w == "绝密销毁备注_7731".as_bytes()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn review_budget_purge_scrubs_history_and_archived_total_funded_and_pool_flag() {
    let dir = unique_dir("review-fixes");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let sep_today = date("2026-09-22");
    let aug_range = DateRange::new(date("2026-08-01"), date("2026-08-31")).unwrap();

    {
        let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();
        let coord = LedgerCoordinator::new_unlocked(store);

        // 1. Create Aug budget (100), spend 40, archive -> balance 0, spent 40, carried 60
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: "op-ba".into(),
                        budget_id: "b-a".into(),
                        pool_id: "pool-a".into(),
                        name: "私密原预算名_881".into(),
                        amount: yuan("100.00"),
                        range: aug_range,
                        recorded_at: FIXTURE_NOW - 40 * 86_400,
                    },
                    today: date("2026-08-10"),
                },
                "k-ba",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::UpdateBudget {
                    input: UpdateBudgetInput {
                        operation_id: "op-ba-ren".into(),
                        budget_id: "b-a".into(),
                        name: "私密新预算名_882".into(),
                        amount: yuan("100.00"),
                        range: aug_range,
                        unlink_out_of_range_expense_ids: vec![],
                        confirm_keep_out_of_range_expenses: false,
                        recorded_at: FIXTURE_NOW - 39 * 86_400,
                    },
                    today: date("2026-08-10"),
                },
                "k-ba-ren",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: "op-ea".into(),
                    transaction_id: "tx-ea".into(),
                    amount: yuan("40.00"),
                    timestamps: ts("2026-08-15", FIXTURE_NOW - 35 * 86_400),
                    category_id: Some("cat-preset-01".into()),
                    budget_ids: vec!["b-a".into()],
                    note: "消费".into(),
                }),
                "k-ea",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
                    operation_id: "op-arch-a".into(),
                    budget_id: "b-a".into(),
                    today: sep_today,
                    recorded_at: FIXTURE_NOW - 10,
                }),
                "k-arch-a",
                false,
            )
            .unwrap();

        let bv = coord
            .with_store(|s| s.query_budgets_view(sep_today))
            .unwrap();
        let ba = &bv
            .budgets
            .iter()
            .find(|b| b.summary.id == "b-a")
            .unwrap()
            .summary;
        assert_eq!(ba.balance_cents, 0);
        assert_eq!(ba.spent_cents, 4_000);
        assert_eq!(ba.settled_carried_cents, 6_000);
        assert_eq!(
            ba.total_funded_cents,
            ba.balance_cents + ba.spent_cents + ba.settled_carried_cents
        );

        let fv = coord.with_store(|s| s.query_funds_view(sep_today)).unwrap();
        let pool_a = fv.pools.iter().find(|p| p.id == "pool-a").unwrap();
        assert!(pool_a.is_archived);
        assert!(pool_a.name.contains("2026-08-01~2026-08-31"));

        // Soft-delete & permanently purge budget -> scrubs both budget name and budget_changes history
        coord
            .execute(
                &LedgerCommand::SoftDeleteBudget(abacus_core::domain::SoftDeleteBudgetInput {
                    operation_id: "op-del-ba".into(),
                    group_id: "grp-ba".into(),
                    budget_id: "b-a".into(),
                    evacuate_to_pool_id: None,
                    deleted_at: FIXTURE_NOW,
                }),
                "k-del-ba",
                false,
            )
            .unwrap();
        coord
            .execute(
                &LedgerCommand::PurgeTrashGroup(PurgeTrashGroupInput {
                    operation_id: "op-purge-ba".into(),
                    group_id: "grp-ba".into(),
                    evacuate_to_pool_id: None,
                    purged_at: FIXTURE_NOW + 1,
                }),
                "k-purge-ba",
                false,
            )
            .unwrap();

        let hist = coord
            .with_store(|s| s.query_budget_changes("b-a", 10, 0))
            .unwrap();
        assert_eq!(hist.total_count, 1);
        assert_eq!(
            hist.items[0].old_name,
            abacus_core::domain::PURGED_BUDGET_PLACEHOLDER
        );
        assert_eq!(
            hist.items[0].new_name,
            abacus_core::domain::PURGED_BUDGET_PLACEHOLDER
        );
    }

    let db_bytes = fs::read(&db_path).unwrap();
    for secret in ["私密原预算名_881", "私密新预算名_882"] {
        assert!(!db_bytes
            .windows(secret.len())
            .any(|w| w == secret.as_bytes()));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn w09_concurrent_read_snapshot_consistency() {
    let dir = unique_dir("w09");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let writer_store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();
    let writer_coord = LedgerCoordinator::new_unlocked(writer_store);
    let reader_store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();

    let done = Arc::new(AtomicBool::new(false));
    let done_r = Arc::clone(&done);
    let reader_handle = thread::spawn(move || {
        for _ in 0..80 {
            let page = reader_store
                .query_ledger_filtered(&LedgerFilter::default(), 100, 0)
                .unwrap();
            assert_eq!(page.total_count as usize, page.items.len());
            let sum_exp: i64 = page
                .items
                .iter()
                .filter(|t| t.kind == TransactionKind::Expense)
                .map(|t| t.amount_cents)
                .sum();
            assert_eq!(page.totals.gross_expense_cents, sum_exp);
            if done_r.load(Ordering::Relaxed) {
                break;
            }
        }
    });

    for i in 1..=60 {
        writer_coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-c-{i}"),
                    transaction_id: format!("tx-c-{i}"),
                    amount: Money::from_cents(100),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + i),
                    category_id: None,
                    budget_ids: vec![],
                    note: format!("c-{i}"),
                }),
                &format!("k-c-{i}"),
                false,
            )
            .unwrap();
    }
    done.store(true, Ordering::Relaxed);
    reader_handle.join().unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn w18_same_second_budget_changes_ordered_by_revision_desc_and_w30_plan_and_count() {
    let dir = unique_dir("w18-w30");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);
    let today = date("2026-09-22");
    let range = DateRange::new(date("2026-09-01"), date("2026-09-30")).unwrap();

    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b".into(),
                    budget_id: "b1".into(),
                    pool_id: "pool-b1".into(),
                    name: "初始".into(),
                    amount: yuan("100.00"),
                    range,
                    recorded_at: FIXTURE_NOW,
                },
                today,
            },
            "k-b",
            false,
        )
        .unwrap();

    // W18: two edits in the exact same second; first operation gets lexicographically LARGER id ("z-op")
    coord
        .execute(
            &LedgerCommand::UpdateBudget {
                input: UpdateBudgetInput {
                    operation_id: "z-op-first".into(),
                    budget_id: "b1".into(),
                    name: "第一次修改".into(),
                    amount: yuan("120.00"),
                    range,
                    unlink_out_of_range_expense_ids: vec![],
                    confirm_keep_out_of_range_expenses: false,
                    recorded_at: FIXTURE_NOW,
                },
                today,
            },
            "k-u1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::UpdateBudget {
                input: UpdateBudgetInput {
                    operation_id: "a-op-second".into(),
                    budget_id: "b1".into(),
                    name: "第二次修改".into(),
                    amount: yuan("150.00"),
                    range,
                    unlink_out_of_range_expense_ids: vec![],
                    confirm_keep_out_of_range_expenses: false,
                    recorded_at: FIXTURE_NOW,
                },
                today,
            },
            "k-u2",
            false,
        )
        .unwrap();

    let bv = coord.with_store(|s| s.query_budgets_view(today)).unwrap();
    assert_eq!(bv.budgets[0].change_count, 2);
    let hist = coord
        .with_store(|s| s.query_budget_changes("b1", 10, 0))
        .unwrap();
    assert_eq!(hist.total_count, 2);
    assert_eq!(hist.items[0].new_name, "第二次修改");
    assert_eq!(hist.items[1].new_name, "第一次修改");

    // Seed 30 expenses linked to b1 and check EXPLAIN QUERY PLAN & constant SQL count
    for i in 1..=30 {
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-e-{i}"),
                    transaction_id: format!("tx-e-{i:02}"),
                    amount: yuan("1.00"),
                    timestamps: ts("2026-09-22", FIXTURE_NOW + i),
                    category_id: Some("cat-preset-01".into()),
                    budget_ids: vec!["b1".into()],
                    note: format!("消费-{i}"),
                }),
                &format!("k-e-{i}"),
                false,
            )
            .unwrap();
    }

    // W30: verify EXPLAIN QUERY PLAN uses partial covering indexes without TEMP B-TREE sort
    coord
        .with_store(|s| {
            let conn = s.database().connection();
            let mut stmt = conn
                .prepare(
                    "EXPLAIN QUERY PLAN \
                     SELECT id, type, amount_cents, occurred_at, accounting_date, recorded_at, \
                            category_id, category_name_snapshot, original_expense_id, note \
                     FROM transactions \
                     WHERE deleted_at IS NULL \
                     ORDER BY accounting_date DESC, recorded_at DESC, id DESC \
                     LIMIT 30 OFFSET 0",
                )
                .unwrap();
            let details: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let joined = details.join(" | ");
            assert!(
                joined.contains("idx_transactions_active_order"),
                "expected active index, got: {joined}"
            );
            assert!(
                !joined.contains("USE TEMP B-TREE"),
                "unexpected temp b-tree sort: {joined}"
            );

            let mut stmt_typed = conn
                .prepare(
                    "EXPLAIN QUERY PLAN \
                     SELECT id, type, amount_cents, occurred_at, accounting_date, recorded_at, \
                            category_id, category_name_snapshot, original_expense_id, note \
                     FROM transactions \
                     WHERE deleted_at IS NULL AND type = 'expense' \
                     ORDER BY accounting_date DESC, recorded_at DESC, id DESC \
                     LIMIT 30 OFFSET 0",
                )
                .unwrap();
            let details_t: Vec<String> = stmt_typed
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let joined_t = details_t.join(" | ");
            assert!(
                joined_t.contains("idx_transactions_active_type_order"),
                "expected active type index, got: {joined_t}"
            );
            assert!(
                !joined_t.contains("USE TEMP B-TREE"),
                "unexpected temp b-tree sort: {joined_t}"
            );
            Ok(())
        })
        .unwrap();

    let page = coord
        .with_store(|s| s.query_ledger_filtered(&LedgerFilter::default(), 30, 0))
        .unwrap();
    assert_eq!(page.items.len(), 30);
    assert!(page.items.iter().all(|t| t.linked_budgets.len() == 1));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn randomized_sqlcipher_sequence_matches_full_recomputation() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn range(&mut self, max: usize) -> usize {
            (self.next() as usize) % max
        }
    }

    let dir = unique_dir("rng-sqlcipher");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, FIXTURE_NOW).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);

    let today = date("2026-09-22");
    let mut now = FIXTURE_NOW;
    let mut seq = 1usize;
    let mut rng = Rng(0x5A1C_9955_2026_1224);

    for (bid, pid, s, e, amt) in [
        ("b1", "pool-b1", "2026-09-01", "2026-09-30", "800.00"),
        ("b-old", "pool-b-old", "2026-08-01", "2026-08-31", "200.00"),
    ] {
        coord
            .execute(
                &LedgerCommand::CreateBudget {
                    input: CreateBudgetInput {
                        operation_id: format!("op-seed-{seq}"),
                        budget_id: bid.into(),
                        pool_id: pid.into(),
                        name: bid.into(),
                        amount: yuan(amt),
                        range: DateRange::new(date(s), date(e)).unwrap(),
                        recorded_at: now,
                    },
                    today: date("2026-08-15"),
                },
                &format!("k-seed-{seq}"),
                false,
            )
            .unwrap();
        seq += 1;
        now += 1;
    }

    let mut accepted = 0usize;
    for _ in 0..100 {
        seq += 1;
        now += 1;
        let op_id = format!("op-r-{seq}");
        let key = format!("k-r-{seq}");
        let snap = coord.snapshot().unwrap();
        let cmd_opt = match rng.range(7) {
            0..=1 => {
                let amt = Money::from_cents((100 + rng.range(8_000)) as i64);
                let day = 1 + rng.range(22);
                let d_str = format!("2026-09-{day:02}");
                let bids = if rng.range(2) == 0 {
                    vec!["b1".to_owned()]
                } else {
                    vec![]
                };
                let cat = if rng.range(3) == 0 {
                    None
                } else {
                    Some(format!("cat-preset-{:02}", 1 + rng.range(10)))
                };
                Some(LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: op_id,
                    transaction_id: format!("tx-{seq}"),
                    amount: amt,
                    timestamps: ts(&d_str, now),
                    category_id: cat,
                    budget_ids: bids,
                    note: format!("n-{seq}"),
                }))
            }
            2 => {
                let amt = Money::from_cents((500 + rng.range(9_000)) as i64);
                let target = if rng.range(2) == 0 {
                    SAVINGS_POOL_ID
                } else {
                    UNALLOCATED_POOL_ID
                };
                Some(LedgerCommand::RecordIncome(RecordIncomeInput {
                    operation_id: op_id,
                    transaction_id: format!("tx-{seq}"),
                    amount: amt,
                    timestamps: ts("2026-09-20", now),
                    category_id: None,
                    allocations: vec![IncomeAllocationInput {
                        target_pool_id: target.to_owned(),
                        amount: amt,
                    }],
                    note: format!("i-{seq}"),
                }))
            }
            3 => {
                let exps: Vec<_> = snap
                    .transactions
                    .iter()
                    .filter(|t| t.deleted_at.is_none() && t.kind == TransactionKind::Expense)
                    .collect();
                exps.get(rng.range(exps.len().max(1))).map(|e| {
                    LedgerCommand::RecordRefund(RecordRefundInput {
                        operation_id: op_id,
                        transaction_id: format!("tx-{seq}"),
                        original_expense_id: e.id.clone(),
                        amount: Money::from_cents((100 + rng.range(1_500)) as i64),
                        timestamps: ts("2026-09-22", now),
                        note: format!("rf-{seq}"),
                    })
                })
            }
            4 => Some(LedgerCommand::ArchiveBudget(ArchiveBudgetInput {
                operation_id: op_id,
                budget_id: "b-old".to_owned(),
                today,
                recorded_at: now,
            })),
            5 => {
                let active: Vec<_> = snap
                    .transactions
                    .iter()
                    .filter(|t| t.deleted_at.is_none())
                    .collect();
                active.get(rng.range(active.len().max(1))).map(|t| {
                    LedgerCommand::SoftDeleteTransaction(SoftDeleteTransactionInput {
                        operation_id: op_id,
                        group_id: format!("grp-{seq}"),
                        transaction_id: t.id.clone(),
                        replacement_selections: BTreeMap::new(),
                        deleted_at: now,
                    })
                })
            }
            _ => snap
                .trash_groups
                .get(rng.range(snap.trash_groups.len().max(1)))
                .map(|g| {
                    LedgerCommand::RestoreTrashGroup(abacus_core::domain::RestoreTrashGroupInput {
                        operation_id: op_id,
                        group_id: g.group_id.clone(),
                        today,
                        replacement_selections: BTreeMap::new(),
                        unlink_deleted_budgets: false,
                        recorded_at: now,
                    })
                }),
        };

        if let Some(cmd) = cmd_opt {
            if let Ok(res) = coord.execute(&cmd, &key, true) {
                let _ = res;
                accepted += 1;
                let s = coord.snapshot().unwrap();
                let sep_range = today.month_range().unwrap();
                let expected_sep =
                    abacus_core::domain::compute_period_summary(&s.transactions, sep_range)
                        .unwrap();
                let ov = coord.with_store(|st| st.query_overview(today)).unwrap();
                assert_eq!(
                    ov.month_totals.net_expense_cents,
                    expected_sep.net_expense.cents()
                );
                assert_eq!(
                    ov.month_totals.total_income_cents,
                    expected_sep.total_income.cents()
                );
                let stats = coord
                    .with_store(|st| {
                        st.query_statistics(StatisticsGranularity::Month, today, None, None)
                    })
                    .unwrap();
                assert_eq!(
                    stats.totals.net_expense_cents,
                    expected_sep.net_expense.cents()
                );
                assert_eq!(
                    stats.totals.retroactive_refunds_cents,
                    expected_sep.retroactive_refunds.cents()
                );
                let bv = coord.with_store(|st| st.query_budgets_view(today)).unwrap();
                for b in &bv.budgets {
                    let exp_bal =
                        abacus_core::domain::compute_pool_balance(&b.summary.pool_id, &s.postings)
                            .unwrap()
                            .cents();
                    assert_eq!(b.summary.balance_cents, exp_bal);
                }
                let page = coord
                    .with_store(|st| st.query_ledger_filtered(&LedgerFilter::default(), 100, 0))
                    .unwrap();
                assert_eq!(
                    page.total_count as usize,
                    s.transactions
                        .iter()
                        .filter(|t| t.deleted_at.is_none())
                        .count()
                );
            }
        }
    }

    assert!(
        accepted >= 50,
        "expected >= 50 accepted random SQLCipher ops, got {accepted}"
    );
    let _ = fs::remove_dir_all(&dir);
}
