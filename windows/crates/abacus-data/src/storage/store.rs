use std::collections::BTreeMap;
use std::path::Path;

use abacus_core::application::{
    CommitResult, ExecuteOrPrepareResult, LedgerCommand, LedgerStore, PreparedPlan,
};
use abacus_core::domain::{
    Budget, BudgetChange, BudgetSettlement, BudgetStatus, Category, ChangePlan, DateRange,
    ExpenseBudgetLink, FundLot, IncomeAllocation, LedgerDate, LedgerInvariants, LedgerSnapshot,
    LotMovement, LotMovementKind, Money, Pool, PoolKind, Posting, RecurringOccurrence,
    RecurringOccurrencePlanAction, SettlementDirection, SettlementOperationLink, Transaction,
    TransactionKind, TrashGroup, TrashMemberRef, PURGED_BUDGET_PLACEHOLDER,
};
use abacus_core::{codes, CoreError, ErrorCode};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::crypto::{hex, Dek};
use crate::error::DataError;
use crate::storage::database::{ReadTransactionGuard, SqlCipherDatabase};
use crate::storage::schema::{LedgerSchema, ALL_TABLE_NAMES, SCHEMA_VERSION};

pub struct SqlCipherLedgerStore {
    db: SqlCipherDatabase,
    snapshot_load_count: u64,
}

impl SqlCipherLedgerStore {
    pub fn open_and_migrate(path: &Path, dek: &Dek, now: i64) -> Result<Self, DataError> {
        let mut db = SqlCipherDatabase::open(path, dek)?;
        LedgerSchema::migrate(&mut db, now)?;
        Ok(Self {
            db,
            snapshot_load_count: 0,
        })
    }

    pub fn from_database(db: SqlCipherDatabase) -> Result<Self, DataError> {
        let version = db.user_version()?;
        if version != SCHEMA_VERSION {
            return Err(DataError::Core(CoreError::coded(
                ErrorCode::BackupIncompatible,
                format!("expected database schema version {SCHEMA_VERSION}, got {version}"),
            )));
        }
        Ok(Self {
            db,
            snapshot_load_count: 0,
        })
    }

    pub fn snapshot_load_count(&self) -> u64 {
        self.snapshot_load_count
    }

    pub fn database(&self) -> &SqlCipherDatabase {
        &self.db
    }

    pub(crate) fn database_mut(&mut self) -> &mut SqlCipherDatabase {
        &mut self.db
    }

    /// Exact row count across all 17 v5 schema tables (used for zero-write rollback evidence).
    pub fn table_row_counts(&self) -> Result<BTreeMap<String, i64>, DataError> {
        let mut counts = BTreeMap::new();
        let conn = self.db.connection();
        for table in ALL_TABLE_NAMES {
            let count: i64 = match table {
                "ledger_meta" => query_table_count(conn, "SELECT count(*) FROM ledger_meta")?,
                "categories" => query_table_count(conn, "SELECT count(*) FROM categories")?,
                "operations" => query_table_count(conn, "SELECT count(*) FROM operations")?,
                "budgets" => query_table_count(conn, "SELECT count(*) FROM budgets")?,
                "pools" => query_table_count(conn, "SELECT count(*) FROM pools")?,
                "transactions" => query_table_count(conn, "SELECT count(*) FROM transactions")?,
                "expense_budget_links" => {
                    query_table_count(conn, "SELECT count(*) FROM expense_budget_links")?
                }
                "income_allocations" => {
                    query_table_count(conn, "SELECT count(*) FROM income_allocations")?
                }
                "postings" => query_table_count(conn, "SELECT count(*) FROM postings")?,
                "fund_lots" => query_table_count(conn, "SELECT count(*) FROM fund_lots")?,
                "lot_movements" => query_table_count(conn, "SELECT count(*) FROM lot_movements")?,
                "budget_settlements" => {
                    query_table_count(conn, "SELECT count(*) FROM budget_settlements")?
                }
                "budget_changes" => query_table_count(conn, "SELECT count(*) FROM budget_changes")?,
                "recurring_rules" => {
                    query_table_count(conn, "SELECT count(*) FROM recurring_rules")?
                }
                "recurring_occurrences" => {
                    query_table_count(conn, "SELECT count(*) FROM recurring_occurrences")?
                }
                "settings" => query_table_count(conn, "SELECT count(*) FROM settings")?,
                "trash_groups" => query_table_count(conn, "SELECT count(*) FROM trash_groups")?,
                _ => {
                    return Err(DataError::InvalidInput(format!("unknown table: {table}")));
                }
            };
            counts.insert(table.to_owned(), count);
        }
        Ok(counts)
    }
}

fn query_table_count(conn: &Connection, sql: &str) -> Result<i64, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(sql)?;
    stmt.query_row([], |row| row.get(0))
}

fn db_err(err: rusqlite::Error) -> CoreError {
    CoreError::Storage(err.to_string())
}

/// Canonical SHA-256 hex digest for command idempotency fingerprints (R15).
pub fn hash_command_fingerprint(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    hex::encode_lower(&digest)
}

fn hash_fingerprint(raw: &str) -> String {
    hash_command_fingerprint(raw)
}

/// Item executed together inside a single `BEGIN IMMEDIATE` transaction during automatic
/// recurring catch-up (R32).
#[derive(Debug, Clone)]
pub struct RecurringAutoBatchItem {
    pub command: LedgerCommand,
    pub idempotency_key: String,
    pub occurrence: RecurringOccurrence,
}

fn read_revision(conn: &Connection) -> Result<u64, CoreError> {
    let mut stmt = conn
        .prepare_cached("SELECT revision FROM ledger_meta WHERE id = 1")
        .map_err(db_err)?;
    let rev_i64: i64 = stmt.query_row([], |row| row.get(0)).map_err(db_err)?;
    u64::try_from(rev_i64).map_err(|_| {
        CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            format!("negative ledger revision: {rev_i64}"),
        )
    })
}

pub(crate) fn load_snapshot_from_conn(conn: &Connection) -> Result<LedgerSnapshot, CoreError> {
    let revision = read_revision(conn)?;

    let categories = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, name, is_preset, deleted_at \
                 FROM categories ORDER BY sort_order ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                let is_preset_int: i64 = row.get(2)?;
                Ok(Category {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    is_preset: is_preset_int != 0,
                    deleted_at: row.get(3)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let budgets = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, pool_id, name, amount_cents, start_date, end_date, status, lifecycle_generation \
                 FROM budgets ORDER BY id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, pool_id, name, amount_cents, start_s, end_s, status_s, gen_i64) =
                row.map_err(db_err)?;
            let range = DateRange::new(LedgerDate::parse(&start_s)?, LedgerDate::parse(&end_s)?)?;
            let status = BudgetStatus::parse(&status_s)?;
            let lifecycle_generation = u32::try_from(gen_i64).map_err(|_| {
                CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!("budget '{id}' lifecycle_generation out of range: {gen_i64}"),
                )
            })?;
            out.push(Budget {
                id,
                pool_id,
                name,
                amount: Money::from_cents(amount_cents),
                range,
                status,
                lifecycle_generation,
            });
        }
        out
    };

    let budget_changes = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, budget_id, operation_id, old_name, new_name, \
                        old_amount_cents, new_amount_cents, \
                        old_start_date, old_end_date, new_start_date, new_end_date, changed_at \
                 FROM budget_changes ORDER BY changed_at ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, i64>(11)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                budget_id,
                operation_id,
                old_name,
                new_name,
                old_amount_cents,
                new_amount_cents,
                old_start,
                old_end,
                new_start,
                new_end,
                changed_at,
            ) = row.map_err(db_err)?;
            out.push(BudgetChange {
                id,
                budget_id,
                operation_id,
                old_name,
                new_name,
                old_amount: Money::from_cents(old_amount_cents),
                new_amount: Money::from_cents(new_amount_cents),
                old_range: DateRange::new(
                    LedgerDate::parse(&old_start)?,
                    LedgerDate::parse(&old_end)?,
                )?,
                new_range: DateRange::new(
                    LedgerDate::parse(&new_start)?,
                    LedgerDate::parse(&new_end)?,
                )?,
                changed_at,
            });
        }
        out
    };

    let (pools, savings_pool_id, unallocated_pool_id) = {
        let mut stmt = conn
            .prepare_cached("SELECT id, kind, budget_id FROM pools ORDER BY id ASC")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        let mut savings_id: Option<String> = None;
        let mut unallocated_id: Option<String> = None;
        for row in rows {
            let (id, kind_s, budget_id) = row.map_err(db_err)?;
            let kind = PoolKind::parse(&kind_s)?;
            if kind == PoolKind::Savings {
                savings_id = Some(id.clone());
            } else if kind == PoolKind::Unallocated {
                unallocated_id = Some(id.clone());
            }
            out.push(Pool {
                id,
                kind,
                budget_id,
            });
        }
        let savings_pool_id = savings_id.ok_or_else(|| {
            CoreError::invariant(codes::INVARIANT_VIOLATION, "missing singleton savings pool")
        })?;
        let unallocated_pool_id = unallocated_id.ok_or_else(|| {
            CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                "missing singleton unallocated pool",
            )
        })?;
        (out, savings_pool_id, unallocated_pool_id)
    };

    let transactions = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, type, amount_cents, occurred_at, accounting_date, recorded_at, \
                        category_id, category_name_snapshot, original_expense_id, note, deleted_at \
                 FROM transactions ORDER BY recorded_at ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, Option<i64>>(10)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                type_s,
                amount_cents,
                occurred_at,
                accounting_date_s,
                recorded_at,
                category_id,
                category_name_snapshot,
                original_expense_id,
                note,
                deleted_at,
            ) = row.map_err(db_err)?;
            out.push(Transaction {
                id,
                kind: TransactionKind::parse(&type_s)?,
                amount: Money::from_cents(amount_cents),
                occurred_at,
                accounting_date: LedgerDate::parse(&accounting_date_s)?,
                recorded_at,
                category_id,
                category_name_snapshot,
                original_expense_id,
                note,
                deleted_at,
            });
        }
        out
    };

    let expense_budget_links = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT expense_id, budget_id, deducted_amount_cents \
                 FROM expense_budget_links ORDER BY expense_id ASC, budget_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ExpenseBudgetLink {
                    expense_id: row.get(0)?,
                    budget_id: row.get(1)?,
                    deducted_amount: Money::from_cents(row.get(2)?),
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let income_allocations = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, income_id, target_pool_id, amount_cents \
                 FROM income_allocations ORDER BY income_id ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(IncomeAllocation {
                    id: row.get(0)?,
                    income_id: row.get(1)?,
                    target_pool_id: row.get(2)?,
                    amount: Money::from_cents(row.get(3)?),
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let postings = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, operation_id, pool_id, delta_cents, transaction_id, created_at \
                 FROM postings ORDER BY created_at ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Posting {
                    id: row.get(0)?,
                    operation_id: row.get(1)?,
                    pool_id: row.get(2)?,
                    delta: Money::from_cents(row.get(3)?),
                    transaction_id: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let fund_lots = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, pool_id, origin_operation_id, parent_lot_id, \
                        initial_amount_cents, created_order, created_at \
                 FROM fund_lots ORDER BY created_order ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(FundLot {
                    id: row.get(0)?,
                    pool_id: row.get(1)?,
                    origin_operation_id: row.get(2)?,
                    parent_lot_id: row.get(3)?,
                    initial_amount: Money::from_cents(row.get(4)?),
                    created_order: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let lot_movements = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, operation_id, pool_id, lot_id, kind, amount_cents, \
                        source_movement_id, created_at \
                 FROM lot_movements ORDER BY created_at ASC, id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                operation_id,
                pool_id,
                lot_id,
                kind_s,
                amount_cents,
                source_movement_id,
                created_at,
            ) = row.map_err(db_err)?;
            out.push(LotMovement {
                id,
                operation_id,
                pool_id,
                lot_id,
                kind: LotMovementKind::parse(&kind_s)?,
                amount: Money::from_cents(amount_cents),
                source_movement_id,
                created_at,
            });
        }
        out
    };

    let (recovery_links, settlement_operation_links) = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, command_kind, summary FROM operations \
                 WHERE command_kind = 'recover_funds' OR summary LIKE '%|settle:%' OR summary LIKE 'settle:%' \
                 ORDER BY id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(db_err)?;
        let mut rec_map = BTreeMap::new();
        let mut settle_links = Vec::new();
        for row in rows {
            let (op_id, command_kind, summary) = row.map_err(db_err)?;
            if command_kind == "recover_funds" {
                if let Some(src_op_id) = summary.strip_prefix("recover_funds:op:") {
                    if !src_op_id.is_empty() {
                        rec_map.insert(op_id.clone(), src_op_id.to_owned());
                    }
                }
            }
            for token in summary.split('|') {
                if let Some(rest) = token.strip_prefix("settle:") {
                    // Format: settle:<direction>:<gen>:<budget_id>
                    let mut parts = rest.splitn(3, ':');
                    if let (Some(dir_s), Some(gen_s), Some(budget_id)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        if let (Ok(direction), Ok(lifecycle_generation)) =
                            (SettlementDirection::parse(dir_s), gen_s.parse::<u32>())
                        {
                            if !budget_id.is_empty() {
                                settle_links.push(SettlementOperationLink {
                                    operation_id: op_id.clone(),
                                    budget_id: budget_id.to_owned(),
                                    lifecycle_generation,
                                    direction,
                                });
                            }
                        }
                    }
                }
            }
        }
        (rec_map, settle_links)
    };

    let budget_settlements = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, budget_id, lifecycle_generation, operation_id, \
                        target_amount_cents, carried_amount_cents, settled_at \
                 FROM budget_settlements ORDER BY budget_id ASC, lifecycle_generation ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, budget_id, gen_i64, operation_id, target_c, carried_c, settled_at) =
                row.map_err(db_err)?;
            let lifecycle_generation = u32::try_from(gen_i64).map_err(|_| {
                CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!("settlement '{id}' lifecycle_generation out of range: {gen_i64}"),
                )
            })?;
            out.push(BudgetSettlement {
                id,
                budget_id,
                lifecycle_generation,
                operation_id,
                target_amount: Money::from_cents(target_c),
                carried_amount: Money::from_cents(carried_c),
                settled_at,
            });
        }
        out
    };

    let trash_groups = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT group_id, member_refs, deleted_at, purge_after \
                 FROM trash_groups ORDER BY deleted_at DESC, group_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let (group_id, member_refs_json, deleted_at, purge_after) = row.map_err(db_err)?;
            let members: Vec<TrashMemberRef> =
                serde_json::from_str(&member_refs_json).map_err(|err| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        format!("invalid trash_groups.member_refs JSON for '{group_id}': {err}"),
                    )
                })?;
            out.push(TrashGroup {
                group_id,
                members,
                deleted_at,
                purge_after,
            });
        }
        out
    };

    Ok(LedgerSnapshot {
        revision,
        savings_pool_id,
        unallocated_pool_id,
        categories,
        budgets,
        budget_changes,
        pools,
        transactions,
        expense_budget_links,
        income_allocations,
        postings,
        fund_lots,
        lot_movements,
        recovery_links,
        budget_settlements,
        settlement_operation_links,
        trash_groups,
    })
}

impl LedgerStore for SqlCipherLedgerStore {
    fn load_snapshot(&mut self) -> Result<LedgerSnapshot, CoreError> {
        let guard = ReadTransactionGuard::begin(self.db.connection())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        self.snapshot_load_count = self.snapshot_load_count.saturating_add(1);
        let snap = load_snapshot_from_conn(guard.connection())?;
        guard
            .finish()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(snap)
    }

    fn current_revision(&mut self) -> Result<u64, CoreError> {
        read_revision(self.db.connection())
    }

    fn check_idempotency(
        &mut self,
        idempotency_key: &str,
        command_fingerprint: &str,
    ) -> Result<Option<CommitResult>, CoreError> {
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_IDEMPOTENCY_KEY,
                "idempotency key must not be empty",
            ));
        }
        let fingerprint_hash = hash_fingerprint(command_fingerprint);
        let conn = self.db.connection();
        let existing_op: Option<(String, String, i64)> = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, command_fingerprint, result_revision \
                     FROM operations WHERE idempotency_key = ?1",
                )
                .map_err(db_err)?;
            stmt.query_row([trimmed_key], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
            .map_err(db_err)?
        };
        if let Some((op_id, stored_fp, stored_rev_i64)) = existing_op {
            if stored_fp == fingerprint_hash {
                let stored_rev = u64::try_from(stored_rev_i64).map_err(|_| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        format!("negative stored result_revision: {stored_rev_i64}"),
                    )
                })?;
                return Ok(Some(CommitResult {
                    operation_id: op_id,
                    revision: stored_rev,
                    idempotent_replay: true,
                }));
            }
            return Err(CoreError::validation(
                codes::IDEMPOTENCY_CONFLICT,
                "idempotency key reused with different command fingerprint",
            ));
        }
        Ok(None)
    }

    fn commit_plan(
        &mut self,
        plan: &ChangePlan,
        command_kind: &str,
        idempotency_key: &str,
        recorded_at: i64,
    ) -> Result<CommitResult, CoreError> {
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_IDEMPOTENCY_KEY,
                "idempotency key must not be empty",
            ));
        }

        let tx = self
            .db
            .begin_immediate()
            .map_err(|err| CoreError::Storage(err.to_string()))?;

        let fingerprint_hash = hash_fingerprint(&plan.command_fingerprint);

        // 1. Check idempotency key inside the write transaction.
        if let Some(replay) = check_idempotency_in_tx(&tx, trimmed_key, Some(&fingerprint_hash))? {
            return Ok(replay);
        }

        // 2. Check optimistic concurrency revision inside the write transaction.
        let actual_revision = read_revision(&tx)?;
        if actual_revision != plan.expected_revision {
            return Err(CoreError::coded(
                ErrorCode::StalePlan,
                format!(
                    "expected revision {}, actual {}",
                    plan.expected_revision, actual_revision
                ),
            ));
        }

        // 3. Re-validate all domain invariants against the transactional snapshot (zero full clone).
        self.snapshot_load_count = self.snapshot_load_count.saturating_add(1);
        let snapshot = load_snapshot_from_conn(&tx)?;
        let validated_next = LedgerInvariants::validate_plan_into_snapshot(snapshot, plan)?;
        let new_revision = validated_next.revision;

        persist_plan_in_tx(
            &tx,
            plan,
            command_kind,
            trimmed_key,
            &fingerprint_hash,
            recorded_at,
            new_revision,
        )?;

        tx.commit().map_err(db_err)?;

        Ok(CommitResult {
            operation_id: plan.operation_id.clone(),
            revision: new_revision,
            idempotent_replay: false,
        })
    }

    /// R32: Single-snapshot execution path — loads the full ledger snapshot ONCE inside
    /// `BEGIN IMMEDIATE`, plans, checks confirmation, validates invariants, and commits.
    fn execute_command(
        &mut self,
        command: &LedgerCommand,
        idempotency_key: &str,
        confirmed: bool,
    ) -> Result<CommitResult, CoreError> {
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_IDEMPOTENCY_KEY,
                "idempotency key must not be empty",
            ));
        }

        let tx = self
            .db
            .begin_immediate()
            .map_err(|err| CoreError::Storage(err.to_string()))?;

        let fingerprint_hash = hash_fingerprint(&command.command_fingerprint());
        if let Some(replay) = check_idempotency_in_tx(&tx, trimmed_key, Some(&fingerprint_hash))? {
            return Ok(replay);
        }

        self.snapshot_load_count = self.snapshot_load_count.saturating_add(1);
        let snapshot = load_snapshot_from_conn(&tx)?;
        let plan = command.plan_on(&snapshot)?;
        if (plan.requires_confirmation || !plan.warnings.is_empty()) && !confirmed {
            return Err(CoreError::validation(
                codes::CONFIRMATION_REQUIRED,
                "plan requires explicit user confirmation before commit",
            ));
        }

        let validated_next = LedgerInvariants::validate_plan_into_snapshot(snapshot, &plan)?;
        let new_revision = validated_next.revision;

        persist_plan_in_tx(
            &tx,
            &plan,
            command.command_kind(),
            trimmed_key,
            &fingerprint_hash,
            command.recorded_at(),
            new_revision,
        )?;

        tx.commit().map_err(db_err)?;

        Ok(CommitResult {
            operation_id: plan.operation_id.clone(),
            revision: new_revision,
            idempotent_replay: false,
        })
    }

    /// H5: Single-snapshot interactive save path inside `BEGIN IMMEDIATE`.
    /// Checks idempotency and optional `expected_revision` first (0 snapshot loads),
    /// then loads the snapshot once, plans, returns `NeedsConfirmation` with zero writes
    /// when overdraft confirmation is needed, or validates invariants and commits immediately.
    fn execute_or_prepare_at_revision(
        &mut self,
        command: &LedgerCommand,
        idempotency_key: &str,
        expected_revision: Option<u64>,
    ) -> Result<ExecuteOrPrepareResult, CoreError> {
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_IDEMPOTENCY_KEY,
                "idempotency key must not be empty",
            ));
        }

        let tx = self
            .db
            .begin_immediate()
            .map_err(|err| CoreError::Storage(err.to_string()))?;

        let fingerprint_hash = hash_fingerprint(&command.command_fingerprint());
        if let Some(replay) = check_idempotency_in_tx(&tx, trimmed_key, Some(&fingerprint_hash))? {
            return Ok(ExecuteOrPrepareResult::Committed(replay));
        }

        if let Some(expected) = expected_revision {
            let actual = read_revision(&tx)?;
            if actual != expected {
                return Err(CoreError::coded(
                    ErrorCode::StalePlan,
                    format!("expected revision {expected}, actual {actual}"),
                ));
            }
        }

        self.snapshot_load_count = self.snapshot_load_count.saturating_add(1);
        let snapshot = load_snapshot_from_conn(&tx)?;
        let plan = command.plan_on(&snapshot)?;
        if plan.requires_confirmation || !plan.warnings.is_empty() {
            drop(tx);
            return Ok(ExecuteOrPrepareResult::NeedsConfirmation(Box::new(
                PreparedPlan::new(command.command_kind(), command.recorded_at(), plan),
            )));
        }

        let validated_next = LedgerInvariants::validate_plan_into_snapshot(snapshot, &plan)?;
        let new_revision = validated_next.revision;

        persist_plan_in_tx(
            &tx,
            &plan,
            command.command_kind(),
            trimmed_key,
            &fingerprint_hash,
            command.recorded_at(),
            new_revision,
        )?;

        tx.commit().map_err(db_err)?;

        Ok(ExecuteOrPrepareResult::Committed(CommitResult {
            operation_id: plan.operation_id,
            revision: new_revision,
            idempotent_replay: false,
        }))
    }
}

impl SqlCipherLedgerStore {
    /// R15: Checks `operations.idempotency_key` after a `pending_plans` cache eviction.
    /// Returns `Ok(Some(replay))` when the stored fingerprint hash matches `expected_fingerprint_hash`,
    /// `Err(IDEMPOTENCY_CONFLICT)` when the key exists with a different or unknown fingerprint,
    /// and `Ok(None)` when the key has never been committed.
    pub fn check_idempotency_by_hash(
        &self,
        idempotency_key: &str,
        expected_fingerprint_hash: Option<&str>,
    ) -> Result<Option<CommitResult>, CoreError> {
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_IDEMPOTENCY_KEY,
                "idempotency key must not be empty",
            ));
        }
        check_idempotency_in_tx(self.db.connection(), trimmed_key, expected_fingerprint_hash)
    }

    /// R32: Executes a batch of automatic recurring occurrences in a single `BEGIN IMMEDIATE`
    /// transaction with ONE snapshot load and ONE final invariant validation pass.
    pub fn execute_recurring_auto_batch(
        &mut self,
        items: &[RecurringAutoBatchItem],
    ) -> Result<(u32, u32), CoreError> {
        if items.is_empty() {
            return Ok((0, 0));
        }
        let tx = self
            .db
            .begin_immediate()
            .map_err(|err| CoreError::Storage(err.to_string()))?;

        self.snapshot_load_count = self.snapshot_load_count.saturating_add(1);
        let mut snapshot = load_snapshot_from_conn(&tx)?;
        let mut recorded_count: u32 = 0;
        let mut pending_count: u32 = 0;

        for item in items {
            let trimmed_key = item.idempotency_key.trim();
            if trimmed_key.is_empty() {
                return Err(CoreError::validation(
                    codes::EMPTY_IDEMPOTENCY_KEY,
                    "idempotency key must not be empty",
                ));
            }
            let exists_occ: Option<i64> = {
                let mut stmt = tx
                    .prepare_cached(
                        "SELECT 1 FROM recurring_occurrences \
                         WHERE rule_id = ?1 AND occurrence_key = ?2 LIMIT 1",
                    )
                    .map_err(db_err)?;
                stmt.query_row(
                    params![item.occurrence.rule_id, item.occurrence.occurrence_key],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?
            };
            if exists_occ.is_some() {
                continue;
            }
            let fingerprint_hash = hash_fingerprint(&item.command.command_fingerprint());
            if check_idempotency_in_tx(&tx, trimmed_key, Some(&fingerprint_hash))?.is_some() {
                continue;
            }

            match item.command.plan_on(&snapshot) {
                Ok(mut plan) if !plan.requires_confirmation && plan.warnings.is_empty() => {
                    plan.recurring_occurrence_action = Some(
                        RecurringOccurrencePlanAction::InsertRecorded(item.occurrence.clone()),
                    );
                    let next_snapshot = snapshot.into_apply_plan(&plan)?;
                    let new_revision = next_snapshot.revision;
                    persist_plan_in_tx(
                        &tx,
                        &plan,
                        item.command.command_kind(),
                        trimmed_key,
                        &fingerprint_hash,
                        item.command.recorded_at(),
                        new_revision,
                    )?;
                    snapshot = next_snapshot;
                    recorded_count = recorded_count.saturating_add(1);
                }
                Ok(_) | Err(_) => {
                    let inserted = {
                        let mut stmt = tx
                            .prepare_cached(
                                "INSERT OR IGNORE INTO recurring_occurrences \
                                 (id, rule_id, occurrence_key, status, transaction_id, created_at) \
                                 VALUES (?1, ?2, ?3, 'pending', NULL, ?4)",
                            )
                            .map_err(db_err)?;
                        stmt.execute(params![
                            item.occurrence.id,
                            item.occurrence.rule_id,
                            item.occurrence.occurrence_key,
                            item.occurrence.created_at,
                        ])
                        .map_err(db_err)?
                    };
                    if inserted > 0 {
                        pending_count = pending_count.saturating_add(1);
                    }
                }
            }
        }

        if recorded_count > 0 {
            LedgerInvariants::validate_snapshot(&snapshot)?;
        }

        tx.commit().map_err(db_err)?;
        Ok((recorded_count, pending_count))
    }
}

fn check_idempotency_in_tx(
    conn: &Connection,
    trimmed_key: &str,
    expected_fingerprint_hash: Option<&str>,
) -> Result<Option<CommitResult>, CoreError> {
    let existing_op: Option<(String, String, i64)> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, command_fingerprint, result_revision \
                 FROM operations WHERE idempotency_key = ?1",
            )
            .map_err(db_err)?;
        stmt.query_row([trimmed_key], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()
        .map_err(db_err)?
    };
    if let Some((op_id, stored_fp, stored_rev_i64)) = existing_op {
        if expected_fingerprint_hash == Some(stored_fp.as_str()) {
            let stored_rev = u64::try_from(stored_rev_i64).map_err(|_| {
                CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!("negative stored result_revision: {stored_rev_i64}"),
                )
            })?;
            return Ok(Some(CommitResult {
                operation_id: op_id,
                revision: stored_rev,
                idempotent_replay: true,
            }));
        }
        return Err(CoreError::validation(
            codes::IDEMPOTENCY_CONFLICT,
            "idempotency key reused with different command fingerprint",
        ));
    }
    Ok(None)
}

fn persist_plan_in_tx(
    tx: &Connection,
    plan: &ChangePlan,
    command_kind: &str,
    trimmed_key: &str,
    fingerprint_hash: &str,
    recorded_at: i64,
    new_revision: u64,
) -> Result<(), CoreError> {
    let new_revision_i64 = i64::try_from(new_revision)
        .map_err(|_| CoreError::coded(ErrorCode::AmountOverflow, "ledger revision exceeds i64"))?;

    // 4. Insert sanitized audit operation (strictly hashed fingerprint; no amount, note, or names).
    let mut op_summary = match &plan.recovered_source_operation_id {
        Some(src_op_id) => format!("{command_kind}:op:{src_op_id}"),
        None => command_kind.to_owned(),
    };
    for link in &plan.settlement_links_to_add {
        op_summary.push_str(&format!(
            "|settle:{}:{}:{}",
            link.direction.as_str(),
            link.lifecycle_generation,
            link.budget_id
        ));
    }
    {
        let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO operations \
                     (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(db_err)?;
        stmt.execute(params![
            plan.operation_id,
            trimmed_key,
            command_kind,
            fingerprint_hash,
            op_summary,
            new_revision_i64,
            recorded_at,
        ])
        .map_err(db_err)?;
    }

    // 5. Upsert categories (new custom categories sort after existing ones)
    if !plan.categories_to_upsert.is_empty() {
        let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO categories (id, name, is_preset, sort_order, created_at, deleted_at) \
                     VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM categories), ?4, ?5) \
                     ON CONFLICT(id) DO UPDATE SET \
                         name = excluded.name, \
                         deleted_at = excluded.deleted_at",
                )
                .map_err(db_err)?;
        for cat in &plan.categories_to_upsert {
            stmt.execute(params![
                cat.id,
                cat.name,
                i64::from(cat.is_preset),
                recorded_at,
                cat.deleted_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 6. Upsert budgets (before pools to satisfy pools.budget_id FK)
    if !plan.budgets_to_upsert.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO budgets \
                     (id, pool_id, name, amount_cents, start_date, end_date, status, \
                      lifecycle_generation, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9) \
                     ON CONFLICT(id) DO UPDATE SET \
                         name = excluded.name, \
                         amount_cents = excluded.amount_cents, \
                         start_date = excluded.start_date, \
                         end_date = excluded.end_date, \
                         status = excluded.status, \
                         lifecycle_generation = excluded.lifecycle_generation, \
                         updated_at = excluded.updated_at",
            )
            .map_err(db_err)?;
        for budget in &plan.budgets_to_upsert {
            stmt.execute(params![
                budget.id,
                budget.pool_id,
                budget.name,
                budget.amount.cents(),
                budget.range.start().to_iso_string(),
                budget.range.end_inclusive().to_iso_string(),
                budget.status.as_str(),
                i64::from(budget.lifecycle_generation),
                recorded_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 7. Insert new pools
    if !plan.pools_to_add.is_empty() {
        let mut stmt = tx
            .prepare_cached("INSERT INTO pools (id, kind, budget_id) VALUES (?1, ?2, ?3)")
            .map_err(db_err)?;
        for pool in &plan.pools_to_add {
            stmt.execute(params![pool.id, pool.kind.as_str(), pool.budget_id])
                .map_err(db_err)?;
        }
    }

    // 8. Append budget_changes
    if !plan.budget_changes_to_add.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO budget_changes \
                     (id, budget_id, operation_id, old_name, new_name, \
                      old_amount_cents, new_amount_cents, \
                      old_start_date, old_end_date, new_start_date, new_end_date, changed_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .map_err(db_err)?;
        for chg in &plan.budget_changes_to_add {
            stmt.execute(params![
                chg.id,
                chg.budget_id,
                chg.operation_id,
                chg.old_name,
                chg.new_name,
                chg.old_amount.cents(),
                chg.new_amount.cents(),
                chg.old_range.start().to_iso_string(),
                chg.old_range.end_inclusive().to_iso_string(),
                chg.new_range.start().to_iso_string(),
                chg.new_range.end_inclusive().to_iso_string(),
                chg.changed_at,
            ])
            .map_err(db_err)?;
        }
    }
    if !plan.budget_changes_to_scrub_by_budget.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "UPDATE budget_changes SET old_name = ?2, new_name = ?2 WHERE budget_id = ?1",
            )
            .map_err(db_err)?;
        for budget_id in &plan.budget_changes_to_scrub_by_budget {
            stmt.execute(params![budget_id, PURGED_BUDGET_PLACEHOLDER])
                .map_err(db_err)?;
        }
    }

    // 9. Insert transactions
    if !plan.transactions_to_add.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO transactions \
                     (id, type, amount_cents, occurred_at, accounting_date, recorded_at, \
                      category_id, category_name_snapshot, original_expense_id, note, deleted_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )
            .map_err(db_err)?;
        for item in &plan.transactions_to_add {
            stmt.execute(params![
                item.id,
                item.kind.as_str(),
                item.amount.cents(),
                item.occurred_at,
                item.accounting_date.to_iso_string(),
                item.recorded_at,
                item.category_id,
                item.category_name_snapshot,
                item.original_expense_id,
                item.note,
                item.deleted_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 9b. Update transactions (edit, soft-delete, restore, de-identified purge)
    if !plan.transactions_to_update.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "UPDATE transactions SET \
                         amount_cents = ?2, \
                         occurred_at = ?3, \
                         accounting_date = ?4, \
                         category_id = ?5, \
                         category_name_snapshot = ?6, \
                         original_expense_id = ?7, \
                         note = ?8, \
                         deleted_at = ?9 \
                     WHERE id = ?1",
            )
            .map_err(db_err)?;
        for item in &plan.transactions_to_update {
            stmt.execute(params![
                item.id,
                item.amount.cents(),
                item.occurred_at,
                item.accounting_date.to_iso_string(),
                item.category_id,
                item.category_name_snapshot,
                item.original_expense_id,
                item.note,
                item.deleted_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 10. Mutate expense_budget_links (delete -> update -> add)
    if !plan.expense_budget_links_to_delete.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "DELETE FROM expense_budget_links WHERE expense_id = ?1 AND budget_id = ?2",
            )
            .map_err(db_err)?;
        for (expense_id, budget_id) in &plan.expense_budget_links_to_delete {
            stmt.execute(params![expense_id, budget_id])
                .map_err(db_err)?;
        }
    }
    if !plan.expense_budget_links_to_update.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "UPDATE expense_budget_links SET deducted_amount_cents = ?3 \
                     WHERE expense_id = ?1 AND budget_id = ?2",
            )
            .map_err(db_err)?;
        for link in &plan.expense_budget_links_to_update {
            stmt.execute(params![
                link.expense_id,
                link.budget_id,
                link.deducted_amount.cents(),
            ])
            .map_err(db_err)?;
        }
    }
    if !plan.expense_budget_links_to_add.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents) \
                     VALUES (?1, ?2, ?3)",
            )
            .map_err(db_err)?;
        for link in &plan.expense_budget_links_to_add {
            stmt.execute(params![
                link.expense_id,
                link.budget_id,
                link.deducted_amount.cents(),
            ])
            .map_err(db_err)?;
        }
    }

    // 11. Replace/insert income_allocations (delete first, then insert)
    if !plan.income_allocations_to_delete_by_income.is_empty() {
        let mut stmt = tx
            .prepare_cached("DELETE FROM income_allocations WHERE income_id = ?1")
            .map_err(db_err)?;
        for income_id in &plan.income_allocations_to_delete_by_income {
            stmt.execute(params![income_id]).map_err(db_err)?;
        }
    }
    if !plan.income_allocations_to_add.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO income_allocations (id, income_id, target_pool_id, amount_cents) \
                     VALUES (?1, ?2, ?3, ?4)",
            )
            .map_err(db_err)?;
        for alloc in &plan.income_allocations_to_add {
            stmt.execute(params![
                alloc.id,
                alloc.income_id,
                alloc.target_pool_id,
                alloc.amount.cents(),
            ])
            .map_err(db_err)?;
        }
    }

    // 12. Append postings
    if !plan.postings_to_add.is_empty() {
        let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO postings (id, operation_id, pool_id, delta_cents, transaction_id, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(db_err)?;
        for post in &plan.postings_to_add {
            stmt.execute(params![
                post.id,
                post.operation_id,
                post.pool_id,
                post.delta.cents(),
                post.transaction_id,
                post.created_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 13. Insert fund_lots
    if !plan.fund_lots_to_add.is_empty() {
        let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO fund_lots \
                     (id, pool_id, origin_operation_id, parent_lot_id, initial_amount_cents, created_order, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(db_err)?;
        for lot in &plan.fund_lots_to_add {
            stmt.execute(params![
                lot.id,
                lot.pool_id,
                lot.origin_operation_id,
                lot.parent_lot_id,
                lot.initial_amount.cents(),
                lot.created_order,
                lot.created_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 14. Append lot_movements
    if !plan.lot_movements_to_add.is_empty() {
        let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO lot_movements \
                     (id, operation_id, pool_id, lot_id, kind, amount_cents, source_movement_id, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(db_err)?;
        for mv in &plan.lot_movements_to_add {
            stmt.execute(params![
                mv.id,
                mv.operation_id,
                mv.pool_id,
                mv.lot_id,
                mv.kind.as_str(),
                mv.amount.cents(),
                mv.source_movement_id,
                mv.created_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 14b. Upsert budget_settlements
    if !plan.budget_settlements_to_upsert.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO budget_settlements \
                     (id, budget_id, lifecycle_generation, operation_id, \
                      target_amount_cents, carried_amount_cents, settled_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                     ON CONFLICT(budget_id, lifecycle_generation) DO UPDATE SET \
                         operation_id = excluded.operation_id, \
                         target_amount_cents = excluded.target_amount_cents, \
                         carried_amount_cents = excluded.carried_amount_cents, \
                         settled_at = excluded.settled_at",
            )
            .map_err(db_err)?;
        for s in &plan.budget_settlements_to_upsert {
            stmt.execute(params![
                s.id,
                s.budget_id,
                i64::from(s.lifecycle_generation),
                s.operation_id,
                s.target_amount.cents(),
                s.carried_amount.cents(),
                s.settled_at,
            ])
            .map_err(db_err)?;
        }
    }

    // 14c. Delete & insert trash_groups
    if !plan.trash_groups_to_delete.is_empty() {
        let mut stmt = tx
            .prepare_cached("DELETE FROM trash_groups WHERE group_id = ?1")
            .map_err(db_err)?;
        for gid in &plan.trash_groups_to_delete {
            stmt.execute(params![gid]).map_err(db_err)?;
        }
    }
    if !plan.trash_groups_to_add.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO trash_groups (group_id, member_refs, deleted_at, purge_after) \
                     VALUES (?1, ?2, ?3, ?4)",
            )
            .map_err(db_err)?;
        for g in &plan.trash_groups_to_add {
            let members_json = serde_json::to_string(&g.members).map_err(|err| {
                CoreError::Storage(format!("failed to serialize trash members: {err}"))
            })?;
            stmt.execute(params![
                g.group_id,
                members_json,
                g.deleted_at,
                g.purge_after
            ])
            .map_err(db_err)?;
        }
    }

    // 14d. R14 + N4: Atomically verify rule fingerprint (when bound) and update or insert recurring occurrence.
    if let Some(action) = &plan.recurring_occurrence_action {
        match action {
            RecurringOccurrencePlanAction::ConfirmPending {
                occurrence_id,
                transaction_id,
                expected_rule_id,
                expected_rule_fingerprint,
            } => {
                if let (Some(rule_id), Some(expected_fp)) = (
                    expected_rule_id.as_deref(),
                    expected_rule_fingerprint.as_deref(),
                ) {
                    let rule_row: Option<(String, String, String, i64, i64, i64)> = {
                        let mut stmt = tx
                            .prepare_cached(
                                "SELECT id, name, template_json, is_enabled, created_at, updated_at \
                                 FROM recurring_rules WHERE id = ?1",
                            )
                            .map_err(db_err)?;
                        stmt.query_row(params![rule_id], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        })
                        .optional()
                        .map_err(db_err)?
                    };
                    let Some((id, name, template_json, enabled_i64, created_at, updated_at)) =
                        rule_row
                    else {
                        return Err(CoreError::coded(
                            ErrorCode::StalePlan,
                            "关联的周期支出规则已删除或变更，旧确认已失效，请刷新后重新确认",
                        ));
                    };
                    let template: abacus_core::domain::RecurringRuleTemplate =
                        serde_json::from_str(&template_json).map_err(|e| {
                            CoreError::validation(
                                codes::INVALID_RECURRING_RULE,
                                format!("invalid recurring rule template JSON: {e}"),
                            )
                        })?;
                    let current_rule = abacus_core::domain::RecurringRule {
                        id,
                        name,
                        template,
                        is_enabled: enabled_i64 != 0,
                        created_at,
                        updated_at,
                    };
                    let current_fp =
                        abacus_core::domain::recurring_rule_state_fingerprint(&current_rule);
                    if current_fp != expected_fp {
                        return Err(CoreError::coded(
                            ErrorCode::StalePlan,
                            "周期支出规则已变更，旧确认已失效，请刷新后重新确认",
                        ));
                    }
                }
                let changed = {
                    let mut stmt = tx
                        .prepare_cached(
                            "UPDATE recurring_occurrences \
                                 SET status = 'recorded', transaction_id = ?2 \
                                 WHERE id = ?1 AND status = 'pending'",
                        )
                        .map_err(db_err)?;
                    stmt.execute(params![occurrence_id, transaction_id])
                        .map_err(db_err)?
                };
                if changed == 0 {
                    let exists: Option<String> = {
                        let mut stmt = tx
                            .prepare_cached(
                                "SELECT status FROM recurring_occurrences WHERE id = ?1",
                            )
                            .map_err(db_err)?;
                        stmt.query_row(params![occurrence_id], |r| r.get(0))
                            .optional()
                            .map_err(db_err)?
                    };
                    return Err(if exists.is_some() {
                        CoreError::validation(
                            codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED,
                            "该周期支出实例已处理，请勿重复提交",
                        )
                    } else {
                        CoreError::validation(
                            codes::RECURRING_OCCURRENCE_NOT_FOUND,
                            format!("recurring occurrence '{occurrence_id}' not found"),
                        )
                    });
                }
            }
            RecurringOccurrencePlanAction::InsertRecorded(occ) => {
                let inserted = {
                    let mut stmt = tx
                        .prepare_cached(
                            "INSERT OR IGNORE INTO recurring_occurrences \
                                 (id, rule_id, occurrence_key, status, transaction_id, created_at) \
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        )
                        .map_err(db_err)?;
                    stmt.execute(params![
                        occ.id,
                        occ.rule_id,
                        occ.occurrence_key,
                        occ.status.as_str(),
                        occ.transaction_id,
                        occ.created_at,
                    ])
                    .map_err(db_err)?
                };
                if inserted == 0 {
                    return Err(CoreError::validation(
                        codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED,
                        format!(
                            "recurring occurrence '{}:{}' already exists",
                            occ.rule_id, occ.occurrence_key
                        ),
                    ));
                }
            }
        }
    }

    // 15. Advance ledger_meta.revision atomically.
    {
        let mut stmt = tx
            .prepare_cached("UPDATE ledger_meta SET revision = ?1, updated_at = ?2 WHERE id = 1")
            .map_err(db_err)?;
        stmt.execute(params![new_revision_i64, recorded_at])
            .map_err(db_err)?;
    }

    Ok(())
}
