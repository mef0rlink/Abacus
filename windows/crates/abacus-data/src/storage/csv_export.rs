use std::collections::HashMap;
use std::path::Path;

use abacus_core::domain::{LedgerDate, LedgerSnapshot, SHANGHAI_OFFSET_SECONDS};

use crate::error::DataError;
use crate::storage::generation::write_file_atomic;
use crate::storage::store::load_snapshot_from_conn;
use crate::storage::SqlCipherLedgerStore;

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const HEADER: &str =
    "id,type,date,time with offset,amount,category snapshot,budget names,note,originalExpenseID";

pub struct CsvExportService;

impl CsvExportService {
    pub fn export_to_file(
        store: &SqlCipherLedgerStore,
        destination: &Path,
    ) -> Result<u64, DataError> {
        let (bytes, count) = Self::export_to_bytes(store)?;
        write_file_atomic(destination, &bytes)?;
        Ok(count)
    }

    pub fn export_to_bytes(store: &SqlCipherLedgerStore) -> Result<(Vec<u8>, u64), DataError> {
        let read_tx = store.database().begin_read()?;
        let snapshot = load_snapshot_from_conn(read_tx.connection())?;
        read_tx.finish()?;
        Ok(Self::encode_snapshot(&snapshot))
    }

    pub fn encode_snapshot(snapshot: &LedgerSnapshot) -> (Vec<u8>, u64) {
        let budget_names: HashMap<&str, &str> = snapshot
            .budgets
            .iter()
            .map(|b| (b.id.as_str(), b.name.as_str()))
            .collect();

        let mut links_by_expense: HashMap<&str, Vec<&str>> = HashMap::new();
        for link in &snapshot.expense_budget_links {
            if let Some(&bname) = budget_names.get(link.budget_id.as_str()) {
                links_by_expense
                    .entry(link.expense_id.as_str())
                    .or_default()
                    .push(bname);
            }
        }
        for list in links_by_expense.values_mut() {
            list.sort_unstable();
        }

        let mut live_txs: Vec<_> = snapshot
            .transactions
            .iter()
            .filter(|t| t.deleted_at.is_none())
            .collect();
        live_txs.sort_by(|a, b| {
            a.occurred_at
                .cmp(&b.occurred_at)
                .then_with(|| a.id.cmp(&b.id))
        });

        let mut csv = String::with_capacity(live_txs.len() * 128 + HEADER.len() + 4);
        csv.push_str(HEADER);
        csv.push_str("\r\n");

        for tx in &live_txs {
            let linked_budgets = links_by_expense
                .get(tx.id.as_str())
                .map(|names| names.join("; "))
                .unwrap_or_default();
            let amount_text = format_cents_yuan(tx.amount.cents());
            let time_with_offset = format_rfc3339_shanghai(tx.occurred_at);
            let cols = [
                tx.id.as_str(),
                tx.kind.as_str(),
                &tx.accounting_date.to_iso_string(),
                &time_with_offset,
                &amount_text,
                tx.category_name_snapshot.as_str(),
                linked_budgets.as_str(),
                tx.note.as_str(),
                tx.original_expense_id.as_deref().unwrap_or(""),
            ];
            for (idx, col) in cols.iter().enumerate() {
                if idx > 0 {
                    csv.push(',');
                }
                csv.push_str(&escape_csv_field(col));
            }
            csv.push_str("\r\n");
        }

        let mut bytes = Vec::with_capacity(UTF8_BOM.len() + csv.len());
        bytes.extend_from_slice(UTF8_BOM);
        bytes.extend_from_slice(csv.as_bytes());
        (bytes, live_txs.len() as u64)
    }
}

/// RFC 4180 quoting with spreadsheet formula injection guard (`=`, `+`, `-`, `@`, `\t`, `\r`).
pub fn escape_csv_field(value: &str) -> String {
    let first_non_ws = value.chars().find(|c| !c.is_whitespace());
    let needs_guard = value.starts_with('\t')
        || value.starts_with('\r')
        || matches!(first_non_ws, Some('=' | '+' | '-' | '@'));
    let mut out = String::with_capacity(value.len() + 4);
    out.push('"');
    if needs_guard {
        out.push('\'');
    }
    for ch in value.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn format_cents_yuan(cents: i64) -> String {
    let neg = cents < 0;
    let abs = i128::from(cents).unsigned_abs();
    let yuan = abs / 100;
    let frac = abs % 100;
    if neg {
        format!("-{yuan}.{frac:02}")
    } else {
        format!("{yuan}.{frac:02}")
    }
}

/// Pure integer RFC 3339 formatter fixed to `Asia/Shanghai` (`+08:00`).
pub fn format_rfc3339_shanghai(unix_secs: i64) -> String {
    let local = unix_secs.saturating_add(SHANGHAI_OFFSET_SECONDS);
    let days = local.div_euclid(86_400);
    let sec_of_day = local.rem_euclid(86_400);
    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;
    let date = LedgerDate::from_epoch_days(days)
        .map(|d| d.to_iso_string())
        .unwrap_or_else(|_| "1970-01-01".to_owned());
    format!("{date}T{hour:02}:{minute:02}:{second:02}+08:00")
}
