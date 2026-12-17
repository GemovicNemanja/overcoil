//! The `catalogue` crate's integration tests, one module per area, built into this one test
//! executable: cargo links each file directly under `tests/` into an executable of its own, and
//! each of those weighs tens of megabytes (`ENGINEERING.md` §6).

// Declared under cfg(test) so clippy treats its helpers as test code (ENGINEERING.md §5).
#[cfg(test)]
mod support;

mod composition;
mod conformance;
mod drift;
mod reconciliation;
mod rescan;
