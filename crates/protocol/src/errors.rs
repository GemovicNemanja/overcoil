//! The shape of the error registry, `spec/protocol/errors.json`, and of the smaller registries the
//! `policy` and `scheduling` areas keep for their approval-endpoint codes.
//!
//! The registry is data. Nothing here lists a code: a program loads the file and reads it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `spec/protocol/errors.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorRegistry {
    pub protocol: u32,
    pub overcoil_cli: u32,
    pub exit_codes: Vec<ExitCode>,
    pub next_step_actions: Vec<NextStepAction>,
    pub codes: Vec<ErrorCode>,
}

/// The registry an area keeps for the codes only the approval endpoint returns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AreaErrorRegistry {
    pub codes: Vec<ErrorCode>,
}

/// One row of the frozen exit code table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitCode {
    pub exit: i32,
    pub name: String,
    pub meaning: String,
}

/// One registered next-step action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStepAction {
    pub action: String,
    pub meaning: String,
}

/// One error code with everything the registry states about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorCode {
    pub code: String,
    /// Absent for the codes an area owns, which reach no exit code of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    pub retryable: bool,
    pub consumes_request_id: bool,
    pub surface: Vec<String>,
    pub next_step: String,
    pub meaning: String,
    /// The JSON Schema of the code's `details`.
    pub details: Value,
}
