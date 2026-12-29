use std::collections::{HashMap, HashSet};

use abacus_core::application::view_state::{
    RecurringOccurrenceDto, RecurringRuleDto, RecurringView,
};
use abacus_core::domain::{
    compute_lookback_truncation, compute_next_due_date, recurring_rule_state_fingerprint,
    validate_recurring_rule, BudgetStatus, LedgerDate, RecurringOccurrence,
    RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate, RecurringTemplateSnapshot,
    MAX_RECURRING_CATCHUP_DAYS, UNCATEGORIZED_LABEL,
};
use abacus_core::{codes, CoreError};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use crate::storage::database::ReadTransactionGuard;
use crate::storage::queries::{
    escape_like_pattern, placeholders, query_budget_options_in_tx, query_budgets_by_ids_or_pools,
    query_categories_by_ids, query_category_options_in_tx, OPTION_PAGE_DEFAULT_LIMIT,
    SQL_IN_CHUNK_SIZE,
};
use crate::storage::store::SqlCipherLedgerStore;

const RECENT_OCCURRENCE_LIMIT: i64 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRecurringRuleOutcome {
    pub rule_id: String,
    pub idempotent_replay: bool,
}

fn map_db_err(err: rusqlite::Error) -> CoreError {
    CoreError::Storage(err.to_string())
}

fn parse_template(raw: &str) -> Result<RecurringRuleTemplate, CoreError> {
    serde_json::from_str(raw).map_err(|e| {
        CoreError::validation(
            codes::INVALID_RECURRING_RULE,
            format!("invalid recurring rule template JSON: {e}"),
        )
    })
}

fn serialize_template(template: &RecurringRuleTemplate) -> Result<String, CoreError> {
    serde_json::to_string(template).map_err(|e| {
        CoreError::validation(
            codes::INVALID_RECURRING_RULE,
            format!("failed to serialize recurring rule template: {e}"),
        )
    })
}

fn parse_due_date(occ_key: &str, created_at: i64) -> LedgerDate {
    LedgerDate::parse(occ_key)
        .or_else(|_| LedgerDate::from_unix_timestamp_shanghai(created_at))
        .unwrap_or_else(|_| LedgerDate::new(1970, 1, 1).expect("epoch date valid"))
}

fn read_rule_rows(conn: &Connection) -> Result<Vec<RecurringRule>, CoreError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, name, template_json, is_enabled, created_at, updated_at \
             FROM recurring_rules ORDER BY created_at DESC, id ASC",
        )
        .map_err(map_db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(map_db_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, template_json, enabled_i64, created_at, updated_at) =
            row.map_err(map_db_err)?;
        let template = parse_template(&template_json)?;
        out.push(RecurringRule {
            id,
            name,
            template,
            is_enabled: enabled_i64 != 0,
            created_at,
            updated_at,
        });
    }
    Ok(out)
}

fn evaluate_attention_reason(
    snap: &RecurringTemplateSnapshot,
    status: RecurringOccurrenceStatus,
    budgets_by_id: &HashMap<String, (String, BudgetStatus, i64)>,
    active_cat_ids: &HashSet<String>,
) -> Option<String> {
    if status != RecurringOccurrenceStatus::Pending {
        return None;
    }
    if let Some(ref cid) = snap.category_id {
        if !active_cat_ids.contains(cid) {
            return Some("关联分类已删除，确认时将按未分类处理或请编辑规则".to_owned());
        }
    }
    let mut overdraft_names = Vec::new();
    for bid in &snap.budget_ids {
        match budgets_by_id.get(bid) {
            None => return Some("关联预算已删除，请确认时重新选择或更新规则".to_owned()),
            Some((name, BudgetStatus::Archived, _)) => {
                return Some(format!("关联预算「{name}」已归档，需先处理预算或跳过本期"));
            }
            Some((name, BudgetStatus::Deleted, _)) => {
                return Some(format!("关联预算「{name}」已删除，请编辑规则后再入账"));
            }
            Some((name, _, balance_cents)) => {
                if *balance_cents < snap.amount_cents {
                    overdraft_names.push(name.clone());
                }
            }
        }
    }
    if !overdraft_names.is_empty() {
        return Some(format!(
            "预计导致预算超支：{}，需确认后入账",
            overdraft_names.join("、")
        ));
    }
    Some("等待确认入账".to_owned())
}

impl SqlCipherLedgerStore {
    pub fn list_recurring_rules(&self) -> Result<Vec<RecurringRule>, CoreError> {
        read_rule_rows(self.database().connection())
    }

    pub fn find_recurring_rule(&self, rule_id: &str) -> Result<RecurringRule, CoreError> {
        let row: Option<(String, String, String, i64, i64, i64)> = {
            let mut stmt = self
                .database()
                .connection()
                .prepare_cached(
                    "SELECT id, name, template_json, is_enabled, created_at, updated_at \
                     FROM recurring_rules WHERE id = ?1",
                )
                .map_err(map_db_err)?;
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
            .map_err(map_db_err)?
        };
        let Some((id, name, template_json, enabled_i64, created_at, updated_at)) = row else {
            return Err(CoreError::validation(
                codes::RECURRING_RULE_NOT_FOUND,
                format!("recurring rule '{rule_id}' not found"),
            ));
        };
        Ok(RecurringRule {
            id,
            name,
            template: parse_template(&template_json)?,
            is_enabled: enabled_i64 != 0,
            created_at,
            updated_at,
        })
    }

    pub fn create_recurring_rule(&mut self, rule: &RecurringRule) -> Result<(), CoreError> {
        validate_recurring_rule(&rule.name, &rule.template)?;
        let template_json = serialize_template(&rule.template)?;
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO recurring_rules \
                     (id, name, template_json, is_enabled, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![
                rule.id,
                rule.name.trim(),
                template_json,
                i64::from(rule.is_enabled),
                rule.created_at,
                rule.updated_at,
            ])
            .map_err(map_db_err)?;
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    /// Atomically persists `operations` + `recurring_rules` and bumps `ledger_meta.revision` (F01).
    /// Replays the original `rule_id` on matching `(idempotency_key, command_fingerprint)` and
    /// rejects mismatched fingerprints with `IDEMPOTENCY_CONFLICT`.
    pub fn create_recurring_rule_idempotent(
        &mut self,
        rule: &RecurringRule,
        operation_id: &str,
        idempotency_key: &str,
        command_fingerprint: &str,
        now: i64,
    ) -> Result<CreateRecurringRuleOutcome, CoreError> {
        validate_recurring_rule(&rule.name, &rule.template)?;
        let trimmed_key = idempotency_key.trim();
        if trimmed_key.is_empty() {
            return Err(CoreError::validation(
                codes::EMPTY_IDEMPOTENCY_KEY,
                "idempotency_key must not be empty",
            ));
        }
        let template_json = serialize_template(&rule.template)?;
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let existing_op: Option<(String, String, String)> = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT id, command_fingerprint, summary \
                     FROM operations WHERE idempotency_key = ?1",
                )
                .map_err(map_db_err)?;
            stmt.query_row(params![trimmed_key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .map_err(map_db_err)?
        };
        if let Some((_op_id, stored_fp, stored_summary)) = existing_op {
            if stored_fp != command_fingerprint {
                return Err(CoreError::validation(
                    codes::IDEMPOTENCY_CONFLICT,
                    "idempotency key reused with different command fingerprint",
                ));
            }
            let replayed_rule_id = stored_summary
                .strip_prefix("create_recurring_rule:")
                .map(str::to_owned)
                .unwrap_or_else(|| rule.id.clone());
            tx.commit().map_err(map_db_err)?;
            return Ok(CreateRecurringRuleOutcome {
                rule_id: replayed_rule_id,
                idempotent_replay: true,
            });
        }

        let current_rev_i64: i64 = {
            let mut stmt = tx
                .prepare_cached("SELECT revision FROM ledger_meta WHERE id = 1")
                .map_err(map_db_err)?;
            stmt.query_row([], |r| r.get(0)).map_err(map_db_err)?
        };
        let new_rev_i64 = current_rev_i64.checked_add(1).ok_or_else(|| {
            CoreError::coded(
                abacus_core::ErrorCode::AmountOverflow,
                "ledger revision exceeds i64",
            )
        })?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE ledger_meta SET revision = ?1, updated_at = ?2 WHERE id = 1",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![new_rev_i64, now])
                .map_err(map_db_err)?;
        }
        let op_summary = format!("create_recurring_rule:{}", rule.id);
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO operations \
                     (id, idempotency_key, command_kind, command_fingerprint, summary, result_revision, created_at) \
                     VALUES (?1, ?2, 'create_recurring_rule', ?3, ?4, ?5, ?6)",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![
                operation_id,
                trimmed_key,
                command_fingerprint,
                op_summary,
                new_rev_i64,
                now,
            ])
            .map_err(map_db_err)?;
        }
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO recurring_rules \
                     (id, name, template_json, is_enabled, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![
                rule.id,
                rule.name.trim(),
                template_json,
                i64::from(rule.is_enabled),
                rule.created_at,
                rule.updated_at,
            ])
            .map_err(map_db_err)?;
        }
        tx.commit().map_err(map_db_err)?;
        Ok(CreateRecurringRuleOutcome {
            rule_id: rule.id.clone(),
            idempotent_replay: false,
        })
    }

    pub fn update_recurring_rule(&mut self, rule: &RecurringRule) -> Result<(), CoreError> {
        validate_recurring_rule(&rule.name, &rule.template)?;
        let template_json = serialize_template(&rule.template)?;
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let changed = {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE recurring_rules \
                     SET name = ?2, template_json = ?3, is_enabled = ?4, updated_at = ?5 \
                     WHERE id = ?1",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![
                rule.id,
                rule.name.trim(),
                template_json,
                i64::from(rule.is_enabled),
                rule.updated_at,
            ])
            .map_err(map_db_err)?
        };
        if changed == 0 {
            return Err(CoreError::validation(
                codes::RECURRING_RULE_NOT_FOUND,
                format!("recurring rule '{}' not found", rule.id),
            ));
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    pub fn set_recurring_rule_enabled(
        &mut self,
        rule_id: &str,
        enabled: bool,
        now: i64,
    ) -> Result<(), CoreError> {
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let changed = {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE recurring_rules SET is_enabled = ?2, updated_at = ?3 WHERE id = ?1",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![rule_id, i64::from(enabled), now])
                .map_err(map_db_err)?
        };
        if changed == 0 {
            return Err(CoreError::validation(
                codes::RECURRING_RULE_NOT_FOUND,
                format!("recurring rule '{rule_id}' not found"),
            ));
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    pub fn delete_recurring_rule(&mut self, rule_id: &str) -> Result<(), CoreError> {
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached("DELETE FROM recurring_occurrences WHERE rule_id = ?1")
                .map_err(map_db_err)?;
            stmt.execute(params![rule_id]).map_err(map_db_err)?;
        }
        let changed = {
            let mut stmt = tx
                .prepare_cached("DELETE FROM recurring_rules WHERE id = ?1")
                .map_err(map_db_err)?;
            stmt.execute(params![rule_id]).map_err(map_db_err)?
        };
        if changed == 0 {
            return Err(CoreError::validation(
                codes::RECURRING_RULE_NOT_FOUND,
                format!("recurring rule '{rule_id}' not found"),
            ));
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    pub fn find_recurring_occurrence(
        &self,
        occurrence_id: &str,
    ) -> Result<RecurringOccurrence, CoreError> {
        let row: Option<(String, String, String, String, Option<String>, i64)> = {
            let mut stmt = self
                .database()
                .connection()
                .prepare_cached(
                    "SELECT id, rule_id, occurrence_key, status, transaction_id, created_at \
                     FROM recurring_occurrences WHERE id = ?1",
                )
                .map_err(map_db_err)?;
            stmt.query_row(params![occurrence_id], |r| {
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
            .map_err(map_db_err)?
        };
        let Some((id, rule_id, occurrence_key, status_raw, transaction_id, created_at)) = row
        else {
            return Err(CoreError::validation(
                codes::RECURRING_OCCURRENCE_NOT_FOUND,
                format!("recurring occurrence '{occurrence_id}' not found"),
            ));
        };
        Ok(RecurringOccurrence {
            id,
            rule_id,
            due_date: parse_due_date(&occurrence_key, created_at),
            occurrence_key,
            status: RecurringOccurrenceStatus::parse(&status_raw)?,
            transaction_id,
            created_at,
        })
    }

    pub fn list_occurrence_keys_for_rule(
        &self,
        rule_id: &str,
    ) -> Result<HashSet<String>, CoreError> {
        let mut stmt = self
            .database()
            .connection()
            .prepare_cached("SELECT occurrence_key FROM recurring_occurrences WHERE rule_id = ?1")
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![rule_id], |r| r.get::<_, String>(0))
            .map_err(map_db_err)?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row.map_err(map_db_err)?);
        }
        Ok(set)
    }

    pub fn list_pending_occurrence_keys_for_rule(
        &self,
        rule_id: &str,
    ) -> Result<HashSet<String>, CoreError> {
        let mut stmt = self
            .database()
            .connection()
            .prepare_cached(
                "SELECT occurrence_key FROM recurring_occurrences \
                 WHERE rule_id = ?1 AND status = 'pending'",
            )
            .map_err(map_db_err)?;
        let rows = stmt
            .query_map(params![rule_id], |r| r.get::<_, String>(0))
            .map_err(map_db_err)?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row.map_err(map_db_err)?);
        }
        Ok(set)
    }

    pub fn is_rule_processed_on_date(
        &self,
        rule_id: &str,
        date: LedgerDate,
    ) -> Result<bool, CoreError> {
        let date_iso = date.to_iso_string();
        let mut stmt = self
            .database()
            .connection()
            .prepare_cached(
                "SELECT EXISTS( \
                    SELECT 1 FROM recurring_occurrences \
                    WHERE rule_id = ?1 AND occurrence_key = ?2 \
                      AND status IN ('recorded', 'skipped', 'failed') \
                    LIMIT 1 \
                 )",
            )
            .map_err(map_db_err)?;
        let exists_i64: i64 = stmt
            .query_row(params![rule_id, date_iso], |r| r.get(0))
            .map_err(map_db_err)?;
        Ok(exists_i64 != 0)
    }

    /// Inserts a recurring occurrence idempotently using `UNIQUE(rule_id, occurrence_key)`.
    /// Returns `true` if a new row was inserted, `false` if that occurrence already existed.
    pub fn insert_recurring_occurrence_if_absent(
        &mut self,
        occ: &RecurringOccurrence,
    ) -> Result<bool, CoreError> {
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let inserted = {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO recurring_occurrences \
                     (id, rule_id, occurrence_key, status, transaction_id, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![
                occ.id,
                occ.rule_id,
                occ.occurrence_key,
                occ.status.as_str(),
                occ.transaction_id,
                occ.created_at,
            ])
            .map_err(map_db_err)?
        };
        tx.commit().map_err(map_db_err)?;
        Ok(inserted > 0)
    }

    /// Inserts a batch of recurring occurrences in a single `BEGIN IMMEDIATE` transaction (R32).
    pub fn insert_recurring_occurrences_batch(
        &mut self,
        occs: &[RecurringOccurrence],
    ) -> Result<u32, CoreError> {
        if occs.is_empty() {
            return Ok(0);
        }
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut inserted_count: u32 = 0;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO recurring_occurrences \
                     (id, rule_id, occurrence_key, status, transaction_id, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(map_db_err)?;
            for occ in occs {
                let inserted = stmt
                    .execute(params![
                        occ.id,
                        occ.rule_id,
                        occ.occurrence_key,
                        occ.status.as_str(),
                        occ.transaction_id,
                        occ.created_at,
                    ])
                    .map_err(map_db_err)?;
                if inserted > 0 {
                    inserted_count = inserted_count.saturating_add(1);
                }
            }
        }
        tx.commit().map_err(map_db_err)?;
        Ok(inserted_count)
    }

    pub fn update_recurring_occurrence_status(
        &mut self,
        occurrence_id: &str,
        status: RecurringOccurrenceStatus,
        transaction_id: Option<&str>,
    ) -> Result<(), CoreError> {
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let changed = {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE recurring_occurrences \
                     SET status = ?2, transaction_id = ?3 \
                     WHERE id = ?1",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![occurrence_id, status.as_str(), transaction_id])
                .map_err(map_db_err)?
        };
        if changed == 0 {
            return Err(CoreError::validation(
                codes::RECURRING_OCCURRENCE_NOT_FOUND,
                format!("recurring occurrence '{occurrence_id}' not found"),
            ));
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    pub fn update_recurring_occurrence_by_key(
        &mut self,
        rule_id: &str,
        occurrence_key: &str,
        status: RecurringOccurrenceStatus,
        transaction_id: Option<&str>,
    ) -> Result<(), CoreError> {
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE recurring_occurrences \
                     SET status = ?3, transaction_id = ?4 \
                     WHERE rule_id = ?1 AND occurrence_key = ?2",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![
                rule_id,
                occurrence_key,
                status.as_str(),
                transaction_id
            ])
            .map_err(map_db_err)?;
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    /// Atomically skips a recurring occurrence only if it is still `pending` (R14).
    pub fn skip_recurring_occurrence_if_pending(
        &mut self,
        occurrence_id: &str,
    ) -> Result<(), CoreError> {
        let tx = self
            .database_mut()
            .begin_immediate()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let changed = {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE recurring_occurrences \
                     SET status = 'skipped', transaction_id = NULL \
                     WHERE id = ?1 AND status = 'pending'",
                )
                .map_err(map_db_err)?;
            stmt.execute(params![occurrence_id]).map_err(map_db_err)?
        };
        if changed == 0 {
            let exists: Option<String> = {
                let mut stmt = tx
                    .prepare_cached("SELECT status FROM recurring_occurrences WHERE id = ?1")
                    .map_err(map_db_err)?;
                stmt.query_row(params![occurrence_id], |r| r.get(0))
                    .optional()
                    .map_err(map_db_err)?
            };
            return Err(if exists.is_some() {
                CoreError::validation(
                    codes::RECURRING_OCCURRENCE_ALREADY_PROCESSED,
                    "该周期支出实例已处理",
                )
            } else {
                CoreError::validation(
                    codes::RECURRING_OCCURRENCE_NOT_FOUND,
                    format!("recurring occurrence '{occurrence_id}' not found"),
                )
            });
        }
        tx.commit().map_err(map_db_err)?;
        Ok(())
    }

    /// Indexed check for whether any active (non-deleted) transaction exists on `date`.
    pub fn has_active_transaction_on_date(&self, date: LedgerDate) -> Result<bool, CoreError> {
        let date_str = date.to_iso_string();
        let mut stmt = self
            .database()
            .connection()
            .prepare_cached(
                "SELECT EXISTS( \
                    SELECT 1 FROM transactions \
                    WHERE deleted_at IS NULL AND accounting_date = ?1 \
                    LIMIT 1 \
                 )",
            )
            .map_err(map_db_err)?;
        let exists_i64: i64 = stmt
            .query_row(params![date_str], |r| r.get(0))
            .map_err(map_db_err)?;
        Ok(exists_i64 != 0)
    }

    /// Single-snapshot read powering the recurring expenses page (W09, R22, R31, R33).
    pub fn query_recurring_view(
        &self,
        today: LedgerDate,
        pending_limit: u32,
        pending_offset: u32,
    ) -> Result<RecurringView, CoreError> {
        self.query_recurring_view_paged(
            today,
            pending_limit,
            pending_offset,
            None,
            OPTION_PAGE_DEFAULT_LIMIT,
            0,
        )
    }

    /// Bounded single-snapshot read with SQL-side pagination and keyword filtering for both
    /// `pending_occurrences` and `rules` (F08 Scheme A).
    pub fn query_recurring_view_paged(
        &self,
        today: LedgerDate,
        pending_limit: u32,
        pending_offset: u32,
        rules_keyword: Option<&str>,
        rules_limit: u32,
        rules_offset: u32,
    ) -> Result<RecurringView, CoreError> {
        let clamped_pending_limit = pending_limit.clamp(1, 100);
        let clamped_rules_limit = rules_limit.clamp(1, 100);
        let trimmed_rules_kw = rules_keyword.map(str::trim).filter(|s| !s.is_empty());

        let guard = ReadTransactionGuard::begin(self.database().connection())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let conn = guard.connection();

        let revision_i64: i64 = conn
            .prepare_cached("SELECT revision FROM ledger_meta WHERE id = 1")
            .map_err(map_db_err)?
            .query_row([], |r| r.get(0))
            .map_err(map_db_err)?;
        let revision = u64::try_from(revision_i64).unwrap_or(0);

        let (rules_where_sql, rules_where_args): (String, Vec<Value>) =
            if let Some(kw) = trimmed_rules_kw {
                (
                    "WHERE name LIKE ? ESCAPE '\\'".to_owned(),
                    vec![Value::Text(escape_like_pattern(kw))],
                )
            } else {
                (String::new(), Vec::new())
            };

        let rules_count_sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_enabled != 0 THEN 1 ELSE 0 END), 0) \
             FROM recurring_rules {rules_where_sql}"
        );
        let (rules_total_i64, enabled_rules_i64): (i64, i64) = conn
            .prepare_cached(&rules_count_sql)
            .map_err(map_db_err)?
            .query_row(params_from_iter(rules_where_args.iter()), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(map_db_err)?;
        let rules_total_count = u64::try_from(rules_total_i64).unwrap_or(0);
        let enabled_rules_count = u64::try_from(enabled_rules_i64).unwrap_or(0);
        let effective_rules_offset = if rules_total_count == 0 {
            0
        } else if u64::from(rules_offset) >= rules_total_count {
            let last_page = (rules_total_count - 1) / u64::from(clamped_rules_limit);
            u32::try_from(last_page * u64::from(clamped_rules_limit)).unwrap_or(0)
        } else {
            rules_offset
        };

        let mut rules_list_args = rules_where_args;
        rules_list_args.push(Value::Integer(i64::from(clamped_rules_limit)));
        rules_list_args.push(Value::Integer(i64::from(effective_rules_offset)));
        let rules_list_sql = format!(
            "SELECT id, name, template_json, is_enabled, created_at, updated_at \
             FROM recurring_rules {rules_where_sql} \
             ORDER BY created_at DESC, id ASC \
             LIMIT ? OFFSET ?"
        );
        let page_rules: Vec<RecurringRule> = {
            let mut stmt = conn.prepare_cached(&rules_list_sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(rules_list_args.iter()), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .map_err(map_db_err)?;
            let mut out = Vec::new();
            for row in rows {
                let (id, name, template_json, enabled_i64, created_at, updated_at) =
                    row.map_err(map_db_err)?;
                out.push(RecurringRule {
                    id,
                    name,
                    template: parse_template(&template_json)?,
                    is_enabled: enabled_i64 != 0,
                    created_at,
                    updated_at,
                });
            }
            out
        };

        // H6: Bound dropdown option lists to a single page instead of scanning the entire table.
        let (categories_total_count, _, _, categories_has_more, categories, _) =
            query_category_options_in_tx(conn, None, OPTION_PAGE_DEFAULT_LIMIT, 0, &[])?;
        let (budgets_total_count, _, _, budgets_has_more, budgets, _) = query_budget_options_in_tx(
            conn,
            today,
            None,
            true,
            OPTION_PAGE_DEFAULT_LIMIT,
            0,
            &[],
            &[],
        )?;

        let pending_total_i64: i64 = conn
            .prepare_cached("SELECT COUNT(*) FROM recurring_occurrences WHERE status = 'pending'")
            .map_err(map_db_err)?
            .query_row([], |r| r.get(0))
            .map_err(map_db_err)?;
        let pending_total_count = u64::try_from(pending_total_i64).unwrap_or(0);
        let effective_pending_offset = if pending_total_count == 0 {
            0
        } else if u64::from(pending_offset) >= pending_total_count {
            let last_page = (pending_total_count - 1) / u64::from(clamped_pending_limit);
            u32::try_from(last_page * u64::from(clamped_pending_limit)).unwrap_or(0)
        } else {
            pending_offset
        };

        let page_rule_ids: Vec<String> = page_rules.iter().map(|r| r.id.clone()).collect();
        let mut pending_counts: HashMap<String, u64> = HashMap::new();
        for chunk in page_rule_ids.chunks(SQL_IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT rule_id, COUNT(*) FROM recurring_occurrences \
                 WHERE status = 'pending' AND rule_id IN ({}) GROUP BY rule_id",
                placeholders(chunk.len())
            );
            let mut stmt = conn.prepare(&sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
                .map_err(map_db_err)?;
            for row in rows {
                let (rid, cnt) = row.map_err(map_db_err)?;
                pending_counts.insert(rid, u64::try_from(cnt).unwrap_or(0));
            }
        }

        // R33: Scope today-processed check strictly to rules on the current page.
        let today_iso = today.to_iso_string();
        let mut today_processed_rule_ids: HashSet<String> = HashSet::new();
        for chunk in page_rule_ids.chunks(SQL_IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT rule_id FROM recurring_occurrences \
                 WHERE occurrence_key = ? AND status IN ('recorded', 'skipped', 'failed') \
                   AND rule_id IN ({})",
                placeholders(chunk.len())
            );
            let mut args: Vec<Value> = Vec::with_capacity(1 + chunk.len());
            args.push(Value::Text(today_iso.clone()));
            args.extend(chunk.iter().cloned().map(Value::Text));
            let mut stmt = conn.prepare(&sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(args.iter()), |r| r.get::<_, String>(0))
                .map_err(map_db_err)?;
            for row in rows {
                today_processed_rule_ids.insert(row.map_err(map_db_err)?);
            }
        }

        // R22: Preload existing occurrence keys strictly before lookback floor for page rules.
        let lookback_floor = today.add_days(-MAX_RECURRING_CATCHUP_DAYS)?;
        let lookback_floor_iso = lookback_floor.to_iso_string();
        let old_page_rule_ids: Vec<String> = page_rules
            .iter()
            .filter(|r| r.is_enabled && r.template.earliest_active_start_date() < lookback_floor)
            .map(|r| r.id.clone())
            .collect();
        let mut existing_keys_before_floor: HashMap<String, HashSet<String>> = HashMap::new();
        for chunk in old_page_rule_ids.chunks(SQL_IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT rule_id, occurrence_key FROM recurring_occurrences \
                 WHERE occurrence_key < ? AND rule_id IN ({})",
                placeholders(chunk.len())
            );
            let mut args: Vec<Value> = Vec::with_capacity(1 + chunk.len());
            args.push(Value::Text(lookback_floor_iso.clone()));
            args.extend(chunk.iter().cloned().map(Value::Text));
            let mut stmt = conn.prepare(&sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(args.iter()), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(map_db_err)?;
            for row in rows {
                let (rid, key) = row.map_err(map_db_err)?;
                existing_keys_before_floor
                    .entry(rid)
                    .or_default()
                    .insert(key);
            }
        }

        type RawOccRow = (String, String, String, String, Option<String>, i64);
        let mut pending_rows: Vec<RawOccRow> = Vec::new();
        {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, rule_id, occurrence_key, status, transaction_id, created_at \
                     FROM recurring_occurrences \
                     WHERE status = 'pending' \
                     ORDER BY occurrence_key ASC, id ASC \
                     LIMIT ?1 OFFSET ?2",
                )
                .map_err(map_db_err)?;
            let rows = stmt
                .query_map(
                    params![
                        i64::from(clamped_pending_limit),
                        i64::from(effective_pending_offset)
                    ],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, i64>(5)?,
                        ))
                    },
                )
                .map_err(map_db_err)?;
            for row in rows {
                pending_rows.push(row.map_err(map_db_err)?);
            }
        }

        let mut recent_rows: Vec<RawOccRow> = Vec::new();
        {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, rule_id, occurrence_key, status, transaction_id, created_at \
                     FROM recurring_occurrences \
                     WHERE status != 'pending' \
                     ORDER BY occurrence_key DESC, created_at DESC, id DESC \
                     LIMIT ?1",
                )
                .map_err(map_db_err)?;
            let rows = stmt
                .query_map(params![RECENT_OCCURRENCE_LIMIT], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .map_err(map_db_err)?;
            for row in rows {
                recent_rows.push(row.map_err(map_db_err)?);
            }
        }

        // Batch-fetch any rules referenced by pending/recent occurrences that sit outside this page.
        let page_rule_id_set: HashSet<&str> = page_rules.iter().map(|r| r.id.as_str()).collect();
        let mut extra_rule_ids: Vec<String> = Vec::new();
        let mut seen_extra_rids: HashSet<String> = HashSet::new();
        for (_, rid, _, _, _, _) in pending_rows.iter().chain(recent_rows.iter()) {
            if !page_rule_id_set.contains(rid.as_str()) && seen_extra_rids.insert(rid.clone()) {
                extra_rule_ids.push(rid.clone());
            }
        }
        let mut extra_rules: Vec<RecurringRule> = Vec::new();
        for chunk in extra_rule_ids.chunks(SQL_IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, name, template_json, is_enabled, created_at, updated_at \
                 FROM recurring_rules WHERE id IN ({})",
                placeholders(chunk.len())
            );
            let mut stmt = conn.prepare(&sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .map_err(map_db_err)?;
            for row in rows {
                let (id, name, template_json, enabled_i64, created_at, updated_at) =
                    row.map_err(map_db_err)?;
                extra_rules.push(RecurringRule {
                    id,
                    name,
                    template: parse_template(&template_json)?,
                    is_enabled: enabled_i64 != 0,
                    created_at,
                    updated_at,
                });
            }
        }

        let rules_by_id: HashMap<String, &RecurringRule> = page_rules
            .iter()
            .chain(extra_rules.iter())
            .map(|r| (r.id.clone(), r))
            .collect();

        // R13 + H6: Batch-load actual recorded transaction snapshots in O(1) SQL queries.
        struct RecordedTxSnapshot {
            amount_cents: i64,
            category_id: Option<String>,
            category_name_snapshot: String,
            budget_ids: Vec<String>,
            note: String,
        }
        let mut recorded_tx_ids: Vec<String> = Vec::new();
        let mut seen_recorded_tx_ids: HashSet<String> = HashSet::new();
        for (_, _, _, status_s, tx_id_opt, _) in pending_rows.iter().chain(recent_rows.iter()) {
            if status_s == "recorded" {
                if let Some(ref tx_id) = tx_id_opt {
                    if seen_recorded_tx_ids.insert(tx_id.clone()) {
                        recorded_tx_ids.push(tx_id.clone());
                    }
                }
            }
        }

        let mut links_by_tx: HashMap<String, Vec<String>> = HashMap::new();
        for chunk in recorded_tx_ids.chunks(SQL_IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT expense_id, budget_id FROM expense_budget_links \
                 WHERE expense_id IN ({}) ORDER BY expense_id ASC, budget_id ASC",
                placeholders(chunk.len())
            );
            let mut stmt = conn.prepare(&sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(map_db_err)?;
            for row in rows {
                let (eid, bid) = row.map_err(map_db_err)?;
                links_by_tx.entry(eid).or_default().push(bid);
            }
        }

        let mut recorded_tx_map: HashMap<String, RecordedTxSnapshot> = HashMap::new();
        for chunk in recorded_tx_ids.chunks(SQL_IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, amount_cents, category_id, category_name_snapshot, note \
                 FROM transactions WHERE id IN ({})",
                placeholders(chunk.len())
            );
            let mut stmt = conn.prepare(&sql).map_err(map_db_err)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })
                .map_err(map_db_err)?;
            for row in rows {
                let (tid, amount_cents, category_id, category_name_snapshot, note) =
                    row.map_err(map_db_err)?;
                let budget_ids = links_by_tx.remove(&tid).unwrap_or_default();
                recorded_tx_map.insert(
                    tid,
                    RecordedTxSnapshot {
                        amount_cents,
                        category_id,
                        category_name_snapshot,
                        budget_ids,
                        note,
                    },
                );
            }
        }

        // H6 + F03: Resolve metadata only for page rules, occurrence-referenced rules, and recorded txs.
        let mut active_cat_names: HashMap<String, String> = categories
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();
        let mut missing_rule_cat_ids: Vec<String> = Vec::new();
        let mut seen_missing_cids: HashSet<String> = HashSet::new();
        for rule in page_rules.iter().chain(extra_rules.iter()) {
            let cat_iter = rule
                .template
                .category_id
                .iter()
                .chain(
                    rule.template
                        .history_segments
                        .iter()
                        .filter_map(|s| s.category_id.as_ref()),
                )
                .chain(
                    rule.template
                        .pending_snapshots
                        .values()
                        .filter_map(|s| s.category_id.as_ref()),
                );
            for cid in cat_iter {
                if !active_cat_names.contains_key(cid) && seen_missing_cids.insert(cid.clone()) {
                    missing_rule_cat_ids.push(cid.clone());
                }
            }
        }
        if !missing_rule_cat_ids.is_empty() {
            for cat in query_categories_by_ids(conn, &missing_rule_cat_ids)? {
                active_cat_names.insert(cat.id, cat.name);
            }
        }
        let active_cat_ids: HashSet<String> = active_cat_names.keys().cloned().collect();

        let mut all_budgets_by_id: HashMap<String, (String, BudgetStatus, i64)> = budgets
            .iter()
            .map(|b| (b.id.clone(), (b.name.clone(), b.status, b.balance_cents)))
            .collect();
        let mut missing_budget_ids: Vec<String> = Vec::new();
        let mut seen_missing_bids: HashSet<String> = HashSet::new();
        for bid in page_rules
            .iter()
            .chain(extra_rules.iter())
            .flat_map(|r| {
                r.template
                    .budget_ids
                    .iter()
                    .chain(
                        r.template
                            .history_segments
                            .iter()
                            .flat_map(|s| s.budget_ids.iter()),
                    )
                    .chain(
                        r.template
                            .pending_snapshots
                            .values()
                            .flat_map(|s| s.budget_ids.iter()),
                    )
            })
            .chain(recorded_tx_map.values().flat_map(|s| s.budget_ids.iter()))
        {
            if !all_budgets_by_id.contains_key(bid) && seen_missing_bids.insert(bid.clone()) {
                missing_budget_ids.push(bid.clone());
            }
        }
        if !missing_budget_ids.is_empty() {
            for b in query_budgets_by_ids_or_pools(conn, today, &missing_budget_ids, &[], true)? {
                all_budgets_by_id.insert(b.id, (b.name, b.status, b.balance_cents));
            }
        }

        let map_occ_row = |id: String,
                           rule_id: String,
                           occ_key: String,
                           status_s: String,
                           tx_id: Option<String>,
                           created_at: i64|
         -> Result<Option<RecurringOccurrenceDto>, CoreError> {
            let Some(rule) = rules_by_id.get(&rule_id) else {
                return Ok(None);
            };
            let status = RecurringOccurrenceStatus::parse(&status_s)?;
            let due_date = parse_due_date(&occ_key, created_at);
            let rule_fingerprint = recurring_rule_state_fingerprint(rule);
            if status == RecurringOccurrenceStatus::Recorded {
                if let Some(snap) = tx_id.as_deref().and_then(|tid| recorded_tx_map.get(tid)) {
                    let budget_names = snap
                        .budget_ids
                        .iter()
                        .map(|bid| {
                            all_budgets_by_id
                                .get(bid)
                                .map(|(n, _, _)| n.clone())
                                .unwrap_or_else(|| bid.clone())
                        })
                        .collect();
                    return Ok(Some(RecurringOccurrenceDto {
                        id,
                        rule_id,
                        rule_name: rule.name.clone(),
                        amount_cents: snap.amount_cents,
                        due_date,
                        status,
                        transaction_id: tx_id,
                        category_id: snap.category_id.clone(),
                        category_name: snap.category_name_snapshot.clone(),
                        budget_ids: snap.budget_ids.clone(),
                        budget_names,
                        note: snap.note.clone(),
                        attention_reason: None,
                        rule_fingerprint,
                        created_at,
                    }));
                }
            }
            let snap = rule.template.resolve_occurrence_snapshot(due_date);
            let attention_reason =
                evaluate_attention_reason(&snap, status, &all_budgets_by_id, &active_cat_ids);
            let cat_name = snap
                .category_id
                .as_deref()
                .and_then(|cid| active_cat_names.get(cid))
                .cloned()
                .unwrap_or_else(|| UNCATEGORIZED_LABEL.to_owned());
            let budget_names = snap
                .budget_ids
                .iter()
                .map(|bid| {
                    all_budgets_by_id
                        .get(bid)
                        .map(|(n, _, _)| n.clone())
                        .unwrap_or_else(|| bid.clone())
                })
                .collect();
            Ok(Some(RecurringOccurrenceDto {
                id,
                rule_id,
                rule_name: rule.name.clone(),
                amount_cents: snap.amount_cents,
                due_date,
                status,
                transaction_id: tx_id,
                category_id: snap.category_id,
                category_name: cat_name,
                budget_ids: snap.budget_ids,
                budget_names,
                note: snap.note,
                attention_reason,
                rule_fingerprint,
                created_at,
            }))
        };

        let mut pending_occurrences = Vec::new();
        for (id, rid, key, status_s, tx_id, created_at) in pending_rows {
            if let Some(dto) = map_occ_row(id, rid, key, status_s, tx_id, created_at)? {
                pending_occurrences.push(dto);
            }
        }

        let mut recent_occurrences = Vec::new();
        for (id, rid, key, status_s, tx_id, created_at) in recent_rows {
            if let Some(dto) = map_occ_row(id, rid, key, status_s, tx_id, created_at)? {
                recent_occurrences.push(dto);
            }
        }

        let empty_key_set: HashSet<String> = HashSet::new();
        let rule_dtos: Vec<RecurringRuleDto> = page_rules
            .into_iter()
            .map(|r| {
                let rule_fingerprint = recurring_rule_state_fingerprint(&r);
                let next_due_date = compute_next_due_date(
                    &r.template,
                    r.is_enabled,
                    today,
                    today_processed_rule_ids.contains(&r.id),
                )
                .ok()
                .flatten();
                let (
                    skipped_before_window_start,
                    skipped_before_window_end,
                    skipped_before_window_count,
                ) = if r.is_enabled && r.template.earliest_active_start_date() < lookback_floor {
                    let existing = existing_keys_before_floor
                        .get(&r.id)
                        .unwrap_or(&empty_key_set);
                    match compute_lookback_truncation(&r.template, today, existing) {
                        Ok(Some(t)) => (
                            Some(t.skipped_start_date),
                            Some(t.skipped_end_date),
                            t.skipped_count,
                        ),
                        _ => (None, None, 0),
                    }
                } else {
                    (None, None, 0)
                };
                let category_name = r
                    .template
                    .category_id
                    .as_deref()
                    .and_then(|cid| active_cat_names.get(cid))
                    .cloned()
                    .unwrap_or_else(|| UNCATEGORIZED_LABEL.to_owned());
                let budget_names = r
                    .template
                    .budget_ids
                    .iter()
                    .map(|bid| {
                        all_budgets_by_id
                            .get(bid)
                            .map(|(n, _, _)| n.clone())
                            .unwrap_or_else(|| bid.clone())
                    })
                    .collect();
                let pending_count = pending_counts.get(&r.id).copied().unwrap_or(0);
                RecurringRuleDto {
                    id: r.id,
                    name: r.name,
                    amount_cents: r.template.amount_cents,
                    cadence: r.template.cadence,
                    execution_mode: r.template.execution_mode,
                    start_date: r.template.start_date,
                    schedule_effective_from: r.template.schedule_effective_from,
                    next_due_date,
                    category_id: r.template.category_id,
                    category_name,
                    budget_ids: r.template.budget_ids,
                    budget_names,
                    note: r.template.note,
                    is_enabled: r.is_enabled,
                    pending_count,
                    skipped_before_window_start,
                    skipped_before_window_end,
                    skipped_before_window_count,
                    rule_fingerprint,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                }
            })
            .collect();

        guard
            .finish()
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let rules_has_more =
            u64::from(effective_rules_offset) + (rule_dtos.len() as u64) < rules_total_count;
        let pending_has_more = u64::from(effective_pending_offset)
            + (pending_occurrences.len() as u64)
            < pending_total_count;

        Ok(RecurringView {
            revision,
            today,
            rules: rule_dtos,
            rules_total_count,
            enabled_rules_count,
            rules_limit: clamped_rules_limit,
            rules_offset: effective_rules_offset,
            rules_has_more,
            pending_occurrences,
            pending_total_count,
            pending_limit: clamped_pending_limit,
            pending_offset: effective_pending_offset,
            pending_has_more,
            recent_occurrences,
            categories,
            categories_total_count,
            categories_has_more,
            budgets,
            budgets_total_count,
            budgets_has_more,
        })
    }

    /// O(1) single-rule DTO lookup used after create/update/toggle so off-page rules (#51+)
    /// are always returned accurately without scanning the entire `recurring_rules` table.
    pub fn query_recurring_rule_dto(
        &self,
        today: LedgerDate,
        rule_id: &str,
    ) -> Result<RecurringRuleDto, CoreError> {
        let guard = ReadTransactionGuard::begin(self.database().connection())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let conn = guard.connection();

        let row: Option<(String, String, String, i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT id, name, template_json, is_enabled, created_at, updated_at \
                 FROM recurring_rules WHERE id = ?1",
            )
            .map_err(map_db_err)?
            .query_row(params![rule_id], |r| {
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
            .map_err(map_db_err)?;
        let Some((id, name, template_json, enabled_i64, created_at, updated_at)) = row else {
            return Err(CoreError::validation(
                codes::RECURRING_RULE_NOT_FOUND,
                format!("recurring rule '{rule_id}' not found"),
            ));
        };
        let r = RecurringRule {
            id,
            name,
            template: parse_template(&template_json)?,
            is_enabled: enabled_i64 != 0,
            created_at,
            updated_at,
        };
        let rule_fingerprint = recurring_rule_state_fingerprint(&r);
        let today_iso = today.to_iso_string();
        let today_processed: bool = conn
            .prepare_cached(
                "SELECT EXISTS( \
                    SELECT 1 FROM recurring_occurrences \
                    WHERE rule_id = ?1 AND occurrence_key = ?2 \
                      AND status IN ('recorded', 'skipped', 'failed') LIMIT 1 \
                 )",
            )
            .map_err(map_db_err)?
            .query_row(params![r.id, today_iso], |row| row.get::<_, i64>(0))
            .map_err(map_db_err)?
            != 0;
        let pending_count_i64: i64 = conn
            .prepare_cached(
                "SELECT COUNT(*) FROM recurring_occurrences \
                 WHERE rule_id = ?1 AND status = 'pending'",
            )
            .map_err(map_db_err)?
            .query_row(params![r.id], |row| row.get(0))
            .map_err(map_db_err)?;
        let pending_count = u64::try_from(pending_count_i64).unwrap_or(0);

        let lookback_floor = today.add_days(-MAX_RECURRING_CATCHUP_DAYS)?;
        let (skipped_before_window_start, skipped_before_window_end, skipped_before_window_count) =
            if r.is_enabled && r.template.earliest_active_start_date() < lookback_floor {
                let floor_iso = lookback_floor.to_iso_string();
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT occurrence_key FROM recurring_occurrences \
                         WHERE rule_id = ?1 AND occurrence_key < ?2",
                    )
                    .map_err(map_db_err)?;
                let existing: HashSet<String> = stmt
                    .query_map(params![r.id, floor_iso], |row| row.get::<_, String>(0))
                    .map_err(map_db_err)?
                    .collect::<Result<HashSet<_>, _>>()
                    .map_err(map_db_err)?;
                match compute_lookback_truncation(&r.template, today, &existing) {
                    Ok(Some(t)) => (
                        Some(t.skipped_start_date),
                        Some(t.skipped_end_date),
                        t.skipped_count,
                    ),
                    _ => (None, None, 0),
                }
            } else {
                (None, None, 0)
            };

        let category_name = if let Some(ref cid) = r.template.category_id {
            query_categories_by_ids(conn, std::slice::from_ref(cid))?
                .into_iter()
                .next()
                .map(|c| c.name)
                .unwrap_or_else(|| UNCATEGORIZED_LABEL.to_owned())
        } else {
            UNCATEGORIZED_LABEL.to_owned()
        };
        let budget_names = if r.template.budget_ids.is_empty() {
            Vec::new()
        } else {
            let map: HashMap<String, String> =
                query_budgets_by_ids_or_pools(conn, today, &r.template.budget_ids, &[], true)?
                    .into_iter()
                    .map(|b| (b.id, b.name))
                    .collect();
            r.template
                .budget_ids
                .iter()
                .map(|bid| map.get(bid).cloned().unwrap_or_else(|| bid.clone()))
                .collect()
        };
        let next_due_date =
            compute_next_due_date(&r.template, r.is_enabled, today, today_processed)
                .ok()
                .flatten();

        guard
            .finish()
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        Ok(RecurringRuleDto {
            id: r.id,
            name: r.name,
            amount_cents: r.template.amount_cents,
            cadence: r.template.cadence,
            execution_mode: r.template.execution_mode,
            start_date: r.template.start_date,
            schedule_effective_from: r.template.schedule_effective_from,
            next_due_date,
            category_id: r.template.category_id,
            category_name,
            budget_ids: r.template.budget_ids,
            budget_names,
            note: r.template.note,
            is_enabled: r.is_enabled,
            pending_count,
            skipped_before_window_start,
            skipped_before_window_end,
            skipped_before_window_count,
            rule_fingerprint,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}
