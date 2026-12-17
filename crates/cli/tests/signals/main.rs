//! The `cli` crate's tests that interrupt their own process, apart from the crate's other
//! integration tests in `tests/it`. A SIGINT reaches every listener in the process, so in the
//! shared executable it would also end another test's `run --wait`; here every test holds one
//! lock, so only one listens when an interrupt arrives (`ENGINEERING.md` §6).

use std::sync::{Mutex, MutexGuard};

// Declared under cfg(test) so clippy treats its helpers as test code (ENGINEERING.md §5).
#[cfg(test)]
#[path = "../it/support/mod.rs"]
mod support;

mod following;
mod interrupt;

/// One interrupting test at a time in this process, since a SIGINT reaches every listener.
pub fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
