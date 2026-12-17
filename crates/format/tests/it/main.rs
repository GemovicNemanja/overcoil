//! The `format` crate's integration tests, one module per area, built into this one test
//! executable: cargo links each file directly under `tests/` into an executable of its own, and
//! each of those weighs tens of megabytes (`ENGINEERING.md` §6).

mod creation;
mod edits;
mod parsing;
mod parsing_2;
mod properties;
mod properties_2;
mod rules_2;
mod shapes;
