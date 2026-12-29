use std::collections::BTreeMap;
use std::path::PathBuf;

use abacus_core::domain::{
    LedgerDate, RecurringCadence, RecurringExecutionMode, RecurringOccurrence,
    RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate,
};
use abacus_data::{
    export_windows_to_grdb_encrypted, import_grdb_to_windows_encrypted, Dek, LedgerSchema,
    SqlCipherDatabase, SqlCipherKeyMode, SqlCipherLedgerStore,
};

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

#[test]
fn recurring_crud_idempotency_and_indexed_date_check() {
    let dir = TempDir::new("abacus-p7-rec-store");
    let db_path = dir.0.join("ledger.db");
    let dek = Dek::generate();
    let mut db = SqlCipherDatabase::open(&db_path, &dek).unwrap();
    let now = 1_790_049_600_i64;
    LedgerSchema::migrate(&mut db, now).unwrap();
    let mut store = SqlCipherLedgerStore::from_database(db).unwrap();

    let rule = RecurringRule {
        id: "rec-rent".to_owned(),
        name: "房租".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 350_000,
            cadence: RecurringCadence::Monthly { day_of_month: 31 },
            execution_mode: RecurringExecutionMode::Automatic,
            start_date: LedgerDate::parse("2026-01-31").unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "月付房租".to_owned(),
            paused_intervals: vec![],
            schedule_effective_from: None,
            history_segments: vec![],
            pending_snapshots: BTreeMap::new(),
        },
        is_enabled: true,
        created_at: now,
        updated_at: now,
    };
    store.create_recurring_rule(&rule).unwrap();
    assert_eq!(store.list_recurring_rules().unwrap().len(), 1);

    let occ = RecurringOccurrence {
        id: "rocc-1".to_owned(),
        rule_id: "rec-rent".to_owned(),
        occurrence_key: "2026-02-28".to_owned(),
        due_date: LedgerDate::parse("2026-02-28").unwrap(),
        status: RecurringOccurrenceStatus::Pending,
        transaction_id: None,
        created_at: now,
    };
    assert!(store.insert_recurring_occurrence_if_absent(&occ).unwrap());
    // Duplicate (rule_id, occurrence_key) is idempotently ignored.
    let dup = RecurringOccurrence {
        id: "rocc-2".to_owned(),
        ..occ.clone()
    };
    assert!(!store.insert_recurring_occurrence_if_absent(&dup).unwrap());

    assert!(!store
        .has_active_transaction_on_date(LedgerDate::parse("2026-09-22").unwrap())
        .unwrap());

    let view = store
        .query_recurring_view(LedgerDate::parse("2026-09-22").unwrap(), 30, 0)
        .unwrap();
    assert_eq!(view.rules.len(), 1);
    assert_eq!(view.pending_occurrences.len(), 1);
    assert_eq!(
        view.pending_occurrences[0].due_date,
        LedgerDate::parse("2026-02-28").unwrap()
    );

    store.delete_recurring_rule("rec-rent").unwrap();
    assert!(store.list_recurring_rules().unwrap().is_empty());
}

#[test]
fn recurring_rules_and_occurrences_roundtrip_through_grdb_interop() {
    let dir = TempDir::new("abacus-p7-rec-interop");
    let now = 1_790_049_600_i64;
    let src_dek = Dek::generate();
    let src_path = dir.0.join("src.db");
    let mut src_db = SqlCipherDatabase::open(&src_path, &src_dek).unwrap();
    LedgerSchema::migrate(&mut src_db, now).unwrap();
    let mut src_store = SqlCipherLedgerStore::from_database(src_db).unwrap();

    let rule = RecurringRule {
        id: "rec-sub".to_owned(),
        name: "云盘订阅".to_owned(),
        template: RecurringRuleTemplate {
            amount_cents: 2_900,
            cadence: RecurringCadence::Monthly { day_of_month: 15 },
            execution_mode: RecurringExecutionMode::Confirmation,
            start_date: LedgerDate::parse("2026-08-15").unwrap(),
            category_id: None,
            budget_ids: vec![],
            note: "月度订阅".to_owned(),
            paused_intervals: vec![],
            schedule_effective_from: None,
            history_segments: vec![],
            pending_snapshots: BTreeMap::new(),
        },
        is_enabled: true,
        created_at: now,
        updated_at: now,
    };
    src_store.create_recurring_rule(&rule).unwrap();
    src_store
        .insert_recurring_occurrence_if_absent(&RecurringOccurrence {
            id: "rocc-sub-1".to_owned(),
            rule_id: "rec-sub".to_owned(),
            occurrence_key: "2026-09-15".to_owned(),
            due_date: LedgerDate::parse("2026-09-15").unwrap(),
            status: RecurringOccurrenceStatus::Pending,
            transaction_id: None,
            created_at: now,
        })
        .unwrap();

    // Windows -> GRDB v5
    let grdb_path = dir.0.join("grdb.db");
    let grdb_dek = Dek::generate();
    export_windows_to_grdb_encrypted(src_store.database(), &grdb_path, &grdb_dek, now).unwrap();

    // GRDB v5 -> Windows v5
    let grdb_db = SqlCipherDatabase::open_with_options(
        &grdb_path,
        &grdb_dek,
        SqlCipherKeyMode::HexPassphrase,
        false,
        false,
        false,
    )
    .unwrap();
    let restored_path = dir.0.join("restored.db");
    let restored_dek = Dek::generate();
    import_grdb_to_windows_encrypted(&grdb_db, &restored_path, &restored_dek, now).unwrap();

    let restored_db = SqlCipherDatabase::open(&restored_path, &restored_dek).unwrap();
    let restored_store = SqlCipherLedgerStore::from_database(restored_db).unwrap();
    let view = restored_store
        .query_recurring_view(LedgerDate::parse("2026-09-22").unwrap(), 30, 0)
        .unwrap();
    assert_eq!(view.rules.len(), 1);
    assert_eq!(view.rules[0].name, "云盘订阅");
    assert_eq!(
        view.rules[0].cadence,
        RecurringCadence::Monthly { day_of_month: 15 }
    );
    assert_eq!(
        view.rules[0].execution_mode,
        RecurringExecutionMode::Confirmation
    );
    assert_eq!(view.pending_occurrences.len(), 1);
    assert_eq!(
        view.pending_occurrences[0].due_date,
        LedgerDate::parse("2026-09-15").unwrap()
    );
}
