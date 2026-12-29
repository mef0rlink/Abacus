use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use abacus_core::application::view_state::LedgerFilter;
use abacus_core::application::{LedgerCommand, LedgerCoordinator};
use abacus_core::codes;
use abacus_core::domain::{
    CreateBudgetInput, CreateCategoryInput, DateRange, IncomeAllocationInput, LedgerDate, Money,
    RecordExpenseInput, RecordIncomeInput, RecordRefundInput, TransactionKind,
    TransactionTimestamps,
};
use abacus_data::{
    generate_uuid_v4, ActiveGenerationPointer, DataError, Dek, EncryptedBackupService,
    GenerationFaultPoint, GenerationRestoreService, GenerationStatus, GenerationStore, RecoveryKey,
    SecureLedgerOpener, SecurityEnvelope, PBKDF2_MIN_ITERATIONS,
};

const NOW: i64 = 1_790_049_600; // 2026-09-22T12:00:00+08:00

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "abacus-r-batch1-data-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn r01_r02_r06_versioned_envelope_fault_injection_orphan_scan_and_preservation() {
    let dir = TempDir::new("gen-safety");
    let store_meta = GenerationStore::new(dir.0.join("ledger"));
    let dek = Dek::generate();
    let gen_id = generate_uuid_v4();
    let rk = RecoveryKey::generate();
    let env = SecurityEnvelope::create(
        &dek,
        "old-pass-1234",
        &rk,
        &gen_id,
        PBKDF2_MIN_ITERATIONS,
        NOW,
        None,
    )
    .unwrap();
    let opened = SecureLedgerOpener::create_generation(&store_meta, &dek, &env, NOW).unwrap();
    drop(opened);

    // R02: Legacy pointer without `envelopeFile` field still validates and opens cleanly
    let raw_ptr = fs::read_to_string(store_meta.pointer_path()).unwrap();
    assert!(!raw_ptr.contains("envelopeFile"));
    assert!(matches!(store_meta.inspect(), GenerationStatus::Active(_)));

    // R02: Fault injection at BeforeEnvelopeWrite and EnvelopeWritten leaves old password working
    let new_env = env
        .rekey_password(&dek, "new-pass-5678", PBKDF2_MIN_ITERATIONS, NOW + 10)
        .unwrap();
    for fp in [
        GenerationFaultPoint::BeforeEnvelopeWrite,
        GenerationFaultPoint::EnvelopeWritten,
    ] {
        let res = store_meta.update_active_envelope_with_fault(&new_env, NOW + 10, |p| {
            if p == fp {
                Err(DataError::InvalidInput("injected envelope fault".into()))
            } else {
                Ok(())
            }
        });
        assert!(res.is_err());
        let (_, active_env) = store_meta.read_active_envelope().unwrap();
        assert!(active_env.unwrap_with_password("old-pass-1234").is_ok());
        assert!(active_env.unwrap_with_password("new-pass-5678").is_err());
    }

    // R02: Fault injection at PointerSwitched (after atomic pointer rename, before old cleanup)
    // leaves the NEW pointer + NEW envelope consistent and openable.
    let res = store_meta.update_active_envelope_with_fault(&new_env, NOW + 20, |p| {
        if p == GenerationFaultPoint::PointerSwitched {
            Err(DataError::InvalidInput("post-switch crash".into()))
        } else {
            Ok(())
        }
    });
    assert!(res.is_err());
    let (ptr_after, active_env_after) = store_meta.read_active_envelope().unwrap();
    assert!(ptr_after.envelope_file.is_some());
    assert!(active_env_after
        .unwrap_with_password("new-pass-5678")
        .is_ok());
    assert!(active_env_after
        .unwrap_with_password("old-pass-1234")
        .is_err());

    // Complete clean switch cleans up unreferenced envelope files
    let next_env = active_env_after
        .rekey_password(&dek, "final-pass-9999", PBKDF2_MIN_ITERATIONS, NOW + 30)
        .unwrap();
    let final_ptr = store_meta
        .update_active_envelope(&next_env, NOW + 30)
        .unwrap();
    let env_files: Vec<_> = fs::read_dir(store_meta.generation_dir(&gen_id))
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("envelope") && n.ends_with(".json"))
        })
        .collect();
    assert_eq!(env_files.len(), 1);
    assert_eq!(
        env_files[0].file_name().to_string_lossy(),
        final_ptr.envelope_file_name()
    );

    // R02: Tampered envelope is detected immediately by inspect() -> CorruptPointer
    let active_env_path = store_meta.envelope_file_for_pointer(&final_ptr);
    let saved_env_bytes = fs::read(&active_env_path).unwrap();
    fs::write(&active_env_path, b"{tampered").unwrap();
    assert!(matches!(
        store_meta.inspect(),
        GenerationStatus::CorruptPointer(_)
    ));
    fs::write(&active_env_path, &saved_env_bytes).unwrap();
    assert!(matches!(store_meta.inspect(), GenerationStatus::Active(_)));

    // R06: Removing active_generation.json with existing generations/<id> returns OrphanedGenerations
    let saved_ptr_bytes = fs::read(store_meta.pointer_path()).unwrap();
    fs::remove_file(store_meta.pointer_path()).unwrap();
    match store_meta.inspect() {
        GenerationStatus::OrphanedGenerations { generation_ids } => {
            assert_eq!(generation_ids, vec![gen_id.clone()]);
        }
        other => panic!("expected OrphanedGenerations, got {other:?}"),
    }
    let reject = SecureLedgerOpener::create_generation(&store_meta, &dek, &next_env, NOW + 40);
    assert!(matches!(
        reject,
        Err(DataError::Core(ref c)) if c.code() == codes::ALREADY_INITIALIZED
    ));
    fs::write(store_meta.pointer_path(), &saved_ptr_bytes).unwrap();

    // Create a valid backup file for restore tests
    let backup_path = dir.0.join("src.abacusbackup");
    let opened =
        SecureLedgerOpener::open_generation(&store_meta, &dek, NOW + 41, |_| Ok(())).unwrap();
    EncryptedBackupService::create(
        opened.store.database(),
        "backup-pw-1234",
        &backup_path,
        &store_meta.temp_dir(),
        NOW + 41,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    drop(opened);

    // R01: Restore WITHOUT safety backup preserves old generation directory & pointer
    let prep =
        EncryptedBackupService::prepare(&backup_path, "backup-pw-1234", &store_meta.temp_dir())
            .unwrap();
    let restored_no_safety = GenerationRestoreService::restore(
        &prep,
        None,
        &store_meta,
        None,
        "restored-pw-1234",
        &RecoveryKey::generate(),
        NOW + 50,
        PBKDF2_MIN_ITERATIONS,
        |_| Ok(()),
    )
    .unwrap();
    let preserved = restored_no_safety
        .preserved_generation_path
        .expect("old generation must be preserved without safety backup");
    let preserved_path = PathBuf::from(&preserved);
    assert!(preserved_path.join("active_generation.json").exists());
    assert!(preserved_path
        .join("generations")
        .join(&gen_id)
        .join("ledger.db")
        .exists());
    let preserved_ptr: ActiveGenerationPointer = serde_json::from_str(
        &fs::read_to_string(preserved_path.join("active_generation.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(preserved_ptr.generation_id, gen_id);
}

#[test]
fn r11_budget_filter_and_combined_filters_have_no_column_ambiguity() {
    let dir = TempDir::new("r11-filter");
    let store_meta = GenerationStore::new(dir.0.join("ledger"));
    let dek = Dek::generate();
    let gen_id = generate_uuid_v4();
    let env = SecurityEnvelope::create(
        &dek,
        "pw-12345678",
        &RecoveryKey::generate(),
        &gen_id,
        PBKDF2_MIN_ITERATIONS,
        NOW,
        None,
    )
    .unwrap();
    let opened = SecureLedgerOpener::create_generation(&store_meta, &dek, &env, NOW).unwrap();
    let coord = LedgerCoordinator::new_unlocked(opened.store);
    let today = LedgerDate::new(2026, 9, 22).unwrap();
    let range = DateRange::new(
        LedgerDate::new(2026, 9, 1).unwrap(),
        LedgerDate::new(2026, 9, 30).unwrap(),
    )
    .unwrap();

    coord
        .execute(
            &LedgerCommand::CreateCategory(CreateCategoryInput {
                operation_id: "op-c".into(),
                category_id: "cat-1".into(),
                name: "测试筛选分类".into(),
                recorded_at: NOW,
            }),
            "k-c",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::CreateBudget {
                input: CreateBudgetInput {
                    operation_id: "op-b1".into(),
                    budget_id: "b1".into(),
                    pool_id: "pool-b1".into(),
                    name: "预算一".into(),
                    amount: Money::from_cents(20_000),
                    range,
                    recorded_at: NOW + 1,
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
                    operation_id: "op-b2".into(),
                    budget_id: "b2".into(),
                    pool_id: "pool-b2".into(),
                    name: "预算二".into(),
                    amount: Money::from_cents(20_000),
                    range,
                    recorded_at: NOW + 2,
                },
                today,
            },
            "k-b2",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-e1".into(),
                transaction_id: "tx-e1".into(),
                amount: Money::from_cents(5_000),
                timestamps: TransactionTimestamps::new(NOW + 3, today, NOW + 3),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b1".into()],
                note: "午饭".into(),
            }),
            "k-e1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordRefund(RecordRefundInput {
                operation_id: "op-r1".into(),
                transaction_id: "tx-r1".into(),
                original_expense_id: "tx-e1".into(),
                amount: Money::from_cents(1_500),
                timestamps: TransactionTimestamps::new(NOW + 4, today, NOW + 4),
                note: "部分退款".into(),
            }),
            "k-r1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordIncome(RecordIncomeInput {
                operation_id: "op-i1".into(),
                transaction_id: "tx-i1".into(),
                amount: Money::from_cents(8_000),
                timestamps: TransactionTimestamps::new(NOW + 5, today, NOW + 5),
                category_id: Some("cat-1".into()),
                allocations: vec![IncomeAllocationInput {
                    target_pool_id: "pool-b1".into(),
                    amount: Money::from_cents(8_000),
                }],
                note: "餐补".into(),
            }),
            "k-i1",
            false,
        )
        .unwrap();
    coord
        .execute(
            &LedgerCommand::RecordExpense(RecordExpenseInput {
                operation_id: "op-e2".into(),
                transaction_id: "tx-e2".into(),
                amount: Money::from_cents(3_000),
                timestamps: TransactionTimestamps::new(NOW + 6, today, NOW + 6),
                category_id: Some("cat-1".into()),
                budget_ids: vec!["b2".into()],
                note: "无关支出".into(),
            }),
            "k-e2",
            false,
        )
        .unwrap();

    // Filter by budget b1 alone
    let by_b1 = coord
        .with_store(|s| {
            s.query_ledger_filtered(
                &LedgerFilter {
                    budget_id: Some("b1".into()),
                    ..LedgerFilter::default()
                },
                30,
                0,
            )
        })
        .unwrap();
    assert_eq!(by_b1.total_count, 3);
    assert_eq!(by_b1.totals.gross_expense_cents, 5_000);
    assert_eq!(by_b1.totals.retroactive_refunds_cents, 1_500);
    assert_eq!(by_b1.totals.net_expense_cents, 3_500);
    assert_eq!(by_b1.totals.total_income_cents, 8_000);

    // Combined filter: budget + kind + date + category + keyword + pagination
    let combined = coord
        .with_store(|s| {
            s.query_ledger_filtered(
                &LedgerFilter {
                    kind: Some(TransactionKind::Income),
                    start_date: Some(LedgerDate::new(2026, 9, 1).unwrap()),
                    end_date: Some(today),
                    category_id: Some("cat-1".into()),
                    budget_id: Some("b1".into()),
                    keyword: Some("餐补".into()),
                },
                1,
                0,
            )
        })
        .unwrap();
    assert_eq!(combined.total_count, 1);
    assert_eq!(combined.items[0].id, "tx-i1");
}
