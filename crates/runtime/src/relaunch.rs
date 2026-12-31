//! Relaunching the runtime helper once macOS's notification service no longer knows it
//! (`spec/protocol/transport.md`, relaunching; decision 0072).
//!
//! The service can restart while the helper runs, as after a crash. The helper's process is then
//! a stranger to it for the rest of its life: its settings read as never asked, a request for the
//! permission is answered with an error and no prompt, and nothing it posts shows. The framework
//! offers no way to connect again, and a new process does. So the runtime stops as for any stop,
//! once nothing it holds would be lost, and its process ends with [`EXIT_CODE`], after which
//! launchd starts the helper again (decision 0004).
//!
//! [`Losses`] judges from what the settings read whether they were lost, and [`attempt`] whether
//! the runtime may stop now. A loss needs a process that read `authorized` before, or a request
//! of the person's that was refused, so the process launchd starts next doesn't repeat it.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use overcoil_store::open::Store;
use tokio::sync::{Notify, watch};

use crate::clock::Clock;
use crate::notifications::NotificationState;
use crate::runtime_log::Event;
use crate::server::Shared;

/// The status a runtime that relaunches ends with: any status but 0 has launchd start the helper
/// again, and this one, `EX_TEMPFAIL` of `sysexits.h`, is no other end's.
pub const EXIT_CODE: u8 = 75;

/// How long a schedule must be from its next due instant for the runtime to stop: launchd starts
/// the helper again within about 10 seconds.
pub const CLEAR_OF_SCHEDULES_MS: i64 = 60_000;

/// How a runtime that launchd started relaunches; a runtime without one never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// How often a runtime that waits to stop looks again whether it may.
    pub every: Duration,
    /// How long the process must have run. It bounds how often a service that keeps restarting
    /// relaunches the helper, and tells the process a relaunch started from one that lost the
    /// service: a request refused before it is kept as refused.
    pub settled_after: Duration,
}

impl Setup {
    /// The binary's: a look every 5 seconds, after 10 minutes.
    pub const HELPER: Self = Self {
        every: Duration::from_secs(5),
        settled_after: Duration::from_secs(600),
    };
}

/// What this process learned from the settings' reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Losses {
    /// Whether a read said `authorized`.
    was_authorized: bool,
    /// Whether the first refused request came once the process had settled; none while no
    /// request was refused since the settings last read answered.
    refused_settled: Option<bool>,
}

impl Losses {
    /// Takes a read of the settings in a process that has run for `age`.
    pub fn read(&mut self, state: NotificationState, age: Duration, setup: Setup) {
        match state {
            NotificationState::Authorized => {
                self.was_authorized = true;
                self.refused_settled = None;
            }
            NotificationState::Off => self.refused_settled = None,
            NotificationState::Refused => {
                self.refused_settled
                    .get_or_insert(age >= setup.settled_after);
            }
            NotificationState::NotAsked
            | NotificationState::Asking
            | NotificationState::Unavailable => {}
        }
    }

    /// Whether settings that read `state` now were lost, so a new process may read them again.
    pub fn lost(self, state: NotificationState) -> bool {
        match state {
            NotificationState::NotAsked => self.was_authorized,
            NotificationState::Refused => self.was_authorized || self.refused_settled == Some(true),
            _ => false,
        }
    }
}

/// Why the runtime doesn't stop now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// This runtime never relaunches.
    Never,
    /// The settings were not lost.
    NotLost,
    /// The process hasn't run long enough.
    Unsettled,
    /// The runtime starts, drains or stops, or is in lockdown.
    Phase,
    /// A run runs, serves or is queued, or a process or a verification of one isn't done.
    Runs,
    /// A run waits for the person's confirmation.
    Confirmation,
    /// A Touch ID challenge can still be answered.
    Challenge,
    /// A value typed into the command line waits for the person.
    TypedSecret,
    /// An updater check is under way or asked for.
    UpdateCheck,
    /// A managed write is under way.
    Write,
    /// A schedule is due within [`CLEAR_OF_SCHEDULES_MS`].
    Schedule,
    /// The store couldn't say.
    Unreadable,
}

/// The runtime's side of a relaunch.
#[derive(Debug)]
pub struct Relaunch {
    setup: Option<Setup>,
    /// The process's start, on the clock that counts time asleep.
    started_ms: i64,
    losses: Mutex<Losses>,
    /// Wakes the loop once a read may have shown a loss.
    look: Notify,
    /// Wakes whoever serves the runtime once it began to stop for a relaunch.
    begun: Notify,
}

impl Relaunch {
    pub fn new(setup: Option<Setup>, started_ms: i64) -> Self {
        Self {
            setup,
            started_ms,
            losses: Mutex::new(Losses::default()),
            look: Notify::new(),
            begun: Notify::new(),
        }
    }

    fn losses(&self) -> std::sync::MutexGuard<'_, Losses> {
        self.losses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How long the process has run.
    fn age(&self, clock: &dyn Clock) -> Duration {
        let ran = clock
            .readings()
            .continuous_ms
            .saturating_sub(self.started_ms);
        Duration::from_millis(u64::try_from(ran).unwrap_or(0))
    }

    /// Takes a read of the settings, made at `clock`'s instant.
    pub fn read(&self, state: NotificationState, clock: &dyn Clock) {
        let Some(setup) = self.setup else { return };
        let age = self.age(clock);
        let lost = {
            let mut losses = self.losses();
            losses.read(state, age, setup);
            losses.lost(state)
        };
        if lost {
            self.look.notify_one();
        }
    }

    /// Waits until the runtime began to stop for a relaunch.
    pub async fn begun(&self) {
        self.begun.notified().await;
    }
}

/// Looks whether the runtime may stop each time a read shows a loss, and then every
/// [`Setup::every`] while the loss stands, until `stop`.
pub async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let Some(setup) = shared.relaunch.setup else {
        return;
    };
    let mut waiting = false;
    while !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => return,
            () = shared.relaunch.look.notified() => {}
            () = tokio::time::sleep(setup.every), if waiting => {}
        }
        match attempt(&shared).await {
            Ok(()) => return,
            Err(held) => waiting = !matches!(held, Held::Never | Held::NotLost),
        }
    }
}

/// Begins the stop for a relaunch when the settings were lost and nothing would be lost with the
/// process, all judged in the one hold on the store in which the stop begins, so no run is
/// dispatched and no decision is made after it was judged.
pub async fn attempt(shared: &Arc<Shared>) -> Result<(), Held> {
    let setup = shared.relaunch.setup.ok_or(Held::Never)?;
    may_look(shared, setup)?;
    // A managed write holds this for its whole length, its file and its commit.
    let _writer = shared.writer.try_lock().map_err(|_| Held::Write)?;
    let held = Arc::clone(shared);
    shared
        .with_store(move |store| {
            may_look(&held, setup)?;
            idle(&held, store)?;
            // The stop's own first steps, in its order: `Server::stop` finds them made.
            held.shutting_down.store(true, Ordering::SeqCst);
            held.shutdown.send_replace(true);
            Ok(())
        })
        .await
        .map_err(|_| Held::Unreadable)??;
    shared.log.record(&Event::NotificationServiceLost);
    shared.relaunch.begun.notify_one();
    Ok(())
}

/// What needs no read of the store: a loss that stands, in a process that has settled, while the
/// runtime serves.
fn may_look(shared: &Shared, setup: Setup) -> Result<(), Held> {
    let relaunch = &shared.relaunch;
    if !relaunch.losses().lost(shared.notification_state()) {
        return Err(Held::NotLost);
    }
    if relaunch.age(shared.clock.as_ref()) < setup.settled_after {
        return Err(Held::Unsettled);
    }
    if shared.is_starting()
        || shared.is_draining()
        || shared.shutting_down.load(Ordering::SeqCst)
        || shared.lockdown().is_some()
    {
        return Err(Held::Phase);
    }
    if shared.updater.is_checking() {
        return Err(Held::UpdateCheck);
    }
    Ok(())
}

/// Whether nothing the store or this memory holds would be lost with the process.
fn idle(shared: &Shared, store: &Store) -> Result<(), Held> {
    let now = shared.now_ms();
    let unreadable = |_| Held::Unreadable;
    let (running, queued) = store.run_counts().map_err(unreadable)?;
    let serving = store.serving_count().map_err(unreadable)?;
    let ending = !shared
        .stops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty();
    if running > 0 || queued > 0 || serving > 0 || ending || shared.verifications.any() {
        return Err(Held::Runs);
    }
    if store.awaiting_confirmation_count().map_err(unreadable)? > 0 {
        return Err(Held::Confirmation);
    }
    if store.challenge_open(now).map_err(unreadable)? {
        return Err(Held::Challenge);
    }
    if shared.typed_secrets.count() > 0 {
        return Err(Held::TypedSecret);
    }
    let rows = store.schedules().map_err(unreadable)?;
    if crate::scheduler::any_due(&rows, now.saturating_add(CLEAR_OF_SCHEDULES_MS)) {
        return Err(Held::Schedule);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use NotificationState::{Asking, Authorized, NotAsked, Off, Refused, Unavailable};

    const YOUNG: Duration = Duration::from_secs(599);
    const SETTLED: Duration = Duration::from_secs(600);

    /// Whether the last of `reads`, each at its age, is a loss.
    fn lost(reads: &[(NotificationState, Duration)]) -> bool {
        let mut losses = Losses::default();
        for (state, age) in reads {
            losses.read(*state, *age, Setup::HELPER);
        }
        losses.lost(reads.last().unwrap().0)
    }

    #[test]
    fn an_authorization_that_reads_unanswered_is_lost_only_where_it_was_read() {
        assert!(lost(&[(Authorized, YOUNG), (NotAsked, YOUNG)]));
        assert!(lost(&[
            (Authorized, YOUNG),
            (NotAsked, YOUNG),
            (Refused, YOUNG)
        ]));
        // The next process reads a permission that was really reset as never asked, and that is
        // no loss there, however long it runs.
        assert!(!lost(&[(NotAsked, YOUNG), (NotAsked, SETTLED)]));
        // Nothing else is a loss: the person's own switch, a prompt that is up, a read that
        // answers again.
        for state in [Off, Asking, Authorized, Unavailable] {
            assert!(!lost(&[(Authorized, YOUNG), (state, SETTLED)]), "{state:?}");
        }
    }

    #[test]
    fn a_refused_request_is_lost_once_and_never_in_the_process_after_it() {
        assert!(lost(&[(NotAsked, YOUNG), (Refused, SETTLED)]));
        // A process that hasn't settled keeps its refusal, whatever is pressed later.
        let kept = [(NotAsked, YOUNG), (Refused, YOUNG)];
        assert!(!lost(&kept));
        let pressed_again = [kept[0], kept[1], (Asking, SETTLED), (Refused, SETTLED)];
        assert!(!lost(&pressed_again));
        // Settings that read answered end it, so a later refusal is judged anew.
        let answered = [kept[0], kept[1], (Off, SETTLED), (Refused, SETTLED)];
        assert!(lost(&answered));
    }
}
