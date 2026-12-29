use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::{LedgerCommand, LedgerCoordinator, ThemeMode};
use abacus_core::domain::{
    BudgetStatus, CreateBudgetInput, CreateCategoryInput, DateRange, DeleteCategoryInput,
    IncomeAllocationInput, LedgerDate, Money, RecordExpenseInput, RecordIncomeInput,
    RecordRefundInput, RenameCategoryInput, TransactionKind, TransactionTimestamps,
    UpdateBudgetInput,
};
use abacus_data::{generate_id, Dek, SqlCipherLedgerStore, SAVINGS_POOL_ID, UNALLOCATED_POOL_ID};

fn unique_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "abacus-p3-queries-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const BASE_NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn ts(date: &str, recorded_at: i64) -> TransactionTimestamps {
    let d = LedgerDate::parse(date).unwrap();
    TransactionTimestamps::new(recorded_at, d, recorded_at)
}

#[test]
fn queries_overview_pagination_retroactive_refund_budgets_categories_and_theme() {
    let dir = unique_temp_dir("full");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, 1_750_000_000).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);

    let today = LedgerDate::parse("2026-09-22").unwrap();

    // Empty state check
    let empty_overview = coord.with_store(|s| s.query_overview(today)).unwrap();
    assert!(empty_overview.is_empty);
    assert_eq!(empty_overview.last_7_days.len(), 7);
    assert_eq!(empty_overview.last_7_days[0].date, "2026-09-16");
    assert_eq!(empty_overview.last_7_days[6].date, "2026-09-22");
    assert_eq!(
        coord.with_store(|s| s.read_theme_setting()).unwrap(),
        ThemeMode::System
    );

    // Theme persistence
    coord
        .with_store(|s| s.write_theme_setting(ThemeMode::Warm, 1_000))
        .unwrap();
    assert_eq!(
        coord.with_store(|s| s.read_theme_setting()).unwrap(),
        ThemeMode::Warm
    );

    // Create custom category, record expense, rename & delete category
    let cat_id = generate_id("cat");
    coord
        .execute(
            &LedgerCommand::CreateCategory(CreateCategoryInput {
                operation_id: "op-cat-1".to_owned(),
                category_id: cat_id.clone(),
                name: "咖啡".to_owned(),
                recorded_at: 1_010,
            }),
            "k-cat-1",
            false,
        )
        .unwrap();

    // Overlapping budgets: September (active), Trip (active overlapping), Oct (future)
    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b1".to_owned(),
                    budget_id: "b-sep".to_owned(),
                    pool_id: "pool-b-sep".to_owned(),
                    name: "九月餐饮".to_owned(),
                    amount: Money::from_cents(50_000),
                    range: DateRange::new(
                        LedgerDate::parse("2026-09-01").unwrap(),
                        LedgerDate::parse("2026-09-30").unwrap(),
                    )
                    .unwrap(),
                    recorded_at: 1_020,
                },
                today,
            },
            "k-b1",
            false,
        )
        .unwrap();

    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b2".to_owned(),
                    budget_id: "b-trip".to_owned(),
                    pool_id: "pool-b-trip".to_owned(),
                    name: "周末短途".to_owned(),
                    amount: Money::from_cents(20_000),
                    range: DateRange::new(
                        LedgerDate::parse("2026-09-20").unwrap(),
                        LedgerDate::parse("2026-09-25").unwrap(),
                    )
                    .unwrap(),
                    recorded_at: 1_030,
                },
                today,
            },
            "k-b2",
            false,
        )
        .unwrap();

    coord
        .execute(
            &LedgerCommand::UpdateBudget {
                input: UpdateBudgetInput {
                    operation_id: "op-b2-u".to_owned(),
                    budget_id: "b-trip".to_owned(),
                    name: "中秋短途".to_owned(),
                    amount: Money::from_cents(25_000),
                    range: DateRange::new(
                        LedgerDate::parse("2026-09-20").unwrap(),
                        LedgerDate::parse("2026-09-25").unwrap(),
                    )
                    .unwrap(),
                    unlink_out_of_range_expense_ids: vec![],
                    confirm_keep_out_of_range_expenses: false,
                    recorded_at: 1_040,
                },
                today,
            },
            "k-b2-u",
            false,
        )
        .unwrap();

    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b3".to_owned(),
                    budget_id: "b-oct".to_owned(),
                    pool_id: "pool-b-oct".to_owned(),
                    name: "十月预算".to_owned(),
                    amount: Money::from_cents(30_000),
                    range: DateRange::new(
                        LedgerDate::parse("2026-10-01").unwrap(),
                        LedgerDate::parse("2026-10-31").unwrap(),
                    )
                    .unwrap(),
                    recorded_at: 1_050,
                },
                today,
            },
            "k-b3",
            false,
        )
        .unwrap();

    // Expense on 2026-09-22 linked to both overlapping budgets
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-e1".to_owned(),
                transaction_id: "tx-e1".to_owned(),
                amount: Money::from_cents(10_000),
                timestamps: ts("2026-09-22", BASE_NOW + 100),
                category_id: Some(cat_id.clone()),
                budget_ids: vec!["b-sep".to_owned(), "b-trip".to_owned()],
                note: "联名手冲".to_owned(),
            }),
            "k-e1",
            false,
        )
        .unwrap();

    // Backfilled expense in August (for cross-month refund test)
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-e-aug".to_owned(),
                transaction_id: "tx-e-aug".to_owned(),
                amount: Money::from_cents(8_000),
                timestamps: ts("2026-08-25", BASE_NOW + 110),
                category_id: None,
                budget_ids: vec!["b-sep".to_owned()],
                note: "网购外套".to_owned(),
            }),
            "k-e-aug",
            false,
        )
        .unwrap();

    // Partial refund arriving in September for August expense
    coord
        .execute(
            &LedgerCommand::RecordRefund(RecordRefundInput {
                operation_id: "op-r1".to_owned(),
                transaction_id: "tx-r1".to_owned(),
                original_expense_id: "tx-e-aug".to_owned(),
                amount: Money::from_cents(3_000),
                timestamps: ts("2026-09-21", BASE_NOW + 120),
                note: "退差价".to_owned(),
            }),
            "k-r1",
            false,
        )
        .unwrap();

    // Full refund on September expense (should disappear from refundable_expenses)
    coord
        .execute(
            &LedgerCommand::RecordRefund(RecordRefundInput {
                operation_id: "op-r2".to_owned(),
                transaction_id: "tx-r2".to_owned(),
                original_expense_id: "tx-e1".to_owned(),
                amount: Money::from_cents(4_000),
                timestamps: ts("2026-09-22", BASE_NOW + 130),
                note: "部分退款".to_owned(),
            }),
            "k-r2",
            false,
        )
        .unwrap();

    // Split income
    coord
        .execute(
            &LedgerCommand::RecordIncome(RecordIncomeInput {
                operation_id: "op-i1".to_owned(),
                transaction_id: "tx-i1".to_owned(),
                amount: Money::from_cents(100_000),
                timestamps: ts("2026-09-20", BASE_NOW + 140),
                category_id: None,
                allocations: vec![
                    IncomeAllocationInput {
                        target_pool_id: SAVINGS_POOL_ID.to_owned(),
                        amount: Money::from_cents(60_000),
                    },
                    IncomeAllocationInput {
                        target_pool_id: UNALLOCATED_POOL_ID.to_owned(),
                        amount: Money::from_cents(40_000),
                    },
                ],
                note: "月薪".to_owned(),
            }),
            "k-i1",
            false,
        )
        .unwrap();

    // Rename & delete custom category -> tx-e1 must keep snapshot "咖啡"
    coord
        .execute(
            &LedgerCommand::RenameCategory(RenameCategoryInput {
                operation_id: "op-cat-2".to_owned(),
                category_id: cat_id.clone(),
                new_name: "饮品".to_owned(),
                recorded_at: 1_150,
            }),
            "k-cat-2",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::DeleteCategory(DeleteCategoryInput {
                operation_id: "op-cat-3".to_owned(),
                category_id: cat_id.clone(),
                deleted_at: 1_160,
            }),
            "k-cat-3",
            false,
        )
        .unwrap();

    // Verify overview
    let ov = coord.with_store(|s| s.query_overview(today)).unwrap();
    assert!(!ov.is_empty);
    assert_eq!(ov.month_totals.gross_expense_cents, 10_000);
    // Only tx-r2 offsets September expense; tx-r1 offsets August expense
    assert_eq!(ov.month_totals.retroactive_refunds_cents, 4_000);
    assert_eq!(ov.month_totals.net_expense_cents, 6_000);
    assert_eq!(ov.month_totals.total_income_cents, 100_000);
    assert_eq!(ov.month_totals.net_cashflow_cents, 94_000);
    // Both tx-r1 (3000) and tx-r2 (4000) arrived in September
    assert_eq!(ov.month_totals.period_refund_arrivals_cents, 7_000);
    assert_eq!(ov.savings_balance_cents, 60_000);
    assert_eq!(ov.unallocated_balance_cents, 40_000);
    assert_eq!(ov.active_budgets.len(), 2);

    // 2026-09-22 net expense = 10000 - 4000 = 6000
    assert_eq!(ov.last_7_days[6].date, "2026-09-22");
    assert_eq!(ov.last_7_days[6].gross_expense_cents, 10_000);
    assert_eq!(ov.last_7_days[6].retroactive_refund_cents, 4_000);
    assert_eq!(ov.last_7_days[6].net_expense_cents, 6_000);

    // Verify pagination & clamping
    let page1 = coord
        .with_store(|s| s.query_ledger_page(None, 2, 0))
        .unwrap();
    assert_eq!(page1.total_count, 5);
    assert_eq!(page1.items.len(), 2);
    assert!(page1.has_more);

    let clamped = coord
        .with_store(|s| s.query_ledger_page(None, 999, 0))
        .unwrap();
    assert_eq!(clamped.limit, 100);
    assert_eq!(clamped.items.len(), 5);
    assert!(!clamped.has_more);

    let e1_item = clamped.items.iter().find(|t| t.id == "tx-e1").unwrap();
    assert_eq!(e1_item.category_name_snapshot, "咖啡");
    assert_eq!(e1_item.linked_budgets.len(), 2);
    assert_eq!(e1_item.refunded_cents, 4_000);
    assert_eq!(e1_item.refundable_cents, 6_000);

    let refund_page = coord
        .with_store(|s| s.query_ledger_page(Some(TransactionKind::Refund), 10, 0))
        .unwrap();
    assert_eq!(refund_page.total_count, 2);

    let income_page = coord
        .with_store(|s| s.query_ledger_page(Some(TransactionKind::Income), 10, 0))
        .unwrap();
    assert_eq!(income_page.items[0].income_allocations.len(), 2);
    assert_eq!(
        income_page.items[0].income_allocations[0].target_name,
        "储蓄资金池"
    );

    // Budgets view with append-only history & derived statuses
    let bv = coord.with_store(|s| s.query_budgets_view(today)).unwrap();
    assert_eq!(bv.budgets.len(), 3);
    assert_eq!(bv.budgets[0].summary.status, BudgetStatus::Active);
    assert_eq!(bv.budgets[2].summary.status, BudgetStatus::Future);
    let trip = bv
        .budgets
        .iter()
        .find(|b| b.summary.id == "b-trip")
        .unwrap();
    assert_eq!(trip.change_count, 1);
    let trip_changes = coord
        .with_store(|s| s.query_budget_changes("b-trip", 20, 0))
        .unwrap();
    assert_eq!(trip_changes.total_count, 1);
    assert_eq!(trip_changes.items[0].old_name, "周末短途");
    assert_eq!(trip_changes.items[0].new_name, "中秋短途");

    // Deleted category hidden from categories view
    let cv = coord.with_store(|s| s.query_categories_view()).unwrap();
    assert_eq!(cv.categories.len(), 10);
    assert!(cv.categories.iter().all(|c| c.id != cat_id));

    // Refundable options
    let meta = coord
        .with_store(|s| s.query_quick_entry_meta(today, None))
        .unwrap();
    assert_eq!(meta.refundable_expenses.len(), 2);
    let aug_opt = meta
        .refundable_expenses
        .iter()
        .find(|x| x.id == "tx-e-aug")
        .unwrap();
    assert_eq!(aug_opt.refundable_cents, 5_000);
    assert_eq!(aug_opt.linked_budget_names, vec!["九月餐饮"]);

    // Exhaust refund on tx-e1 and confirm it disappears from refundable options
    coord
        .execute(
            &LedgerCommand::RecordRefund(RecordRefundInput {
                operation_id: "op-r3".to_owned(),
                transaction_id: "tx-r3".to_owned(),
                original_expense_id: "tx-e1".to_owned(),
                amount: Money::from_cents(6_000),
                timestamps: ts("2026-09-22", BASE_NOW + 200),
                note: "退余款".to_owned(),
            }),
            "k-r3",
            false,
        )
        .unwrap();
    let meta2 = coord
        .with_store(|s| s.query_quick_entry_meta(today, None))
        .unwrap();
    assert_eq!(meta2.refundable_expenses.len(), 1);
    assert_eq!(meta2.refundable_expenses[0].id, "tx-e-aug");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn w10_budget_net_spent_and_total_funded_after_income_and_transfer() {
    let dir = unique_temp_dir("w10");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, BASE_NOW).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);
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
                    operation_id: "op-b1".to_owned(),
                    budget_id: "b1".to_owned(),
                    pool_id: "pool-b1".to_owned(),
                    name: "餐饮".to_owned(),
                    amount: Money::from_cents(10_000),
                    range,
                    recorded_at: BASE_NOW,
                },
                today,
            },
            "k-b1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-e1".to_owned(),
                transaction_id: "tx-e1".to_owned(),
                amount: Money::from_cents(6_000),
                timestamps: ts("2026-09-22", BASE_NOW + 1),
                category_id: None,
                budget_ids: vec!["b1".to_owned()],
                note: "晚餐".to_owned(),
            }),
            "k-e1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordIncome(RecordIncomeInput {
                operation_id: "op-i1".to_owned(),
                transaction_id: "tx-i1".to_owned(),
                amount: Money::from_cents(8_000),
                timestamps: ts("2026-09-22", BASE_NOW + 2),
                category_id: None,
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-b1".to_owned(),
                    amount: Money::from_cents(8_000),
                }],
                note: "补贴".to_owned(),
            }),
            "k-i1",
            false,
        )
        .unwrap();

    let bv = coord.with_store(|s| s.query_budgets_view(today)).unwrap();
    let b1 = &bv.budgets[0].summary;
    assert_eq!(b1.balance_cents, 12_000);
    assert_eq!(b1.spent_cents, 6_000);
    assert_eq!(b1.total_funded_cents, 18_000);

    // Partial refund reduces net spent cleanly
    coord
        .execute(
            &LedgerCommand::RecordRefund(RecordRefundInput {
                operation_id: "op-r1".to_owned(),
                transaction_id: "tx-r1".to_owned(),
                original_expense_id: "tx-e1".to_owned(),
                amount: Money::from_cents(2_000),
                timestamps: ts("2026-09-22", BASE_NOW + 3),
                note: "退".to_owned(),
            }),
            "k-r1",
            false,
        )
        .unwrap();
    let bv2 = coord.with_store(|s| s.query_budgets_view(today)).unwrap();
    let b1_after = &bv2.budgets[0].summary;
    assert_eq!(b1_after.balance_cents, 14_000);
    assert_eq!(b1_after.spent_cents, 4_000);
    assert_eq!(b1_after.total_funded_cents, 18_000);

    // Transfer out 30 to savings lowers total_funded_cents without inflating spent_cents
    coord
        .execute(
            &LedgerCommand::TransferFunds(abacus_core::domain::TransferFundsInput {
                operation_id: "op-tr".to_owned(),
                from_pool_id: "pool-b1".to_owned(),
                to_pool_id: SAVINGS_POOL_ID.to_owned(),
                amount: Money::from_cents(3_000),
                recorded_at: BASE_NOW + 4,
            }),
            "k-tr",
            false,
        )
        .unwrap();
    let bv3 = coord.with_store(|s| s.query_budgets_view(today)).unwrap();
    let b1_tr = &bv3.budgets[0].summary;
    assert_eq!(b1_tr.balance_cents, 11_000);
    assert_eq!(b1_tr.spent_cents, 4_000);
    assert_eq!(b1_tr.total_funded_cents, 15_000);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn w13_selected_expense_beyond_50_included_and_w15_max_business_sums_safe() {
    let dir = unique_temp_dir("w13-w15");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, BASE_NOW).unwrap();
    let coord = LedgerCoordinator::new_unlocked(store);
    let today = LedgerDate::parse("2026-09-22").unwrap();

    for i in 1..=55 {
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-e-{i}"),
                    transaction_id: format!("tx-e-{i:02}"),
                    amount: Money::from_cents(100 * i),
                    timestamps: ts("2026-09-22", BASE_NOW + i),
                    category_id: None,
                    budget_ids: vec![],
                    note: format!("消费{i}"),
                }),
                &format!("k-e-{i}"),
                false,
            )
            .unwrap();
    }

    let meta_default = coord
        .with_store(|s| s.query_quick_entry_meta(today, None))
        .unwrap();
    assert_eq!(meta_default.refundable_expenses.len(), 50);
    assert!(!meta_default
        .refundable_expenses
        .iter()
        .any(|x| x.id == "tx-e-01"));

    let meta_with_oldest = coord
        .with_store(|s| s.query_quick_entry_meta(today, Some("tx-e-01")))
        .unwrap();
    assert_eq!(meta_with_oldest.refundable_expenses.len(), 51);
    let oldest = meta_with_oldest
        .refundable_expenses
        .iter()
        .find(|x| x.id == "tx-e-01")
        .unwrap();
    assert_eq!(oldest.refundable_cents, 100);

    // W15: two max-business-amount expenses sum cleanly without SQLite overflow
    for idx in 1..=2 {
        coord
            .execute(
                &LedgerCommand::RecordExpense(RecordExpenseInput {
                    operation_id: format!("op-max-{idx}"),
                    transaction_id: format!("tx-max-{idx}"),
                    amount: Money::MAX_BUSINESS_AMOUNT,
                    timestamps: ts("2026-09-22", BASE_NOW + 100 + idx),
                    category_id: None,
                    budget_ids: vec![],
                    note: format!("上限{idx}"),
                }),
                &format!("k-max-{idx}"),
                false,
            )
            .unwrap();
    }
    let ov = coord.with_store(|s| s.query_overview(today)).unwrap();
    assert!(ov.month_totals.gross_expense_cents > Money::MAX_BUSINESS_AMOUNT_CENTS);
    let page = coord
        .with_store(|s| s.query_ledger_page(None, 20, 0))
        .unwrap();
    assert_eq!(page.total_count, 57);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn w29_benchmark_10k_lots_commit_expense() {
    use std::time::Instant;

    let dir = unique_temp_dir("w29-10k");
    let db_path = dir.join("ledger.db");
    let dek = Dek::generate();
    let store = SqlCipherLedgerStore::open_and_migrate(&db_path, &dek, BASE_NOW).unwrap();
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let range = DateRange::new(
        LedgerDate::parse("2026-09-01").unwrap(),
        LedgerDate::parse("2026-09-30").unwrap(),
    )
    .unwrap();

    // Seed 1 budget + 10,000 fund_lots directly via single transaction
    {
        let conn = store.database().connection();
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute(
            "INSERT INTO operations (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
             VALUES ('op-seed', 'op-seed', 'seed', 'seed', 'seed', 1, ?1)",
            rusqlite::params![BASE_NOW],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
             VALUES ('b1', 'pool-b1', '基准预算', 1000000, '2026-09-01', '2026-09-30', 'active', 1, ?1, ?1)",
            rusqlite::params![BASE_NOW],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-b1', 'budget', 'b1')",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
             VALUES ('post-seed', 'op-seed', 'pool-b1', 1000000, NULL, ?1)",
            rusqlite::params![BASE_NOW],
        )
        .unwrap();
        {
            let mut lot_stmt = tx
                .prepare_cached(
                    "INSERT INTO fund_lots (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
                     VALUES (?1, 'pool-b1', 'op-seed', NULL, 100, ?2, ?3)",
                )
                .unwrap();
            let mut mv_stmt = tx
                .prepare_cached(
                    "INSERT INTO lot_movements (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                     VALUES (?1, 'op-seed', 'pool-b1', ?2, 'issue', 100, NULL, ?3)",
                )
                .unwrap();
            for i in 1i64..=10_000 {
                let lid = format!("lot-{i:05}");
                let mid = format!("mv-{i:05}");
                lot_stmt
                    .execute(rusqlite::params![lid, i, BASE_NOW])
                    .unwrap();
                mv_stmt
                    .execute(rusqlite::params![mid, lid, BASE_NOW])
                    .unwrap();
            }
        }
        tx.execute("UPDATE ledger_meta SET revision = 1 WHERE id = 1", [])
            .unwrap();
        tx.commit().unwrap();
    }

    let coord = LedgerCoordinator::new_unlocked(store);
    let _ = today;
    let _ = range;
    let cmd = LedgerCommand::RecordExpense(RecordExpenseInput {
        operation_id: "op-bench".to_owned(),
        transaction_id: "tx-bench".to_owned(),
        amount: Money::from_cents(250),
        timestamps: ts("2026-09-22", BASE_NOW + 1),
        category_id: None,
        budget_ids: vec!["b1".to_owned()],
        note: "10k bench".to_owned(),
    });
    let start = Instant::now();
    coord.execute(&cmd, "k-bench", false).unwrap();
    let elapsed_ms = start.elapsed().as_millis();
    println!("W29_10K_COMMIT_MS={elapsed_ms}");
    let _ = std::fs::remove_dir_all(&dir);
}
