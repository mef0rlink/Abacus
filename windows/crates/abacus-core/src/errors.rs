use thiserror::Error;

pub mod codes {
    pub const REFUND_EXCEEDS_EXPENSE: &str = "REFUND_EXCEEDS_EXPENSE";
    pub const INSUFFICIENT_RECOVERABLE_FUNDS: &str = "INSUFFICIENT_RECOVERABLE_FUNDS";
    pub const STALE_PLAN: &str = "STALE_PLAN";
    pub const DATABASE_LOCKED: &str = "DATABASE_LOCKED";
    pub const BACKUP_INCOMPATIBLE: &str = "BACKUP_INCOMPATIBLE";
    pub const AMOUNT_OVERFLOW: &str = "AMOUNT_OVERFLOW";

    pub const INVALID_AMOUNT: &str = "INVALID_AMOUNT";
    pub const INVALID_DATE: &str = "INVALID_DATE";
    pub const INVALID_DATE_RANGE: &str = "INVALID_DATE_RANGE";
    pub const EMPTY_NAME: &str = "EMPTY_NAME";

    pub const CATEGORY_NOT_FOUND: &str = "CATEGORY_NOT_FOUND";
    pub const CATEGORY_DELETED: &str = "CATEGORY_DELETED";

    pub const BUDGET_NOT_FOUND: &str = "BUDGET_NOT_FOUND";
    pub const BUDGET_DELETED: &str = "BUDGET_DELETED";
    pub const BUDGET_OUT_OF_RANGE_EXPENSES: &str = "BUDGET_OUT_OF_RANGE_EXPENSES";
    pub const DUPLICATE_BUDGET_LINK: &str = "DUPLICATE_BUDGET_LINK";

    pub const POOL_NOT_FOUND: &str = "POOL_NOT_FOUND";
    pub const INCOME_ALLOCATION_MISMATCH: &str = "INCOME_ALLOCATION_MISMATCH";
    pub const EMPTY_ALLOCATIONS: &str = "EMPTY_ALLOCATIONS";

    pub const EXPENSE_NOT_FOUND: &str = "EXPENSE_NOT_FOUND";
    pub const ORIGINAL_NOT_EXPENSE: &str = "ORIGINAL_NOT_EXPENSE";

    pub const INVARIANT_VIOLATION: &str = "INVARIANT_VIOLATION";
    pub const DUPLICATE_ID: &str = "DUPLICATE_ID";
    pub const DUPLICATE_CATEGORY_NAME: &str = "DUPLICATE_CATEGORY_NAME";
    pub const RESERVED_CATEGORY_NAME: &str = "RESERVED_CATEGORY_NAME";
    pub const IDEMPOTENCY_CONFLICT: &str = "IDEMPOTENCY_CONFLICT";
    pub const CONFIRMATION_REQUIRED: &str = "CONFIRMATION_REQUIRED";
    pub const EMPTY_IDEMPOTENCY_KEY: &str = "EMPTY_IDEMPOTENCY_KEY";
    pub const STORAGE_ERROR: &str = "STORAGE_ERROR";
    pub const INVALID_FIXTURE: &str = "INVALID_FIXTURE";

    pub const SAME_POOL_TRANSFER: &str = "SAME_POOL_TRANSFER";
    pub const DUPLICATE_RELEASE: &str = "DUPLICATE_RELEASE";
    pub const PROVENANCE_CYCLE: &str = "PROVENANCE_CYCLE";
    pub const REPLACEMENT_SELECTION_REQUIRED: &str = "REPLACEMENT_SELECTION_REQUIRED";
    pub const INVALID_REPLACEMENT_SELECTION: &str = "INVALID_REPLACEMENT_SELECTION";
    pub const OPERATION_NOT_FOUND: &str = "OPERATION_NOT_FOUND";

    pub const BUDGET_ARCHIVED: &str = "BUDGET_ARCHIVED";
    pub const BUDGET_ARCHIVED_OUT_OF_RANGE: &str = "BUDGET_ARCHIVED_OUT_OF_RANGE";
    pub const BUDGET_NOT_ARCHIVED: &str = "BUDGET_NOT_ARCHIVED";
    pub const INVALID_EXTENSION_DATE: &str = "INVALID_EXTENSION_DATE";
    pub const TRANSACTION_NOT_FOUND: &str = "TRANSACTION_NOT_FOUND";
    pub const TRANSACTION_DELETED: &str = "TRANSACTION_DELETED";
    pub const TRASH_GROUP_NOT_FOUND: &str = "TRASH_GROUP_NOT_FOUND";
    pub const EXPENSE_ALREADY_LINKED: &str = "EXPENSE_ALREADY_LINKED";
    pub const SETTLEMENT_CONFLICT: &str = "SETTLEMENT_CONFLICT";

    pub const PASSWORD_TOO_SHORT: &str = "PASSWORD_TOO_SHORT";
    pub const INVALID_CREDENTIALS: &str = "INVALID_CREDENTIALS";
    pub const INVALID_RECOVERY_KEY: &str = "INVALID_RECOVERY_KEY";
    pub const BIOMETRIC_UNAVAILABLE: &str = "BIOMETRIC_UNAVAILABLE";
    pub const BIOMETRIC_FAILED: &str = "BIOMETRIC_FAILED";
    pub const BIOMETRIC_CANCELLED: &str = "BIOMETRIC_CANCELLED";
    pub const BIOMETRIC_LOCKED_OUT: &str = "BIOMETRIC_LOCKED_OUT";
    pub const UNSUPPORTED_ENVELOPE: &str = "UNSUPPORTED_ENVELOPE";
    pub const MISSING_DATABASE: &str = "MISSING_DATABASE";
    pub const CORRUPT_DATABASE: &str = "CORRUPT_DATABASE";
    pub const ALREADY_INITIALIZED: &str = "ALREADY_INITIALIZED";
    pub const NOT_INITIALIZED: &str = "NOT_INITIALIZED";
    pub const INVALID_BACKUP: &str = "INVALID_BACKUP";
    pub const BACKUP_DIRECTORY_UNAVAILABLE: &str = "BACKUP_DIRECTORY_UNAVAILABLE";
    pub const BACKUP_FILE_CHANGED: &str = "BACKUP_FILE_CHANGED";
    pub const BUDGET_HAS_POSITIVE_BALANCE: &str = "BUDGET_HAS_POSITIVE_BALANCE";
    pub const OPERATION_CANCELLED: &str = "OPERATION_CANCELLED";
    pub const SCHEMA_MIGRATION_FAILED: &str = "SCHEMA_MIGRATION_FAILED";

    pub const RECURRING_RULE_NOT_FOUND: &str = "RECURRING_RULE_NOT_FOUND";
    pub const RECURRING_OCCURRENCE_NOT_FOUND: &str = "RECURRING_OCCURRENCE_NOT_FOUND";
    pub const RECURRING_OCCURRENCE_ALREADY_PROCESSED: &str =
        "RECURRING_OCCURRENCE_ALREADY_PROCESSED";
    pub const INVALID_RECURRING_RULE: &str = "INVALID_RECURRING_RULE";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    RefundExceedsExpense,
    InsufficientRecoverableFunds,
    StalePlan,
    DatabaseLocked,
    BackupIncompatible,
    AmountOverflow,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RefundExceedsExpense => codes::REFUND_EXCEEDS_EXPENSE,
            Self::InsufficientRecoverableFunds => codes::INSUFFICIENT_RECOVERABLE_FUNDS,
            Self::StalePlan => codes::STALE_PLAN,
            Self::DatabaseLocked => codes::DATABASE_LOCKED,
            Self::BackupIncompatible => codes::BACKUP_INCOMPATIBLE,
            Self::AmountOverflow => codes::AMOUNT_OVERFLOW,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    #[error("{code}: {message}")]
    Coded { code: &'static str, message: String },

    #[error("{code}: {message}")]
    Validation { code: &'static str, message: String },

    #[error("{code}: {message}")]
    InvariantViolation { code: &'static str, message: String },

    #[error("STORAGE_ERROR: {0}")]
    Storage(String),

    #[error("INVALID_FIXTURE: {0}")]
    InvalidFixture(String),
}

impl CoreError {
    pub fn coded(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Coded {
            code: code.as_str(),
            message: message.into(),
        }
    }

    pub fn validation(code: &'static str, message: impl Into<String>) -> Self {
        Self::Validation {
            code,
            message: message.into(),
        }
    }

    pub fn invariant(code: &'static str, message: impl Into<String>) -> Self {
        Self::InvariantViolation {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Coded { code, .. }
            | Self::Validation { code, .. }
            | Self::InvariantViolation { code, .. } => code,
            Self::Storage(_) => codes::STORAGE_ERROR,
            Self::InvalidFixture(_) => codes::INVALID_FIXTURE,
        }
    }
}
