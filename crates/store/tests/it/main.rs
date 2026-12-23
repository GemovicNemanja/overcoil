//! The `store` crate's integration tests, one module per area, built into this one test
//! executable: cargo links each file directly under `tests/` into an executable of its own, and
//! each of those weighs tens of megabytes (`ENGINEERING.md` §6).

// Declared under cfg(test) so clippy treats its helpers as test code (ENGINEERING.md §5).
#[cfg(test)]
mod support;

mod catalogue;
mod chain;
mod enrollments;
mod exports;
mod flow_crash_points;
mod flow_transactions;
mod flows;
mod history;
mod keep_awake;
mod key_records;
mod limits;
mod migrations;
mod opening;
mod output_folders;
mod problems;
mod profiles;
mod recovery;
mod repairs;
mod requests;
mod retention;
mod runs;
mod schedule_moves;
mod schedules;
mod schema;
mod secrets;
mod setting_lines;
mod shapes;
mod tombstones;
mod writes;
