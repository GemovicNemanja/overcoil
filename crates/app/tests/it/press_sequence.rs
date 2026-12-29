//! A run of Touch ID decisions in one app process, as a person makes them over a morning:
//! approving a version, saving a value typed into the command line, approving another, and then
//! pressing again. However the earlier decisions ended, a later press on a decision page and
//! Allow in the Connections window each ask for Touch ID.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, AppWindow, ApprovalStage, DecisionPage, Effect, SecretInput, WindowAction,
    strings,
};
use overcoil_protocol::ops::{ClientRequestKind, ReviewState};
use serde_json::json;
use support::Core;

use crate::decision_window::helpers::{
    COMMAND, naming_secret, page_of, pending_request, presence, proposed,
};
use crate::windows::helpers::world;

#[cfg(test)]
mod helpers {
    use super::*;

    /// Whether the last action asked the shell for Touch ID.
    pub fn asks_touch_id(app: &Core) -> bool {
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    }

    /// Presses the page's decision and answers its dialog.
    pub fn decide_with_touch_id(app: &mut Core) {
        app.dispatch(Action::Decide).unwrap();
        assert!(asks_touch_id(app), "the press asks for Touch ID");
        let token = support::ask(app);
        // The dialog is up for seconds, and the timer reads what waits meanwhile.
        app.dispatch(Action::RefreshPending).unwrap();
        app.dispatch(Action::RefreshPending).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token,
        })
        .unwrap();
    }

    /// The fourth page and the Connections window's Allow, after whatever came before.
    pub fn later_presses_ask_for_touch_id(
        world: &std::rc::Rc<std::cell::RefCell<support::World>>,
        app: &mut Core,
    ) {
        // A fourth page: the command is proposed again.
        proposed(world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::OpenDecisions {
            page: Some(DecisionPage::Command {
                command_id: COMMAND.to_owned(),
            }),
        })
        .unwrap();
        app.dispatch(Action::Decide).unwrap();
        assert!(
            asks_touch_id(app),
            "Approve on the fourth page asks for Touch ID"
        );
        app.dispatch(Action::PresenceCancelled {
            token: support::ask(app),
        })
        .unwrap();
        assert_eq!(page_of(app).stage, ApprovalStage::Deciding);

        app.dispatch(Action::from(WindowAction::OpenConnectionsWindow))
            .unwrap();
        let allow = crate::windows::helpers::connection(app, "Codex").grants[0].clone();
        assert!(allow.button.touch_id);
        assert!(!allow.button.off, "Allow is pressable");
        app.dispatch(allow.button.action).unwrap();
        assert!(asks_touch_id(app), "Allow in Connections asks for Touch ID");
    }
}

use helpers::*;

/// Three decisions in a row: a version approved, a typed value saved through a `secret_add` request,
/// another version approved, and then a fourth page's Approve and Connections' Allow.
#[test]
fn presses_after_three_decisions_still_ask_for_touch_id() {
    let world = world();
    proposed(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();

    // 1. A version's approval.
    decide_with_touch_id(&mut app);
    world.borrow_mut().set_review_state(ReviewState::Approved);

    // 2. A value typed into the command line, saved with Touch ID: the request is answered and
    // carries no value.
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k9",
        ClientRequestKind::SecretAdd,
        json!({"slot": "openai_api_key"}),
    )];
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::OpenDecisions { page: None }).unwrap();
    decide_with_touch_id(&mut app);
    assert!(
        world.borrow().requests.is_empty(),
        "the request was answered"
    );

    // 3. Another version's approval.
    proposed(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::OpenDecisions { page: None }).unwrap();
    decide_with_touch_id(&mut app);
    world.borrow_mut().set_review_state(ReviewState::Approved);

    later_presses_ask_for_touch_id(&world, &mut app);
}

/// The same morning where a secret page's Save found no field to hand over, as when the field
/// left the screen while the dialog was up: the shell hands the core an empty value, the page
/// says the value is missing, and later presses still ask for Touch ID.
#[test]
fn a_secret_save_with_no_field_handed_over_leaves_later_presses_working() {
    let world = world();
    proposed(&world);
    naming_secret(&world, "openai_api_key");
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    // The secret the version names is asked for first.
    assert!(matches!(
        page_of(&app).key,
        DecisionPage::Secret { ref name } if name == "openai_api_key"
    ));
    decide_with_touch_id(&mut app);
    // The page asks the shell for the field's value, and comes forward again from the dialog.
    assert_eq!(
        app.state().effects,
        [
            Effect::SendSecretValue,
            Effect::RaiseWindow {
                window: AppWindow::Decisions
            }
        ]
    );
    assert_eq!(page_of(&app).stage, ApprovalStage::Sending);
    // No field to read: the shell sends an empty value.
    assert_eq!(
        app.set_secret(SecretInput::new(String::new())),
        Err(ActionError::SecretIncomplete)
    );
    assert!(
        matches!(
            page_of(&app).stage,
            ApprovalStage::Failed { ref message, .. } if message == strings::SECRET_VALUE_MISSING
        ),
        "the page says the value is missing"
    );
    assert!(world.borrow().decisions.is_empty(), "nothing was saved");
    world.borrow_mut().set_value("openai_api_key");
    app.dispatch(Action::Refresh).unwrap();

    decide_with_touch_id(&mut app);
    world.borrow_mut().set_review_state(ReviewState::Approved);
    later_presses_ask_for_touch_id(&world, &mut app);
}
