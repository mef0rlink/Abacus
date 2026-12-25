use serde::{Deserialize, Serialize};

use crate::domain::change_plan::{ChangePlan, LedgerSnapshot};
use crate::errors::CoreError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitResult {
    pub operation_id: String,
    pub revision: u64,
    pub idempotent_replay: bool,
}

/// Abstract persistence port implemented by `abacus-data::SqlCipherLedgerStore`.
pub trait LedgerStore {
    fn load_snapshot(&mut self) -> Result<LedgerSnapshot, CoreError>;

    fn current_revision(&mut self) -> Result<u64, CoreError>;

    /// Check whether `idempotency_key` has already been committed.
    /// Returns `Ok(Some(result))` for an exact replay, `Err(IDEMPOTENCY_CONFLICT)` for a mismatched
    /// fingerprint, or `Ok(None)` when the key has not been seen yet.
    fn check_idempotency(
        &mut self,
        idempotency_key: &str,
        command_fingerprint: &str,
    ) -> Result<Option<CommitResult>, CoreError>;

    fn commit_plan(
        &mut self,
        plan: &ChangePlan,
        command_kind: &str,
        idempotency_key: &str,
        recorded_at: i64,
    ) -> Result<CommitResult, CoreError>;
}
