use serde::{Deserialize, Serialize};

use crate::application::coordinator::{LedgerCommand, PreparedPlan};
use crate::domain::change_plan::{ChangePlan, LedgerSnapshot};
use crate::errors::{codes, CoreError, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitResult {
    pub operation_id: String,
    pub revision: u64,
    pub idempotent_replay: bool,
}

/// Outcome of the single-snapshot interactive save path (H5).
/// Either committed immediately in one transaction or returned for explicit confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecuteOrPrepareResult {
    Committed(CommitResult),
    NeedsConfirmation(Box<PreparedPlan>),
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

    /// Single-snapshot command execution path (R32).
    /// Implementations holding a transactional connection can override this to avoid loading
    /// the full ledger snapshot twice across plan compilation and transactional validation.
    fn execute_command(
        &mut self,
        command: &LedgerCommand,
        idempotency_key: &str,
        confirmed: bool,
    ) -> Result<CommitResult, CoreError> {
        let fingerprint = command.command_fingerprint();
        if let Some(replay) = self.check_idempotency(idempotency_key, &fingerprint)? {
            return Ok(replay);
        }
        let snapshot = self.load_snapshot()?;
        let plan = command.plan_on(&snapshot)?;
        if (plan.requires_confirmation || !plan.warnings.is_empty()) && !confirmed {
            return Err(CoreError::validation(
                codes::CONFIRMATION_REQUIRED,
                "plan requires explicit user confirmation before commit",
            ));
        }
        self.commit_plan(
            &plan,
            command.command_kind(),
            idempotency_key,
            command.recorded_at(),
        )
    }

    /// Single-snapshot interactive save path (H5).
    /// Checks idempotency and optional `expected_revision` first, loads the snapshot once,
    /// plans, and either commits immediately or returns `NeedsConfirmation` with zero writes.
    fn execute_or_prepare_at_revision(
        &mut self,
        command: &LedgerCommand,
        idempotency_key: &str,
        expected_revision: Option<u64>,
    ) -> Result<ExecuteOrPrepareResult, CoreError> {
        let fingerprint = command.command_fingerprint();
        if let Some(replay) = self.check_idempotency(idempotency_key, &fingerprint)? {
            return Ok(ExecuteOrPrepareResult::Committed(replay));
        }
        if let Some(expected) = expected_revision {
            let actual = self.current_revision()?;
            if actual != expected {
                return Err(CoreError::coded(
                    ErrorCode::StalePlan,
                    format!("expected revision {expected}, actual {actual}"),
                ));
            }
        }
        let snapshot = self.load_snapshot()?;
        let plan = command.plan_on(&snapshot)?;
        if plan.requires_confirmation || !plan.warnings.is_empty() {
            return Ok(ExecuteOrPrepareResult::NeedsConfirmation(Box::new(
                PreparedPlan::new(command.command_kind(), command.recorded_at(), plan),
            )));
        }
        let res = self.commit_plan(
            &plan,
            command.command_kind(),
            idempotency_key,
            command.recorded_at(),
        )?;
        Ok(ExecuteOrPrepareResult::Committed(res))
    }
}
