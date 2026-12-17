//! Full Disk Access (`ARCHITECTURE.md` §2.5, decision 0008): the runtime's check behind the platform
//! seam, the latest result `runtime.status` and `doctor` report, and the reach preparation is
//! given (`spec/environment/baseline.md`, Protected locations).
//!
//! The runtime checks at startup, which also lists Overcoil in the Full Disk Access pane, each
//! time the privacy daemon says a record changed, every time a run's gates are evaluated: when it
//! is requested, when it is previewed and inside its dispatch transaction, scheduled or not, and
//! when `runtime.status` is read and the latest check is older than [`Recheck::STATUS`] allows,
//! so a grant reaches the app even when the privacy daemon's notification doesn't. A check that did not find the grant, including one this process can't make, leaves
//! preparation outside every protected location, and the boundary refuses a run that names one
//! with `full_disk_access_missing` (`spec/policy/gates.md`).

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use overcoil_engine::locations::{Protection, Reach};
use overcoil_protocol::ops::FullDiskAccess;
use overcoil_protocol::settings::SettingValue;
use overcoil_store::chain::{ChainRecord, Integrity};

use crate::clock::Clock;
use crate::settings_file::resolve::Context;
use crate::settings_file::safety::in_force;

/// The safety key whose value in force adds folders to the protected locations
/// (`spec/storage/settings.json`).
pub const PROTECTED_EXTRA: &str = "protected_locations.extra";

/// Checks whether the runtime holds Full Disk Access. The binary takes the platform's from
/// [`crate::platform::access_probe`]; a test substitutes one that answers what it is told, so no
/// test reads the privacy database.
pub trait AccessProbe: Send + Sync {
    /// One check: `Granted` or `Missing`, or `Unknown` when this process can't check, because
    /// it is not the helper's bundle or the platform has no privacy system to ask.
    fn probe(&self) -> FullDiskAccess;

    /// Calls `on_change` each time the grant may have changed, for the rest of the process's
    /// life. A probe with nothing to watch never calls it; an error says why the watch didn't
    /// start.
    fn watch(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Result<(), String> {
        drop(on_change);
        Ok(())
    }
}

/// The probe of a process that can't check: every answer is `Unknown`, which the boundary treats
/// as a missing grant.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unchecked;

impl AccessProbe for Unchecked {
    fn probe(&self) -> FullDiskAccess {
        FullDiskAccess::Unknown
    }
}

/// What a changed check calls, with what the check found.
pub type OnChange = Box<dyn Fn(FullDiskAccess) + Send + Sync>;

/// How long a check stands before reading the status checks again. The clock is the caller's:
/// this type only decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recheck {
    /// The least time, in milliseconds, between the latest check and one a status read makes.
    pub interval_ms: i64,
}

impl Recheck {
    /// The interval `spec/protocol/operations.md` gives `runtime.status`: 5 s. The app reads the
    /// status every 2 s and each time it becomes active, so a grant shows within about 7 s of
    /// the switch while a burst of reads probes at most once in 5 s.
    pub const STATUS: Self = Self { interval_ms: 5_000 };

    /// Whether a check is due at `now_ms` when the latest was made at `checked_at_ms`: always
    /// when none was made, and when the clock reads earlier than the latest, since a clock set
    /// back says nothing about how long the check has stood.
    pub fn due(&self, checked_at_ms: Option<i64>, now_ms: i64) -> bool {
        match checked_at_ms {
            None => true,
            Some(at) => now_ms < at || now_ms.saturating_sub(at) >= self.interval_ms,
        }
    }
}

/// The latest check and when it was made.
#[derive(Debug, Clone, Copy)]
struct Latest {
    found: FullDiskAccess,
    at_ms: Option<i64>,
}

/// The probe, the latest check it made, and what a change calls.
pub struct Access {
    probe: Arc<dyn AccessProbe>,
    clock: Arc<dyn Clock>,
    latest: Mutex<Latest>,
    on_change: OnceLock<OnChange>,
}

impl Access {
    /// No check has run yet, so the latest is `Unknown`. `clock` times each check for
    /// [`Access::recheck`].
    pub fn new(probe: Arc<dyn AccessProbe>, clock: Arc<dyn Clock>) -> Self {
        Self {
            probe,
            clock,
            latest: Mutex::new(Latest {
                found: FullDiskAccess::Unknown,
                at_ms: None,
            }),
            on_change: OnceLock::new(),
        }
    }

    /// Checks now and keeps the result as the latest. A result that differs from the latest
    /// calls what [`Access::on_change`] set, after the latest is updated.
    pub fn check(&self) -> FullDiskAccess {
        let found = self.probe.probe();
        let at_ms = Some(self.clock.now_ms());
        let previous = std::mem::replace(
            &mut *self.latest.lock().unwrap_or_else(PoisonError::into_inner),
            Latest { found, at_ms },
        )
        .found;
        if previous != found
            && let Some(on_change) = self.on_change.get()
        {
            on_change(found);
        }
        found
    }

    /// Sets what a changed check calls; the runtime scans the roots again, so a root in a
    /// protected location follows the grant. Only the first call sets it.
    pub fn on_change(&self, on_change: OnChange) {
        let _ = self.on_change.set(on_change);
    }

    /// The latest check, without making one.
    pub fn latest(&self) -> FullDiskAccess {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .found
    }

    /// Checks again when `recheck` finds the latest check due, any path's check counting, and
    /// otherwise gives the latest. A changed result goes through [`Access::check`], so it calls
    /// what [`Access::on_change`] set exactly as a run's check does.
    pub fn recheck(&self, recheck: Recheck) -> FullDiskAccess {
        let latest = *self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        if recheck.due(latest.at_ms, self.clock.now_ms()) {
            self.check()
        } else {
            latest.found
        }
    }

    /// Hands `on_change` to the probe's watch, and says why it didn't start.
    pub fn watch(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Result<(), String> {
        self.probe.watch(on_change)
    }
}

/// Where preparation may read after a check: everywhere with the grant, and outside every
/// location `protection` holds in force otherwise.
pub fn reach(found: FullDiskAccess, protection: Protection) -> Reach {
    match found {
        FullDiskAccess::Granted => Reach::Everywhere,
        FullDiskAccess::Missing | FullDiskAccess::Unknown => Reach::Unprotected(protection),
    }
}

/// The protected locations in force for one evaluation of a run, a preview or a decision, read
/// from `records`, the chain as `integrity` says its transaction found it, for the login user
/// whose home folder is `home`: the registry's, and each folder `protected_locations.extra`
/// holds in force on the chain, whose default adds none (`spec/environment/baseline.md`,
/// Protected locations). The settings file is never read. A chain in lockdown leaves them
/// unknown, so every placing fails and no path counts as outside one: they never fall back to
/// the registry alone.
pub fn protection(records: &[ChainRecord], integrity: Integrity, home: &Path) -> Protection {
    if integrity.lockdown().is_some() {
        return Protection::unknown(home, "the signed chain can\u{2019}t be verified");
    }
    match in_force(records, PROTECTED_EXTRA, &Context::default()) {
        Some(SettingValue::List(folders)) => Protection::with_added(home, &folders),
        _ => Protection::unknown(
            home,
            "the signed chain holds no list for protected_locations.extra",
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;

    struct Hand(AtomicI64);

    impl Clock for Hand {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn at(ms: i64) -> Arc<Hand> {
        Arc::new(Hand(AtomicI64::new(ms)))
    }

    struct Answers(Mutex<Vec<FullDiskAccess>>);

    impl AccessProbe for Answers {
        fn probe(&self) -> FullDiskAccess {
            self.0
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(FullDiskAccess::Unknown)
        }
    }

    #[test]
    fn the_latest_check_is_kept_and_only_a_grant_reaches_everywhere() {
        let access = Access::new(
            Arc::new(Answers(Mutex::new(vec![
                FullDiskAccess::Missing,
                FullDiskAccess::Granted,
            ]))),
            at(0),
        );
        assert_eq!(access.latest(), FullDiskAccess::Unknown);
        assert_eq!(access.check(), FullDiskAccess::Granted);
        assert_eq!(access.latest(), FullDiskAccess::Granted);
        assert_eq!(access.check(), FullDiskAccess::Missing);
        assert_eq!(access.latest(), FullDiskAccess::Missing);
        assert_eq!(Unchecked.probe(), FullDiskAccess::Unknown);

        let home = Path::new("/Users/someone");
        let builtin = Protection::builtin(home);
        assert_eq!(
            reach(FullDiskAccess::Granted, builtin.clone()),
            Reach::Everywhere
        );
        for found in [FullDiskAccess::Missing, FullDiskAccess::Unknown] {
            assert_eq!(
                reach(found, builtin.clone()),
                Reach::Unprotected(builtin.clone())
            );
        }
    }

    #[test]
    fn a_changed_check_calls_the_hook_and_an_unchanged_one_does_not() {
        let access = Access::new(
            Arc::new(Answers(Mutex::new(vec![
                FullDiskAccess::Granted,
                FullDiskAccess::Missing,
                FullDiskAccess::Missing,
            ]))),
            at(0),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        access.on_change(Box::new(move |found| record.lock().unwrap().push(found)));
        access.check();
        access.check();
        access.check();
        assert_eq!(
            *seen.lock().unwrap(),
            [FullDiskAccess::Missing, FullDiskAccess::Granted]
        );
    }

    #[test]
    fn a_status_check_is_due_once_the_interval_has_passed_or_the_clock_went_back() {
        let recheck = Recheck::STATUS;
        assert_eq!(recheck.interval_ms, 5_000);
        assert!(recheck.due(None, 0), "no check made yet");
        assert!(!recheck.due(Some(1_000), 1_000));
        assert!(!recheck.due(Some(1_000), 5_999));
        assert!(recheck.due(Some(1_000), 6_000));
        assert!(recheck.due(Some(1_000), i64::MAX));
        assert!(recheck.due(Some(1_000), 999), "a clock set back");
        assert!(recheck.due(Some(i64::MAX), i64::MIN));
        assert!(!recheck.due(Some(i64::MIN), i64::MIN));
    }

    #[test]
    fn a_recheck_probes_only_when_due_and_any_check_resets_the_interval() {
        let clock = at(10_000);
        let access = Access::new(
            Arc::new(Answers(Mutex::new(vec![
                FullDiskAccess::Granted,
                FullDiskAccess::Missing,
                FullDiskAccess::Missing,
            ]))),
            Arc::clone(&clock) as _,
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        access.on_change(Box::new(move |found| record.lock().unwrap().push(found)));

        assert_eq!(access.recheck(Recheck::STATUS), FullDiskAccess::Missing);
        clock.0.store(14_999, Ordering::SeqCst);
        assert_eq!(access.recheck(Recheck::STATUS), FullDiskAccess::Missing);
        // A run's check in between restarts the interval.
        assert_eq!(access.check(), FullDiskAccess::Missing);
        clock.0.store(19_998, Ordering::SeqCst);
        assert_eq!(access.recheck(Recheck::STATUS), FullDiskAccess::Missing);
        clock.0.store(19_999, Ordering::SeqCst);
        assert_eq!(access.recheck(Recheck::STATUS), FullDiskAccess::Granted);
        assert_eq!(access.latest(), FullDiskAccess::Granted);
        assert_eq!(
            *seen.lock().unwrap(),
            [FullDiskAccess::Missing, FullDiskAccess::Granted],
            "a recheck's change calls the hook a run's check calls"
        );
    }
}
