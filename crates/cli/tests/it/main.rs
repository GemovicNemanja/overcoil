//! The `cli` crate's integration tests, one module per area, built into this one test
//! executable: cargo links each file directly under `tests/` into an executable of its own, and
//! each of those weighs tens of megabytes (`AGENTS.md` §6).

// Declared under cfg(test) so clippy treats its helpers as test code (AGENTS.md §5).
#[cfg(test)]
mod support;

mod arguments;
mod auto_update;
mod catalogue;
mod check;
mod clients;
mod conventions;
mod decisions;
mod doctor;
mod embedding;
mod end_to_end;
mod evals;
mod exit_codes;
mod export;
mod flows;
mod hooks;
mod install;
mod log;
mod mcp;
mod mcp_clients;
mod observing;
mod pre_push;
mod presence_refusals;
mod private_check;
mod problems;
mod proposals;
mod publish_release;
mod release;
mod repair;
mod requests;
mod run_confirmation;
mod runtime;
mod schedules;
mod secret_import;
mod verification;
mod versions;
mod work_commands;
