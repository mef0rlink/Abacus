use std::collections::{HashMap, HashSet};

use abacus_core::application::view_state::{
    BudgetSummaryDto, CategoryItemDto, RecurringOccurrenceDto, RecurringRuleDto, RecurringView,
};
use abacus_core::domain::{
    next_due_date_on_or_after, validate_recurring_rule, BudgetStatus, LedgerDate,
    RecurringOccurrence, RecurringOccurrenceStatus, RecurringRule, RecurringRuleTemplate,
    UNCATEGORIZED_LABEL,
};
use abacus_core::{codes, CoreError};
use rusqlite::{params, Connection, OptionalExtension};

use crate::storage::database::ReadTransactionGuard;
use crate::storage::store::SqlCipherLedgerStore;

const RECENT_OCCURRENCE_LIMIT: i64 = 50;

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
    rule: &RecurringRule,
    status: RecurringOccurrenceStatus,
    budgets_by_id: &HashMap<String, (String, BudgetStatus, i64)>,
    active_cat_ids: &HashSet<String>,
) -> Option<String> {
    if status != RecurringOccurrenceStatus::Pending {
        return None;
    }
    if let Some(ref cid) = rule.template.category_id {
        if !active_cat_ids.contains(cid) {
            return Some("关联分类已删除，确认时将按未分类处理或请编辑规则".to_owned());
        }
    }
    let mut overdraft_names = Vec::new();
    for bid in &rule.template.budget_ids {
        match budgets_by_id.get(bid) {
            None => return Some("关联预算已删除，请确认时重新选择或更新规则".to_owned()),
            Some((name, BudgetStatus::Archived, _)) => {
                return Some(format!("关联预算「{name}」已归档，需先处理预算或跳过本期"));
            }
            Some((name, BudgetStatus::Deleted, _)) => {
                return Some(format!("关联预算「{name}」已删除，请编辑规则后再入账"));
            }
            Some((name, _, balance_cents)) => {
                if *balance_cents < rule.template.amount_cents {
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

    /// Single-snapshot read powering the recurring expenses page (W09).
    pub fn query_recurring_view(&self, today: LedgerDate) -> Result<RecurringView, CoreError> {
        let guard = ReadTransactionGuard::begin(self.database().connection())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let conn = guard.connection();

        let revision_i64: i64 = conn
            .prepare_cached("SELECT revision FROM ledger_meta WHERE id = 1")
            .map_err(map_db_err)?
            .query_row([], |r| r.get(0))
            .map_err(map_db_err)?;
        let revision = u64::try_from(revision_i64).unwrap_or(0);

        let rules = read_rule_rows(conn)?;
        let rules_by_id: HashMap<String, &RecurringRule> =
            rules.iter().map(|r| (r.id.clone(), r)).collect();

        // Active categories with tx_count inside the same read snapshot.
        let categories: Vec<CategoryItemDto> = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT c.id, c.name, c.is_preset, \
                            (SELECT COUNT(*) FROM transactions t \
                             WHERE t.category_id = c.id AND t.deleted_at IS NULL) \
                     FROM categories c \
                     WHERE c.deleted_at IS NULL \
                     ORDER BY c.sort_order ASC, c.id ASC",
                )
                .map_err(map_db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(CategoryItemDto {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        is_preset: r.get::<_, i64>(2)? != 0,
                        tx_count: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .map_err(map_db_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(map_db_err)?
        };

        let active_cat_names: HashMap<String, String> = categories
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();
        let active_cat_ids: HashSet<String> = active_cat_names.keys().cloned().collect();

        // Budgets & balances inside the same read snapshot.
        let mut all_budgets_by_id: HashMap<String, (String, BudgetStatus, i64)> = HashMap::new();
        let mut budgets: Vec<BudgetSummaryDto> = Vec::new();
        {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT b.id, b.pool_id, b.name, b.amount_cents, b.start_date, b.end_date, \
                            b.status, b.lifecycle_generation, COALESCE(SUM(p.delta_cents), 0) \
                     FROM budgets b \
                     LEFT JOIN postings p ON p.pool_id = b.pool_id \
                     GROUP BY b.id, b.pool_id, b.name, b.amount_cents, b.start_date, b.end_date, \
                              b.status, b.lifecycle_generation \
                     ORDER BY b.start_date DESC, b.id ASC",
                )
                .map_err(map_db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                    ))
                })
                .map_err(map_db_err)?;
            for row in rows {
                let (id, pool_id, name, amount_cents, start_s, end_s, status_s, gen_i64, bal) =
                    row.map_err(map_db_err)?;
                let status = BudgetStatus::parse(&status_s)?;
                all_budgets_by_id.insert(id.clone(), (name.clone(), status, bal));
                if status != BudgetStatus::Deleted {
                    let start_date = LedgerDate::parse(&start_s)?;
                    let end_date = LedgerDate::parse(&end_s)?;
                    let spent_cents = (amount_cents - bal).max(0);
                    budgets.push(BudgetSummaryDto {
                        id,
                        pool_id,
                        name,
                        amount_cents,
                        total_funded_cents: amount_cents,
                        balance_cents: bal,
                        spent_cents,
                        start_date,
                        end_date,
                        status,
                        is_overdraft: bal < 0,
                        lifecycle_generation: u32::try_from(gen_i64.max(1)).unwrap_or(1),
                        settled_carried_cents: 0,
                    });
                }
            }
        }

        let mut pending_counts: HashMap<String, u64> = HashMap::new();
        {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT rule_id, COUNT(*) FROM recurring_occurrences \
                     WHERE status = 'pending' GROUP BY rule_id",
                )
                .map_err(map_db_err)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(map_db_err)?;
            for row in rows {
                let (rid, cnt) = row.map_err(map_db_err)?;
                pending_counts.insert(rid, u64::try_from(cnt).unwrap_or(0));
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
            let cat_name = rule
                .template
                .category_id
                .as_deref()
                .and_then(|cid| active_cat_names.get(cid))
                .cloned()
                .unwrap_or_else(|| UNCATEGORIZED_LABEL.to_owned());
            let budget_names = rule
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
            let attention_reason =
                evaluate_attention_reason(rule, status, &all_budgets_by_id, &active_cat_ids);
            Ok(Some(RecurringOccurrenceDto {
                id,
                rule_id,
                rule_name: rule.name.clone(),
                amount_cents: rule.template.amount_cents,
                due_date: parse_due_date(&occ_key, created_at),
                status,
                transaction_id: tx_id,
                category_id: rule.template.category_id.clone(),
                category_name: cat_name,
                budget_ids: rule.template.budget_ids.clone(),
                budget_names,
                note: rule.template.note.clone(),
                attention_reason,
                created_at,
            }))
        };

        let mut pending_occurrences = Vec::new();
        {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, rule_id, occurrence_key, status, transaction_id, created_at \
                     FROM recurring_occurrences \
                     WHERE status = 'pending' \
                     ORDER BY occurrence_key ASC, id ASC",
                )
                .map_err(map_db_err)?;
            let rows = stmt
                .query_map([], |r| {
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
                let (id, rid, key, status_s, tx_id, created_at) = row.map_err(map_db_err)?;
                if let Some(dto) = map_occ_row(id, rid, key, status_s, tx_id, created_at)? {
                    pending_occurrences.push(dto);
                }
            }
        }

        let mut recent_occurrences = Vec::new();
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
                let (id, rid, key, status_s, tx_id, created_at) = row.map_err(map_db_err)?;
                if let Some(dto) = map_occ_row(id, rid, key, status_s, tx_id, created_at)? {
                    recent_occurrences.push(dto);
                }
            }
        }

        let rule_dtos = rules
            .into_iter()
            .map(|r| {
                let next_due_date = if r.is_enabled {
                    next_due_date_on_or_after(&r.template, today).ok()
                } else {
                    None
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
                    next_due_date,
                    category_id: r.template.category_id,
                    category_name,
                    budget_ids: r.template.budget_ids,
                    budget_names,
                    note: r.template.note,
                    is_enabled: r.is_enabled,
                    pending_count,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                }
            })
            .collect();

        guard
            .finish()
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        Ok(RecurringView {
            revision,
            today,
            rules: rule_dtos,
            pending_occurrences,
            recent_occurrences,
            categories,
            budgets,
        })
    }
}
