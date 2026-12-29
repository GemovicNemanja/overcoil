//! The decisions that wait between two actions: for the person's Touch ID, or, once Touch ID
//! answered a secret's save, for the shell to hand over the field's value.
//!
//! Each Touch ID ask carries a token the shell echoes with the answer, so an answer reaches only
//! the decision that asked for it, and one that comes after its decision stopped waiting is
//! dropped. A wait that outlasts anything that could still end it ends with a sentence on its
//! page and a line in the log. A core recovered after a panic ends every wait and reads
//! everything again.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use super::model::{AgentStage, WindowKind};
use super::state::{
    AgentHost, AppWindow, ApprovalStage, Effect, FailureCause, FolderStage, RecoveryStage,
};
use super::{ActionError, AppCore, ApprovalChannel, ProtocolClient, strings};

/// A decision that can wait between actions, and the one a Touch ID ask was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PresenceAsker {
    /// The decision window's page.
    Decision,
    /// A window's button: the Secrets, Commands or Connections window.
    Window,
    /// The recovery from lockdown.
    Recovery,
    /// Approving unchanged commands again.
    Reapproval,
    /// An agent host's connection, from its card.
    Agent(AgentHost),
    /// Setup's folder.
    Setup,
    /// The Schedules window's Pause or Pause all, one schedule at a time.
    Pause,
}

/// What a decision waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    /// The Touch ID dialog is up.
    Presence,
    /// The decision is on its way. Sending runs within one action, so between actions this is
    /// only a secret's save waiting for the shell to hand over the field's value.
    Sending,
}

/// How long the presence dialog stays open at most: the macOS adapter closes it after
/// `DIALOG_TIMEOUT`.
#[cfg(target_os = "macos")]
const DIALOG_TIMEOUT: Duration = overcoil_platform_macos::presence::DIALOG_TIMEOUT;
/// No dialog opens on another platform; the bound is the macOS adapter's, so the tests on every
/// platform see one limit.
#[cfg(not(target_os = "macos"))]
const DIALOG_TIMEOUT: Duration = Duration::from_secs(110);

/// What is added to each bound for the answer to come back through the shell.
const MARGIN: Duration = Duration::from_secs(30);

/// How long a decision waits for Touch ID before the core stops waiting, in milliseconds: the
/// dialog closes itself after its timeout, its fallback to the password within the same bound,
/// and the margin.
pub const PRESENCE_WAIT_LIMIT_MS: i64 = millis(DIALOG_TIMEOUT.as_secs() + MARGIN.as_secs());

/// How long a decision may stay on its way between actions, in milliseconds: the shell hands a
/// field's value over at once, and the approval channel waits `RESPONSE_TIMEOUT` for the
/// runtime's answer, so that, and the margin.
pub const SENDING_WAIT_LIMIT_MS: i64 =
    millis(crate::approval::RESPONSE_TIMEOUT.as_secs() + MARGIN.as_secs());

const fn millis(seconds: u64) -> i64 {
    // Both bounds are minutes long, far inside an i64 of milliseconds.
    (seconds * 1000) as i64
}

impl Wait {
    fn limit_ms(self) -> i64 {
        match self {
            Self::Presence => PRESENCE_WAIT_LIMIT_MS,
            Self::Sending => SENDING_WAIT_LIMIT_MS,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Presence => "Touch ID",
            Self::Sending => "sending",
        }
    }
}

/// What the core keeps of the decisions that wait: the Touch ID asks still unanswered, each with
/// its token and the window that asked; when each wait began; and the log lines for the next
/// snapshot.
#[derive(Debug, Default)]
pub(super) struct Waits {
    /// The asks made so far, the last one's token.
    asks_made: u64,
    /// Each ask not yet answered, by token, with the window whose press made it. A decision
    /// holds at most one.
    asks: Vec<(u64, PresenceAsker, AppWindow)>,
    /// Each decision that waits, what it waits for and the instant it began.
    since: Vec<(PresenceAsker, Wait, i64)>,
    /// Lines for the log, which the next snapshot carries as `Effect::Log`.
    pub(super) logs: Vec<String>,
    /// Whether the next action reads everything first, after a recovery.
    pub(super) refresh_due: bool,
}

/// Locks `mutex`. When a panic on another thread poisoned it, the poison is cleared and
/// `recover` mends what the panic may have left half done, once.
pub(crate) fn lock_recovering<T>(
    mutex: &Mutex<T>,
    recover: impl FnOnce(&mut T),
) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            let mut guard = poisoned.into_inner();
            mutex.clear_poison();
            recover(&mut guard);
            guard
        }
    }
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Asks the shell for the person's presence for `asker`'s decision, under a new token the
    /// answer must carry back, with a dialog that closes after `seconds`, which
    /// `presence::dialog_seconds` gives from the challenge just issued. An earlier ask of the same
    /// decision is forgotten, so an answer to its dialog that still comes is dropped.
    pub(super) fn ask_presence(&mut self, asker: PresenceAsker, reason: String, seconds: u64) {
        let window = self.asking_window(asker);
        let waits = &mut self.waits;
        waits.asks_made += 1;
        let token = waits.asks_made;
        waits.asks.retain(|(_, held, _)| *held != asker);
        waits.asks.push((token, asker, window));
        self.model.effects.push(Effect::AuthenticatePresence {
            reason,
            token,
            seconds,
            password: self.model.presence.allow_password,
        });
    }

    /// The window whose press asks for `asker`'s Touch ID: the decision window for its pages,
    /// the lockdown recovery and approving commands again among them; the window a button was
    /// pressed in; setup for its folder and an agent host's card on its connect step; and the
    /// Schedules window for its pauses, which wait in their own stage, not the window's, and
    /// start only from its Pause and Pause all, the stop question's answer included.
    fn asking_window(&self, asker: PresenceAsker) -> AppWindow {
        match asker {
            PresenceAsker::Decision | PresenceAsker::Recovery | PresenceAsker::Reapproval => {
                AppWindow::Decisions
            }
            PresenceAsker::Window => match self.model.windows.at {
                WindowKind::Result => AppWindow::Result,
                WindowKind::Secrets => AppWindow::Secrets,
                WindowKind::Schedules => AppWindow::Schedules,
                WindowKind::Commands => AppWindow::Commands,
                WindowKind::Connections => AppWindow::Connections,
            },
            PresenceAsker::Agent(_) | PresenceAsker::Setup => AppWindow::Setup,
            PresenceAsker::Pause => AppWindow::Schedules,
        }
    }

    /// The decision the answer carrying `token` belongs to, while it still waits for Touch ID.
    /// The token is spent either way, so a second answer with it finds nothing. An answer that
    /// reaches its decision names the window whose press asked for it as the one the action asks
    /// for, so that window comes forward again with the keyboard the dialog took.
    pub(super) fn answered(&mut self, token: u64) -> Option<PresenceAsker> {
        let at = self
            .waits
            .asks
            .iter()
            .position(|(held, _, _)| *held == token);
        let Some(at) = at else {
            self.waits.logs.push(format!(
                "dropped a Touch ID answer: no decision holds ask {token}"
            ));
            return None;
        };
        let (_, asker, window) = self.waits.asks.remove(at);
        if self.asks_presence(asker) {
            self.asked = Some(window);
            Some(asker)
        } else {
            self.waits.logs.push(format!(
                "dropped a Touch ID answer: {asker:?} no longer waits for ask {token}"
            ));
            None
        }
    }

    /// Whether any decision waits for the presence dialog's answer.
    pub(super) fn presence_waiting(&self) -> bool {
        self.waits
            .asks
            .iter()
            .any(|(_, asker, _)| self.asks_presence(*asker))
    }

    /// Whether `asker`'s decision waits for the dialog's answer, with the challenge it will
    /// answer.
    fn asks_presence(&self, asker: PresenceAsker) -> bool {
        match asker {
            PresenceAsker::Decision => self.decision_asks_presence(),
            PresenceAsker::Window => self.window_asks_presence(),
            PresenceAsker::Recovery => self.model.recovery.as_ref().is_some_and(|recovery| {
                recovery.challenge.is_some() && recovery.stage == RecoveryStage::Authenticating
            }),
            PresenceAsker::Reapproval => self.model.reapproval.as_ref().is_some_and(|reapproval| {
                reapproval.challenge.is_some() && reapproval.stage == ApprovalStage::Authenticating
            }),
            PresenceAsker::Agent(host) => self.agent_asks_presence(host),
            PresenceAsker::Setup => self.setup_asks_presence(),
            PresenceAsker::Pause => self.pause_asks_presence(),
        }
    }

    /// Ends the wait of `asker`'s decision without sending anything: the challenge and any
    /// assertion are dropped, and the decision returns to its choices, with `failure` as its
    /// sentence when there is one.
    pub(super) fn end_wait(
        &mut self,
        asker: PresenceAsker,
        failure: Option<&str>,
    ) -> Result<(), ActionError> {
        match asker {
            PresenceAsker::Decision => self.end_decision_presence(failure)?,
            PresenceAsker::Window => self.end_window_presence(failure)?,
            PresenceAsker::Recovery => {
                let recovery = self.recovery_mut()?;
                recovery.challenge = None;
                recovery.stage = match failure {
                    Some(message) => RecoveryStage::Failed {
                        cause: FailureCause::PresenceFailed,
                        message: message.to_owned(),
                    },
                    None => RecoveryStage::Choosing,
                };
            }
            PresenceAsker::Reapproval => {
                let reapproval = self.reapproval_mut()?;
                reapproval.challenge = None;
                reapproval.step.clear();
                reapproval.stage = match failure {
                    Some(message) => ApprovalStage::Failed {
                        cause: FailureCause::PresenceFailed,
                        message: message.to_owned(),
                    },
                    None => ApprovalStage::Deciding,
                };
            }
            PresenceAsker::Agent(host) => self.end_agent_presence(host, failure),
            PresenceAsker::Setup => self.end_setup_presence(failure)?,
            PresenceAsker::Pause => self.end_pause_presence(failure),
        }
        Ok(())
    }

    /// Every decision that waits now, with what it waits for.
    fn waiting(&self) -> Vec<(PresenceAsker, Wait)> {
        let approval = |stage: &ApprovalStage| match stage {
            ApprovalStage::Authenticating => Some(Wait::Presence),
            ApprovalStage::Sending => Some(Wait::Sending),
            ApprovalStage::Deciding | ApprovalStage::Failed { .. } => None,
        };
        let model = &self.model;
        let mut waiting = Vec::new();
        let mut add = |asker, wait: Option<Wait>| {
            if let Some(wait) = wait {
                waiting.push((asker, wait));
            }
        };
        add(PresenceAsker::Decision, approval(&model.decision.stage));
        add(PresenceAsker::Window, approval(&model.windows.stage));
        if let Some(recovery) = &model.recovery {
            add(
                PresenceAsker::Recovery,
                match recovery.stage {
                    RecoveryStage::Authenticating => Some(Wait::Presence),
                    RecoveryStage::Sending => Some(Wait::Sending),
                    RecoveryStage::Choosing | RecoveryStage::Failed { .. } => None,
                },
            );
        }
        if let Some(reapproval) = &model.reapproval {
            add(PresenceAsker::Reapproval, approval(&reapproval.stage));
        }
        for connect in &model.agent_connects {
            add(
                PresenceAsker::Agent(connect.host),
                match connect.stage {
                    AgentStage::Authenticating => Some(Wait::Presence),
                    AgentStage::Sending => Some(Wait::Sending),
                    _ => None,
                },
            );
        }
        if let Some(setup) = &model.setup {
            add(
                PresenceAsker::Setup,
                (setup.stage == FolderStage::Authenticating).then_some(Wait::Presence),
            );
        }
        if let Some(pausing) = &model.pausing {
            add(PresenceAsker::Pause, approval(&pausing.stage));
        }
        waiting
    }

    /// Notes when each decision that waits began its wait, at `now`, the instant the snapshot is
    /// derived at; one that no longer waits is forgotten.
    pub(super) fn note_waits(&mut self, now: i64) {
        let waiting = self.waiting();
        let since = &mut self.waits.since;
        since.retain(|(asker, wait, _)| waiting.contains(&(*asker, *wait)));
        for (asker, wait) in waiting {
            if !since
                .iter()
                .any(|(held, held_wait, _)| (*held, *held_wait) == (asker, wait))
            {
                since.push((asker, wait, now));
            }
        }
    }

    /// Ends every wait that has lasted longer than anything that could still end it, as of
    /// `now`: the decision shows `strings::WAIT_ENDED`, nothing is sent, any answer still to come
    /// is dropped, and the log says which wait ended.
    pub(super) fn end_overdue_waits(&mut self, now: i64) {
        let overdue: Vec<_> = self
            .waits
            .since
            .iter()
            .filter(|(_, wait, began)| now.saturating_sub(*began) > wait.limit_ms())
            .copied()
            .collect();
        for (asker, wait, began) in overdue {
            self.waits.since.retain(|(held, ..)| *held != asker);
            self.waits.asks.retain(|(_, held, _)| *held != asker);
            let ended = self.end_wait(asker, Some(strings::WAIT_ENDED));
            self.waits.logs.push(format!(
                "stopped waiting: {asker:?} waited {} s for {}{}",
                now.saturating_sub(began) / 1000,
                wait.word(),
                match ended {
                    Ok(()) => String::new(),
                    Err(error) => format!(" and could not be ended: {error}"),
                }
            ));
        }
    }

    /// Mends the core after a panic poisoned the lock it is held behind: whatever was under way
    /// may have stopped halfway, so every decision that waits ends with
    /// `strings::WAIT_INTERRUPTED`, no Touch ID answer given before is taken, and the next
    /// action reads everything again before it is performed.
    pub fn recover(&mut self) {
        for (asker, _) in self.waiting() {
            // A decision whose model the panic left without what its wait needs has nothing more
            // to end.
            let _ = self.end_wait(asker, Some(strings::WAIT_INTERRUPTED));
        }
        self.waits.asks.clear();
        self.waits.since.clear();
        self.waits.refresh_due = true;
        // A Run pressed and not answered can be pressed again.
        self.model.windows.starting.clear();
        self.rederive();
        // After the derivation, so the next action's snapshot, the one the shell reads next,
        // carries the line.
        self.waits.logs.push(
            "recovered after a panic: every wait ended, and everything is read again".to_owned(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lock a panic poisoned is mended once, by the first lock after it, and is then an
    /// ordinary lock again; an unpoisoned lock is taken as it is.
    #[test]
    fn a_poisoned_lock_is_mended_once() {
        let mutex = Mutex::new(Vec::<&str>::new());
        lock_recovering(&mutex, |held| held.push("mended")).push("first");
        let poisoner = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _held = mutex.lock();
                    panic!("a panic while the lock is held");
                })
                .join()
        });
        assert!(poisoner.is_err());
        assert!(mutex.is_poisoned());
        lock_recovering(&mutex, |held| held.push("mended")).push("second");
        assert!(!mutex.is_poisoned());
        lock_recovering(&mutex, |held| held.push("mended")).push("third");
        assert_eq!(
            *lock_recovering(&mutex, |_| {}),
            ["first", "mended", "second", "third"]
        );
    }
}
