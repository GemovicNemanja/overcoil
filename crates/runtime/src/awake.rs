//! Keeping the Mac awake while something runs (`spec/policy/decisions.md`, keeping the Mac
//! awake): the runtime holds a power assertion that keeps the Mac out of idle sleep for as long
//! as a process of a run is running whose `runs.keep_mac_awake`, in force for its command and
//! schedule, is on.
//!
//! [`KeepAwake`] decides when to hold it; a [`PowerAssertions`] behind the platform seam takes
//! it. The binary takes the platform's from [`crate::platform::power_assertions`]; a test
//! substitutes one that records, so no test holds off the Mac's sleep. The assertion holds off
//! idle sleep only: a closed lid, a sleep the person chooses, or a low battery still sleeps the
//! Mac, and a flow's deadline keeps counting through that sleep.

use std::sync::{Arc, Mutex, PoisonError};

use overcoil_protocol::ops::KeepAwakeStatus;

/// A held assertion. Dropping it releases the assertion.
pub type Held = Box<dyn Send>;

/// Takes the power assertion that holds off idle system sleep.
pub trait PowerAssertions: Send + Sync {
    /// Takes one assertion; dropping what it returns releases it. An error says why none was
    /// taken.
    fn prevent_idle_sleep(&self) -> Result<Held, String>;
}

/// The power assertions of a platform without them, and of a runtime that may not hold one: it
/// takes none.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unavailable;

impl PowerAssertions for Unavailable {
    fn prevent_idle_sleep(&self) -> Result<Held, String> {
        Err("this platform has no power assertions".to_owned())
    }
}

/// What decides whether the assertion is held, and the assertion while it is.
struct Standing {
    /// The person's setting at the top level, which `runtime.status` reports.
    on: bool,
    /// Whether a run past its dispatch boundary that has not ended is one whose setting in
    /// force keeps the Mac awake.
    runs: bool,
    /// The runtime drains or stops, so it holds nothing for the rest of its life.
    ended: bool,
    assertion: Option<Held>,
    /// Why the last attempt to take the assertion failed, while it is wanted and not held.
    refused: Option<String>,
}

/// The person's setting and the assertion it holds. Each change settles the assertion at once:
/// it is taken while a run whose setting keeps the Mac awake is held and the runtime neither
/// drains nor stops, and released as soon as either stops being so.
pub struct KeepAwake {
    power: Arc<dyn PowerAssertions>,
    standing: Mutex<Standing>,
    /// Where an assertion that can't be taken is logged.
    log: crate::runtime_log::RuntimeLog,
}

impl KeepAwake {
    /// The setting as the store holds it, with no run held yet.
    pub fn new(power: Arc<dyn PowerAssertions>, on: bool) -> Self {
        Self {
            power,
            standing: Mutex::new(Standing {
                on,
                runs: false,
                ended: false,
                assertion: None,
                refused: None,
            }),
            log: crate::runtime_log::RuntimeLog::disabled(),
        }
    }

    /// Logs to `log` an assertion that can't be taken, once per reason as standard error says it.
    #[must_use]
    pub fn logging(mut self, log: crate::runtime_log::RuntimeLog) -> Self {
        self.log = log;
        self
    }

    /// The top-level setting, and whether a run past its dispatch boundary that has not ended
    /// keeps the Mac awake by its setting in force, both read with the store held after the change
    /// that may have moved them. They change together, so no status reports the setting without
    /// what it holds.
    pub fn settle(&self, on: bool, runs: bool) {
        self.change(|standing| {
            standing.on = on;
            standing.runs = runs;
        });
    }

    /// The runtime drains or stops: the assertion is released and never taken again.
    pub fn end(&self) {
        self.change(|standing| standing.ended = true);
    }

    /// Takes the assertion again as the setting and the runs say, after a drain that
    /// `decision.undrain` ended.
    pub fn resume(&self) {
        self.change(|standing| standing.ended = false);
    }

    /// Where the setting and the assertion stand, as `runtime.status` reports them.
    pub fn status(&self) -> KeepAwakeStatus {
        let standing = self.standing.lock().unwrap_or_else(PoisonError::into_inner);
        KeepAwakeStatus {
            on: standing.on,
            holding: standing.assertion.is_some(),
        }
    }

    /// Why the assertion could not be taken, while it is wanted and not held.
    pub fn refused(&self) -> Option<String> {
        self.standing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .refused
            .clone()
    }

    fn change(&self, apply: impl FnOnce(&mut Standing)) {
        let mut standing = self.standing.lock().unwrap_or_else(PoisonError::into_inner);
        apply(&mut standing);
        let wanted = standing.runs && !standing.ended;
        if !wanted {
            // Dropping the assertion releases it.
            standing.assertion = None;
            standing.refused = None;
            return;
        }
        if standing.assertion.is_some() {
            return;
        }
        match self.power.prevent_idle_sleep() {
            Ok(held) => {
                standing.assertion = Some(held);
                standing.refused = None;
            }
            Err(reason) => {
                // Said once per reason; the next change tries again.
                if standing.refused.as_deref() != Some(reason.as_str()) {
                    eprintln!("overcoil-runtime: could not keep the Mac awake: {reason}");
                    self.log.failed(crate::runtime_log::Failure::KeepAwake);
                }
                standing.refused = Some(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Takes an assertion unless told to refuse, and counts what it holds.
    #[derive(Default)]
    struct Counting {
        refuse: AtomicBool,
        taken: AtomicUsize,
        held: Arc<AtomicUsize>,
    }

    struct Token(Arc<AtomicUsize>);

    impl Drop for Token {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl PowerAssertions for Arc<Counting> {
        fn prevent_idle_sleep(&self) -> Result<Held, String> {
            if self.refuse.load(Ordering::SeqCst) {
                return Err("refused".to_owned());
            }
            self.taken.fetch_add(1, Ordering::SeqCst);
            self.held.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Token(Arc::clone(&self.held))))
        }
    }

    #[test]
    fn a_refusal_holds_nothing_and_the_next_change_tries_again() {
        let power = Arc::new(Counting::default());
        power.refuse.store(true, Ordering::SeqCst);
        let keep = KeepAwake::new(Arc::new(Arc::clone(&power)), true);
        keep.settle(true, true);
        assert!(!keep.status().holding);
        assert_eq!(keep.refused().as_deref(), Some("refused"));
        power.refuse.store(false, Ordering::SeqCst);
        keep.settle(true, true);
        assert!(keep.status().holding);
        assert_eq!(keep.refused(), None);
        assert_eq!(power.held.load(Ordering::SeqCst), 1);
    }

    /// The top-level setting is what `runtime.status` reports; a run whose own setting keeps
    /// the Mac awake holds it whatever the top level says.
    #[test]
    fn a_run_that_keeps_awake_holds_with_the_top_level_off() {
        let power = Arc::new(Counting::default());
        let keep = KeepAwake::new(Arc::new(Arc::clone(&power)), false);
        keep.settle(false, true);
        assert_eq!(
            keep.status(),
            KeepAwakeStatus {
                on: false,
                holding: true
            }
        );
        keep.settle(false, false);
        assert_eq!(power.held.load(Ordering::SeqCst), 0);
    }

    /// The setting and what it holds change in one step: a status read at any moment never says
    /// that it is on, with a run it keeps the Mac awake for, and that nothing is held.
    #[test]
    fn a_status_never_reports_the_setting_without_what_it_holds() {
        let power = Arc::new(Counting::default());
        let keep = Arc::new(KeepAwake::new(Arc::new(power), false));
        let reading = Arc::clone(&keep);
        let reader = std::thread::spawn(move || {
            (0..20_000).all(|_| {
                let status = reading.status();
                status.on == status.holding
            })
        });
        for turn in 0..20_000 {
            let on = turn % 2 == 0;
            keep.settle(on, on);
        }
        assert!(reader.join().unwrap());
    }

    #[test]
    fn once_ended_nothing_is_held_again() {
        let power = Arc::new(Counting::default());
        let keep = KeepAwake::new(Arc::new(Arc::clone(&power)), true);
        keep.settle(true, true);
        assert_eq!(power.held.load(Ordering::SeqCst), 1);
        keep.end();
        assert_eq!(power.held.load(Ordering::SeqCst), 0);
        keep.settle(true, true);
        assert_eq!(power.held.load(Ordering::SeqCst), 0);
        assert_eq!(power.taken.load(Ordering::SeqCst), 1);
        assert_eq!(
            keep.status(),
            KeepAwakeStatus {
                on: true,
                holding: false
            }
        );
    }

    /// Refuses every assertion with the reason it holds.
    struct Refusing(Mutex<String>);

    impl PowerAssertions for Refusing {
        fn prevent_idle_sleep(&self) -> Result<Held, String> {
            Err(self.0.lock().unwrap().clone())
        }
    }

    struct Fixed;

    impl crate::clock::Clock for Fixed {
        fn now_ms(&self) -> i64 {
            0
        }
    }

    /// A refusal is logged as `keep_awake_failed` once per reason, as standard error says it,
    /// and its reason, which is the platform's free text, never reaches the log.
    #[test]
    fn a_refusal_is_logged_once_per_reason_without_its_text() {
        let dir =
            std::env::temp_dir().join(format!("overcoil-awake-log-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = crate::runtime_log::RuntimeLog::open(dir.join("logs"), Arc::new(Fixed));
        let power = Arc::new(Refusing(Mutex::new(
            "/Users/someone/fake-secret-awake-71c2".to_owned(),
        )));
        let keep = KeepAwake::new(Arc::clone(&power) as Arc<dyn PowerAssertions>, true)
            .logging(log.clone());
        keep.settle(true, true);
        keep.settle(true, true);
        *power.0.lock().unwrap() = "another reason".to_owned();
        keep.settle(true, true);
        let read = log.read(&overcoil_protocol::ops::LogReadParams::default());
        let events: Vec<_> = read.entries.iter().map(|entry| entry.event).collect();
        assert_eq!(
            events,
            [overcoil_protocol::ops::LogEvent::KeepAwakeFailed; 2],
            "once per reason"
        );
        let text = std::fs::read_to_string(dir.join("logs").join("runtime.log")).unwrap();
        assert!(!text.contains("fake-secret"), "{text}");
        assert!(!text.contains("someone"), "{text}");
        assert!(!text.contains("another reason"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
