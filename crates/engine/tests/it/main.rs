//! The `engine` crate's integration tests, one module per area, built into this one test
//! executable: cargo links each file directly under `tests/` into an executable of its own, and
//! each of those weighs tens of megabytes (`ENGINEERING.md` §6).

mod adoption;
mod advisories;
mod artifacts;
mod bash;
mod environment;
mod examples;
mod flow_results;
mod flow_runs;
mod profiles;
mod recipes;
mod redaction;
mod results;
mod shapes;
