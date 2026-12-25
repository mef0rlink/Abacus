use serde::{Deserialize, Serialize};

use crate::errors::{codes, CoreError};

pub const DEFAULT_TRASH_RETENTION_SECONDS: i64 = 30 * 86_400;
pub const PURGED_CATEGORY_PLACEHOLDER: &str = "已永久删除";
pub const PURGED_BUDGET_PLACEHOLDER: &str = "已永久删除预算";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrashMemberKind {
    Transaction,
    Budget,
}

impl TrashMemberKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transaction => "transaction",
            Self::Budget => "budget",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        match s {
            "transaction" => Ok(Self::Transaction),
            "budget" => Ok(Self::Budget),
            other => Err(CoreError::invariant(
                codes::INVARIANT_VIOLATION,
                format!("unknown trash member kind '{other}'"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrashMemberRef {
    pub kind: TrashMemberKind,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashGroup {
    pub group_id: String,
    pub members: Vec<TrashMemberRef>,
    pub deleted_at: i64,
    pub purge_after: i64,
}
