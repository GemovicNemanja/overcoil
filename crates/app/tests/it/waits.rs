//! The decisions that wait between actions: each Touch ID answer goes only to the decision whose
//! ask its token names, a save whose field never hands over its value ends rather than waits,
//! a wait that outlasts the Touch ID dialog ends with a sentence, and a core recovered after a
//! panic ends every wait and reads everything again.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::support;

use overcoil_app::core::{
    Action, ActionError, AppWindow, ApprovalStage, Clock, Decision, Effect, PRESENCE_WAIT_LIMIT_MS,
    SENDING_WAIT_LIMIT_MS, SecretInput, WindowAction, strings,
};
use overcoil_protocol::ops::OperationName;
use support::Core;

use crate::decision_window::helpers::{page_of, presence, proposed};
use crate::windows::helpers::world;

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// Whether the last action asked the shell for Touch ID.
    pub fn asks_touch_id(app: &Core) -> bool {
        support::ask(app) != 0
    }

    /// The Connections window's Allow for the agent host, pressed.
    pub fn press_allow(app: &mut Core) {
        app.dispatch(Action::from(WindowAction::OpenConnectionsWindow))
            .unwrap();
        let allow = crate::windows::helpers::connection(app, "Codex").grants[0].clone();
        app.dispatch(allow.button.action).unwrap();
    }

    /// The Secrets window's Replace for a saved slot, saved with Touch ID: the core then waits for
    /// the field's value.
    pub fn replace_with_touch_id(app: &mut Core) {
        app.dispatch(Action::from(WindowAction::OpenSecretsWindow))
            .unwrap();
        app.dispatch(Action::from(WindowAction::SecretsReplace {
            name: "slack_token".to_owned(),
        }))
        .unwrap();
        app.dispatch(Action::from(WindowAction::SecretsSave))
            .unwrap();
        let token = support::ask(app);
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token,
        })
        .unwrap();
        // The window asks the shell for the field's value, and comes forward again from the
        // dialog.
        assert_eq!(
            app.state().effects,
            [
                Effect::SendSecretValue,
                Effect::RaiseWindow {
                    window: AppWindow::Secrets
                }
            ]
        );
    }

    /// A clock a test moves by hand, starting at [`support::NOW`].
    pub fn hand_clock() -> (Clock, Arc<AtomicI64>) {
        let start = overcoil_protocol::time::parse_time(support::NOW).unwrap();
        let now = Arc::new(AtomicI64::new(start));
        let read = Arc::clone(&now);
        (Clock::new(move || read.load(Ordering::SeqCst)), now)
    }

    pub fn logged(app: &Core) -> Vec<String> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Log { line } => Some(line.clone()),
                _ => None,
            })
            .collect()
    }
}

use helpers::*;

// Tokens.

/// With a page's dialog and a window's dialog both up, each answer goes to the decision whose
/// ask it carries, whichever asked first.
#[test]
fn an_answer_goes_to_the_decision_whose_ask_it_carries() {
    let world = world();
    proposed(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let page = support::ask(&app);
    press_allow(&mut app);
    let allow = support::ask(&app);
    assert_ne!(page, allow);

    // The window's answer approves the window's decision, not the page's.
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: allow,
    })
    .unwrap();
    assert!(matches!(
        world.borrow().decisions.as_slice(),
        [(Decision::GrantCapability(_), Some(_))]
    ));
    assert_eq!(page_of(&app).stage, ApprovalStage::Authenticating);

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: page,
    })
    .unwrap();
    assert!(matches!(
        world.borrow().decisions.as_slice(),
        [_, (Decision::Admission(_), Some(_))]
    ));
}

/// A cancel of the window's dialog leaves the page's dialog waiting.
#[test]
fn a_cancel_ends_only_the_decision_whose_ask_it_carries() {
    let world = world();
    proposed(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let page = support::ask(&app);
    press_allow(&mut app);
    let allow = support::ask(&app);
    app.dispatch(Action::PresenceCancelled { token: allow })
        .unwrap();
    assert_eq!(page_of(&app).stage, ApprovalStage::Authenticating);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: page,
    })
    .unwrap();
    assert!(matches!(
        world.borrow().decisions.as_slice(),
        [(Decision::Admission(_), Some(_))]
    ));
}

/// An answer to an ask its decision has since replaced reaches nothing, is logged and sends
/// nothing; the new ask's answer decides.
#[test]
fn an_answer_to_a_replaced_ask_is_dropped() {
    let world = world();
    proposed(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let first = support::ask(&app);
    // The page is shown again, as the pager or a new read does, and pressed again.
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::OpenDecisions { page: None }).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let second = support::ask(&app);
    assert_ne!(first, second);

    assert_eq!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: first,
        }),
        Err(ActionError::NoPresenceAsked)
    );
    assert!(world.borrow().decisions.is_empty());
    assert!(
        logged(&app)
            .iter()
            .any(|line| line.contains("dropped a Touch ID answer")),
        "{:?}",
        logged(&app)
    );
    assert_eq!(page_of(&app).stage, ApprovalStage::Authenticating);

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: second,
    })
    .unwrap();
    assert_eq!(world.borrow().decisions.len(), 1);
}

// A secret's value that never comes.

/// The Secrets window's save whose field handed over no value says so in the window, and the
/// next window press asks for Touch ID.
#[test]
fn a_window_save_with_no_value_says_so_and_the_next_press_asks() {
    let world = world();
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    replace_with_touch_id(&mut app);
    assert_eq!(
        app.set_secret(SecretInput::new(String::new())),
        Err(ActionError::SecretIncomplete)
    );
    assert!(world.borrow().keychain.is_empty(), "nothing was saved");
    assert!(
        support::visible(&app, &world.borrow())
            .contains(&strings::SECRET_VALUE_MISSING.escape_debug().to_string()),
        "the window says the value is missing"
    );
    press_allow(&mut app);
    assert!(asks_touch_id(&app));
}

/// Closing the Secrets window while its save waits for the field's value drops the save, so the
/// Connections window's Allow asks for Touch ID.
#[test]
fn closing_the_secrets_window_drops_a_save_waiting_for_its_value() {
    let world = world();
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    replace_with_touch_id(&mut app);
    app.dispatch(Action::from(WindowAction::CloseSecretsWindow))
        .unwrap();
    assert_eq!(
        app.set_secret(SecretInput::new("not-real".to_owned())),
        Err(ActionError::NoSecretSheetOpen),
        "the dropped save takes no value"
    );
    press_allow(&mut app);
    assert!(asks_touch_id(&app));
}

// The watchdog.

/// A page whose dialog never answered stops waiting once the dialog could no longer be open: it
/// says so, the log says which wait ended, a late answer sends nothing, and the next press asks
/// again. Before that instant it still waits.
#[test]
fn a_dialog_that_never_answers_ends_its_wait_with_a_sentence() {
    let world = world();
    proposed(&world);
    let (clock, now) = hand_clock();
    let mut app = support::core_with_clock(&world, clock);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let token = support::ask(&app);

    now.fetch_add(PRESENCE_WAIT_LIMIT_MS, Ordering::SeqCst);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(page_of(&app).stage, ApprovalStage::Authenticating);

    now.fetch_add(1, Ordering::SeqCst);
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(matches!(
        page_of(&app).stage,
        ApprovalStage::Failed { ref message, .. } if message == strings::WAIT_ENDED
    ));
    assert!(
        logged(&app)
            .iter()
            .any(|line| line.starts_with("stopped waiting: Decision")),
        "{:?}",
        logged(&app)
    );

    assert_eq!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token,
        }),
        Err(ActionError::NoPresenceAsked)
    );
    assert!(world.borrow().decisions.is_empty());
    app.dispatch(Action::Decide).unwrap();
    assert!(asks_touch_id(&app));
}

/// A window's save whose value the shell never sends stops waiting after the bound for a
/// decision on its way, so the window's next press asks for Touch ID.
#[test]
fn a_save_whose_value_never_comes_ends_its_wait() {
    let world = world();
    let (clock, now) = hand_clock();
    let mut app = support::core_with_clock(&world, clock);
    app.dispatch(Action::Refresh).unwrap();
    replace_with_touch_id(&mut app);
    // Without the watchdog, every window press waits for the value.
    now.fetch_add(SENDING_WAIT_LIMIT_MS + 1, Ordering::SeqCst);
    press_allow(&mut app);
    assert!(asks_touch_id(&app));
    assert_eq!(
        app.set_secret(SecretInput::new("not-real".to_owned())),
        Err(ActionError::NoSecretSheetOpen),
        "the ended save takes no value"
    );
}

// Recovery after a panic.

/// A core recovered after a panic ends the page's wait with a sentence, takes no answer given
/// before, reads everything again before the next action, and the next press asks again.
#[test]
fn a_recovered_core_ends_every_wait_and_reads_again() {
    let world = world();
    proposed(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let token = support::ask(&app);
    replace_with_touch_id(&mut app);

    app.recover();
    assert!(matches!(
        page_of(&app).stage,
        ApprovalStage::Failed { ref message, .. } if message == strings::WAIT_INTERRUPTED
    ));
    let reads = world.borrow().calls_of(OperationName::CommandList).len();
    assert_eq!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token,
        }),
        Err(ActionError::NoPresenceAsked)
    );
    assert!(world.borrow().decisions.is_empty());
    assert!(
        world.borrow().calls_of(OperationName::CommandList).len() > reads,
        "the next action read everything again"
    );
    assert!(
        logged(&app)
            .iter()
            .any(|line| line.starts_with("recovered after a panic")),
        "{:?}",
        logged(&app)
    );
    assert_eq!(
        app.set_secret(SecretInput::new("not-real".to_owned())),
        Err(ActionError::NoSecretSheetOpen),
        "the window's save waits no more"
    );

    app.dispatch(Action::Decide).unwrap();
    assert!(asks_touch_id(&app));
    press_allow(&mut app);
    assert!(asks_touch_id(&app));
}
