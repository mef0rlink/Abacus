use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use abacus_core::domain::{
    LedgerDate, RecurringCadence, RecurringExecutionMode, RecurringOccurrence,
    RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate,
};
use abacus_data::{Dek, LedgerSchema, SqlCipherDatabase, SqlCipherLedgerStore};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("{prefix}-{}", abacus_data::generate_uuid_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

fn setup_store(prefix: &str) -> (TempDir, PathBuf, Dek, SqlCipherLedgerStore) {
    let dir = TempDir::new(prefix);
    let db_path = dir.0.join("ledger.db");
    let dek = Dek::generate();
    let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    LedgerSchema::migrate(&mut db, NOW).unwrap();
    let store = SqlCipherLedgerStore::from_database(db).unwrap();
    (dir, db_path, dek, store)
}

fn seed_categories_and_budgets(db_path: &Path, dek: &Dek, extra_count: usize) {
    let mut seed_db = SqlCipherDatabase::open(db_path, dek).unwrap();
    let tx = seed_db.begin_immediate().unwrap();
    {
        let mut cat_stmt = tx
            .prepare_cached(
                "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
                 VALUES (?1, ?2, 0, ?3, ?4, NULL)",
            )
            .unwrap();
        let mut b_stmt = tx
            .prepare_cached(
                "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 10000, '2026-09-01', '2026-09-30', 'active', 1, ?4, ?4)",
            )
            .unwrap();
        let mut p_stmt = tx
            .prepare_cached("INSERT INTO pools (id, kind, budget_id) VALUES (?1, 'budget', ?2)")
            .unwrap();
        for i in 0..extra_count {
            let cid = format!("cat-extra-{i:04}");
            let cname = format!("扩展分类{i:04}");
            cat_stmt
                .execute(rusqlite::params![cid, cname, (i as i64) + 100, NOW])
                .unwrap();

            let bid = format!("bdg-extra-{i:04}");
            let pid = format!("pool-extra-{i:04}");
            let bname = format!("扩展预算{i:04}");
            b_stmt
                .execute(rusqlite::params![bid, pid, bname, NOW])
                .unwrap();
            p_stmt.execute(rusqlite::params![pid, bid]).unwrap();
        }
    }
    tx.commit().unwrap();
}

#[test]
fn h6_bounded_options_scale_10_500_5000_constant_payload_size() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let mut byte_sizes = Vec::new();

    for extra in [0_usize, 500_usize, 5_000_usize] {
        let (_dir, db_path, dek, store) = setup_store(&format!("h6-scale-{extra}"));
        seed_categories_and_budgets(&db_path, &dek, extra);

        let meta = store.query_quick_entry_meta(today, None).unwrap();
        let json_bytes = serde_json::to_vec(&meta).unwrap().len();
        byte_sizes.push(json_bytes);

        assert!(
            meta.categories.len() <= 50,
            "categories must be bounded <= 50"
        );
        assert!(meta.budgets.len() <= 50, "budgets must be bounded <= 50");
        assert_eq!(meta.categories_total_count, (10 + extra) as u64);
        assert_eq!(meta.budgets_total_count, extra as u64);
        assert_eq!(meta.categories_has_more, extra > 40);
        assert_eq!(meta.budgets_has_more, extra > 50);
    }

    // Payload bytes must stay bounded between 500 and 5,000 options (O(1) page size).
    assert!(
        byte_sizes[2] <= byte_sizes[1] + 512,
        "expected O(1) JSON payload between 500 and 5000 options: {byte_sizes:?}"
    );
}

#[test]
fn h6_category_and_budget_search_pagination_and_pinned_selected_hydration() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let (_dir, db_path, dek, store) = setup_store("h6-search-pin");
    seed_categories_and_budgets(&db_path, &dek, 120);

    // Mark one category deleted, one budget deleted, and one archived.
    {
        let mut seed_db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = seed_db.begin_immediate().unwrap();
        tx.execute(
            "UPDATE categories SET deleted_at = ?1 WHERE id = 'cat-extra-0118'",
            [NOW],
        )
        .unwrap();
        tx.execute(
            "UPDATE budgets SET status = 'deleted' WHERE id = 'bdg-extra-0118'",
            [],
        )
        .unwrap();
        tx.execute(
            "UPDATE budgets SET status = 'archived', start_date = '2026-08-01', end_date = '2026-08-31' WHERE id = 'bdg-extra-0115'",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let sel_cats = vec!["cat-extra-0119".to_owned(), "cat-extra-0118".to_owned()];
    let c_page = store
        .query_category_options(Some("000"), 10, 0, &sel_cats)
        .unwrap();
    assert_eq!(c_page.items.len(), 10);
    assert!(!c_page.has_more);
    assert_eq!(c_page.selected_items.len(), 1);
    assert_eq!(c_page.selected_items[0].id, "cat-extra-0119");

    let sel_bids = vec!["bdg-extra-0119".to_owned(), "bdg-extra-0118".to_owned()];
    let sel_pids = vec!["pool-extra-0117".to_owned()];
    let b_page = store
        .query_budget_options(today, None, false, 20, 0, &sel_bids, &sel_pids)
        .unwrap();
    assert_eq!(b_page.items.len(), 20);
    assert!(b_page.has_more);
    assert_eq!(b_page.total_count, 118); // 120 - 1 deleted - 1 archived
    let hydrated_ids: Vec<&str> = b_page
        .selected_items
        .iter()
        .map(|b| b.id.as_str())
        .collect();
    assert!(hydrated_ids.contains(&"bdg-extra-0119"));
    assert!(hydrated_ids.contains(&"bdg-extra-0117"));
    assert!(!hydrated_ids.contains(&"bdg-extra-0118"));

    // Archived budget visible when include_archived = true.
    let b_with_arch = store
        .query_budget_options(today, Some("0115"), true, 20, 0, &[], &[])
        .unwrap();
    assert_eq!(b_with_arch.items.len(), 1);
    assert_eq!(b_with_arch.items[0].id, "bdg-extra-0115");

    // Quick entry meta pins selected IDs outside first 50 while excluding deleted IDs.
    let meta = store
        .query_quick_entry_meta_with_selected(
            today,
            None,
            Some("cat-extra-0119"),
            &sel_bids,
            &sel_pids,
        )
        .unwrap();
    assert!(meta.categories.iter().any(|c| c.id == "cat-extra-0119"));
    assert!(!meta.categories.iter().any(|c| c.id == "cat-extra-0118"));
    assert!(meta.budgets.iter().any(|b| b.id == "bdg-extra-0119"));
    assert!(meta.budgets.iter().any(|b| b.id == "bdg-extra-0117"));
    assert!(!meta.budgets.iter().any(|b| b.id == "bdg-extra-0118"));
}

#[test]
fn h6_recurring_view_batches_recorded_snapshots_and_bounds_options() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let (_dir, db_path, dek, mut store) = setup_store("h6-recurring-batch");
    seed_categories_and_budgets(&db_path, &dek, 120);

    let rule = RecurringRule {
        id: "rec-batch".into(),
        name: "批量规则".into(),
        template: RecurringRuleTemplate {
            amount_cents: 1000,
            cadence: RecurringCadence::Daily,
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: today.add_days(-50).unwrap(),
            category_id: Some("cat-extra-0119".into()),
            budget_ids: vec!["bdg-extra-0119".into()],
            note: "模板备注".into(),
            paused_intervals: vec![],
            schedule_effective_from: None,
            history_segments: vec![],
            pending_snapshots: BTreeMap::new(),
        },
        is_enabled: true,
        created_at: NOW,
        updated_at: NOW,
    };
    store.create_recurring_rule(&rule).unwrap();

    // Seed 50 recorded transactions directly.
    {
        let mut seed_db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = seed_db.begin_immediate().unwrap();
        for i in 0..50_i64 {
            let d = today.add_days(-i).unwrap().to_iso_string();
            let tid = format!("tx-rec-{i:02}");
            tx.execute(
                "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, category_id, category_name_snapshot, original_expense_id, note, deleted_at) \
                 VALUES (?1, 'expense', 1000, ?2, ?3, ?2, 'cat-extra-0119', '扩展分类0119', NULL, '已记备注', NULL)",
                rusqlite::params![tid, NOW - i, d],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents) \
                 VALUES (?1, 'bdg-extra-0119', 1000)",
                [&tid],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    for i in 0..50_i64 {
        let d = today.add_days(-i).unwrap();
        store
            .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
                id: format!("occ-{i:02}"),
                rule_id: "rec-batch".into(),
                occurrence_key: d.to_iso_string(),
                due_date: d,
                status: RecurringOccurrenceStatus::Recorded,
                transaction_id: Some(format!("tx-rec-{i:02}")),
                created_at: NOW - i,
            })
            .unwrap();
    }

    let view = store.query_recurring_view(today, 30, 0).unwrap();
    assert!(view.categories.len() <= 50);
    assert!(view.budgets.len() <= 50);
    assert_eq!(view.categories_total_count, 130);
    assert_eq!(view.budgets_total_count, 120);
    assert!(view.categories_has_more);
    assert!(view.budgets_has_more);
    assert_eq!(view.recent_occurrences.len(), 50);
    assert_eq!(view.rules[0].category_name, "扩展分类0119");
    assert_eq!(view.rules[0].budget_names, vec!["扩展预算0119"]);
    assert_eq!(
        view.recent_occurrences[0].budget_names,
        vec!["扩展预算0119"]
    );
    assert_eq!(view.recent_occurrences[0].note, "已记备注");
}

#[test]
fn h6_trash_view_is_paginated_and_clamps_out_of_range_offset() {
    let (_dir, db_path, dek, store) = setup_store("h6-trash-paged");
    {
        let mut seed_db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = seed_db.begin_immediate().unwrap();
        for i in 0..75_i64 {
            let tid = format!("tx-tr-{i:03}");
            let gid = format!("grp-tr-{i:03}");
            tx.execute(
                "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, category_id, category_name_snapshot, original_expense_id, note, deleted_at) \
                 VALUES (?1, 'expense', 100, ?2, '2026-09-22', ?2, NULL, '未分类', NULL, '删', ?2)",
                rusqlite::params![tid, NOW + i],
            )
            .unwrap();
            let member_json = format!("[{{\"kind\":\"transaction\",\"id\":\"{tid}\"}}]");
            tx.execute(
                "INSERT INTO trash_groups (group_id, member_refs, deleted_at, purge_after) \
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![gid, member_json, NOW + i, NOW + i + 86_400 * 30],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let p1 = store.query_trash_view_paged(NOW, 30, 0).unwrap();
    assert_eq!(p1.total_count, 75);
    assert_eq!(p1.limit, 30);
    assert_eq!(p1.offset, 0);
    assert!(p1.has_more);
    assert_eq!(p1.groups.len(), 30);

    let p_last = store.query_trash_view_paged(NOW, 30, 999).unwrap();
    assert_eq!(p_last.total_count, 75);
    assert_eq!(p_last.offset, 60);
    assert!(!p_last.has_more);
    assert_eq!(p_last.groups.len(), 15);
}

#[test]
fn f05_x2_selected_ids_verify_205_chunked_report_missing_and_flag_cap_truncation() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let (_dir, db_path, dek, store) = setup_store("f05-x2-chunked");
    seed_categories_and_budgets(&db_path, &dek, 210);

    {
        let mut seed_db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
        let tx = seed_db.begin_immediate().unwrap();
        tx.execute(
            "UPDATE categories SET deleted_at = ?1 WHERE id = 'cat-extra-0209'",
            [NOW],
        )
        .unwrap();
        tx.execute(
            "UPDATE budgets SET status = 'deleted' WHERE id = 'bdg-extra-0209'",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let mut sel_bids: Vec<String> = (0..205).map(|i| format!("bdg-extra-{i:04}")).collect();
    sel_bids.push("bdg-extra-0209".to_owned());
    let sel_pids = vec![
        "pool-savings".to_owned(),
        "pool-extra-0208".to_owned(),
        "pool-extra-0209".to_owned(),
    ];

    let meta = store
        .query_quick_entry_meta_with_selected(
            today,
            None,
            Some("cat-extra-0209"),
            &sel_bids,
            &sel_pids,
        )
        .unwrap();
    assert!(!meta.selected_ids_truncated);
    assert_eq!(meta.missing_selected_category_ids, vec!["cat-extra-0209"]);
    assert_eq!(meta.missing_selected_budget_ids, vec!["bdg-extra-0209"]);
    assert_eq!(meta.missing_selected_pool_ids, vec!["pool-extra-0209"]);
    for i in 0..205 {
        let id = format!("bdg-extra-{i:04}");
        assert!(
            meta.budgets.iter().any(|b| b.id == id),
            "expected valid selected budget {id} to be returned"
        );
    }
    assert!(meta.budgets.iter().any(|b| b.pool_id == "pool-extra-0208"));

    // Exceeding MAX_SELECTED_OPTION_IDS must set selected_ids_truncated and never falsely mark
    // beyond-cap IDs as missing.
    let cap = abacus_data::storage::MAX_SELECTED_OPTION_IDS;
    let over_cap_bids: Vec<String> = (0..(cap + 5)).map(|i| format!("bdg-cap-{i:05}")).collect();
    let capped_meta = store
        .query_quick_entry_meta_with_selected(today, None, None, &over_cap_bids, &[])
        .unwrap();
    assert!(capped_meta.selected_ids_truncated);
    assert_eq!(capped_meta.missing_selected_budget_ids.len(), cap);
    for i in cap..(cap + 5) {
        let omitted = format!("bdg-cap-{i:05}");
        assert!(
            !capped_meta.missing_selected_budget_ids.contains(&omitted),
            "beyond-cap ID {omitted} must not be reported as SQL-confirmed missing"
        );
    }
}

fn seed_recurring_rules(db_path: &Path, dek: &Dek, count: usize) -> usize {
    let mut seed_db = SqlCipherDatabase::open(db_path, dek).unwrap();
    let tx = seed_db.begin_immediate().unwrap();
    let mut enabled_count = 0_usize;
    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO recurring_rules (id, name, template_json, is_enabled, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            )
            .unwrap();
        for i in 0..count {
            let is_enabled = i % 3 != 0;
            if is_enabled {
                enabled_count += 1;
            }
            let rid = format!("rec-scale-{i:04}");
            let rname = format!("周期规则{i:04}");
            let tpl = format!(
                "{{\"amount_cents\":1000,\"cadence\":{{\"kind\":\"monthly\",\"day_of_month\":1}},\"execution_mode\":\"automatic\",\"start_date\":\"2026-09-01\",\"category_id\":null,\"budget_ids\":[],\"note\":\"scale-{i:04}\"}}"
            );
            stmt.execute(rusqlite::params![
                rid,
                rname,
                tpl,
                i64::from(is_enabled),
                NOW + (i as i64)
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
    enabled_count
}

#[test]
fn f08_management_views_scale_50_500_5000_constant_json_and_exact_totals() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let mut overview_sizes = Vec::new();
    let mut budgets_sizes = Vec::new();
    let mut categories_sizes = Vec::new();
    let mut funds_sizes = Vec::new();
    let mut recurring_sizes = Vec::new();

    for total in [50_usize, 500_usize, 5_000_usize] {
        let (_dir, db_path, dek, store) = setup_store(&format!("f08-scale-{total}"));
        // Preset categories already contain 10 entries.
        let extra_cats = total - 10;
        {
            let mut seed_db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
            let tx = seed_db.begin_immediate().unwrap();
            {
                let mut cat_stmt = tx
                    .prepare_cached(
                        "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
                         VALUES (?1, ?2, 0, ?3, ?4, NULL)",
                    )
                    .unwrap();
                let mut b_stmt = tx
                    .prepare_cached(
                        "INSERT INTO budgets (id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation, created_at, updated_at) \
                         VALUES (?1, ?2, ?3, 10000, '2026-09-01', '2026-09-30', 'active', 1, ?4, ?4)",
                    )
                    .unwrap();
                let mut p_stmt = tx
                    .prepare_cached(
                        "INSERT INTO pools (id, kind, budget_id) VALUES (?1, 'budget', ?2)",
                    )
                    .unwrap();
                for i in 0..extra_cats {
                    cat_stmt
                        .execute(rusqlite::params![
                            format!("cat-f08-{i:04}"),
                            format!("分类F08-{i:04}"),
                            (i as i64) + 100,
                            NOW
                        ])
                        .unwrap();
                }
                for i in 0..total {
                    let bid = format!("bdg-f08-{i:04}");
                    let pid = format!("pool-f08-{i:04}");
                    b_stmt
                        .execute(rusqlite::params![bid, pid, format!("预算F08-{i:04}"), NOW])
                        .unwrap();
                    p_stmt.execute(rusqlite::params![pid, bid]).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        let expected_enabled = seed_recurring_rules(&db_path, &dek, total);

        let ov = store.query_overview(today).unwrap();
        let bv = store.query_budgets_view(today).unwrap();
        let cv = store.query_categories_view().unwrap();
        let fv = store.query_funds_view(today).unwrap();
        let rv = store.query_recurring_view(today, 30, 0).unwrap();

        assert_eq!(ov.active_budgets.len(), 20);
        assert_eq!(ov.active_budgets_total_count, total as u64);
        assert_eq!(bv.budgets.len(), 50);
        assert_eq!(bv.total_count, total as u64);
        assert_eq!(cv.categories.len(), 50);
        assert_eq!(cv.total_count, total as u64);
        assert_eq!(fv.pools.len(), 50);
        assert_eq!(fv.pools_total_count, (total + 2) as u64);
        assert_eq!(fv.singleton_pools.len(), 2);
        assert_eq!(rv.rules.len(), 50);
        assert_eq!(rv.rules_total_count, total as u64);
        assert_eq!(rv.enabled_rules_count, expected_enabled as u64);

        overview_sizes.push(serde_json::to_vec(&ov).unwrap().len());
        budgets_sizes.push(serde_json::to_vec(&bv).unwrap().len());
        categories_sizes.push(serde_json::to_vec(&cv).unwrap().len());
        funds_sizes.push(serde_json::to_vec(&fv).unwrap().len());
        recurring_sizes.push(serde_json::to_vec(&rv).unwrap().len());
    }

    for (label, sizes) in [
        ("overview", &overview_sizes),
        ("budgets", &budgets_sizes),
        ("categories", &categories_sizes),
        ("funds", &funds_sizes),
        ("recurring", &recurring_sizes),
    ] {
        assert!(
            sizes[2] <= sizes[1] + 1024,
            "{label} JSON bytes must stay O(1) bounded from 500 to 5000: {sizes:?}"
        );
    }
}

#[test]
fn f08_recurring_occurrence_resolves_off_page_rule_and_r23_clamps_last_page() {
    let today = LedgerDate::parse("2026-09-22").unwrap();
    let (_dir, db_path, dek, mut store) = setup_store("f08-rec-offpage");
    seed_categories_and_budgets(&db_path, &dek, 55);
    seed_recurring_rules(&db_path, &dek, 55);

    // Add a pending occurrence belonging to the OLDEST rule (rec-scale-0000, on page 2 of rules).
    store
        .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
            id: "occ-offpage".into(),
            rule_id: "rec-scale-0000".into(),
            occurrence_key: "2026-09-22".into(),
            due_date: today,
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: NOW,
        })
        .unwrap();

    let rv = store
        .query_recurring_view_paged(today, 30, 0, None, 50, 0)
        .unwrap();
    assert_eq!(rv.rules.len(), 50);
    assert_eq!(rv.rules_total_count, 55);
    assert!(!rv.rules.iter().any(|r| r.id == "rec-scale-0000"));
    assert_eq!(rv.pending_occurrences.len(), 1);
    assert_eq!(rv.pending_occurrences[0].rule_name, "周期规则0000");

    // Single-rule DTO lookup resolves off-page rule accurately.
    let single = store
        .query_recurring_rule_dto(today, "rec-scale-0000")
        .unwrap();
    assert_eq!(single.name, "周期规则0000");
    assert_eq!(single.pending_count, 1);

    // R23 clamp: out-of-range offset snaps to the last valid page across all management views.
    let bp = store
        .query_budgets_view_paged(today, None, 50, 500)
        .unwrap();
    assert_eq!(bp.offset, 50);
    assert_eq!(bp.budgets.len(), 5);
    assert!(!bp.has_more);

    let cp = store.query_categories_view_paged(None, 50, 500).unwrap();
    assert_eq!(cp.offset, 50);
    assert_eq!(cp.categories.len(), 15);
    assert!(!cp.has_more);

    let fp = store.query_funds_view_paged(today, None, 50, 500).unwrap();
    assert_eq!(fp.pools_offset, 50);
    assert_eq!(fp.pools.len(), 7); // 55 budgets + 2 singletons - 50
    assert!(!fp.pools_has_more);

    let rp = store
        .query_recurring_view_paged(today, 30, 0, None, 50, 500)
        .unwrap();
    assert_eq!(rp.rules_offset, 50);
    assert_eq!(rp.rules.len(), 5);
    assert!(!rp.rules_has_more);

    // Pool options search keeps exact match and hydrates off-page selected pool.
    let po = store
        .query_pool_options(
            today,
            Some("0054"),
            false,
            50,
            0,
            &["pool-extra-0001".to_owned()],
        )
        .unwrap();
    assert_eq!(po.items.len(), 1);
    assert_eq!(po.items[0].id, "pool-extra-0054");
    assert_eq!(po.selected_items.len(), 1);
    assert_eq!(po.selected_items[0].id, "pool-extra-0001");
}
