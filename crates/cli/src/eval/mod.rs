//! The authoring evaluation harness (`spec/testing/authoring-eval.md`): the task set, the
//! transcripts of an agent's exchange with `overcoil mcp`, scoring them, the report, and the
//! opt-in live run behind `make eval`.
//!
//! Nothing here calls a model. Tests score recorded transcripts and drive scripted ones through
//! the MCP server; only [`live`] starts the agent command a person names, and only from the
//! `overcoil-eval` binary.

pub mod command;
pub mod drive;
pub mod live;
pub mod report;
pub mod score;
pub mod tasks;
pub mod transcript;
