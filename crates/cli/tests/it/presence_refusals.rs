//! A presence refusal in the decision window, through the app's own core and its approval
//! connection against the runtime in this process: a version's Approve takes its challenge, the
//! runtime restarts before the person's presence arrives, so the challenge is gone, and the page
//! says so in the core's sentence for `unknown_challenge` rather than the runtime's generic one.
//! It does whether the shell read the runtime after the restart or the person answered first,
//! while the core still held the session the earlier runtime ended. Answering again takes a new
//! challenge and approves the version. The presence dialog is the shell's; the test reports its
//! answer as the shell does.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_app::approval::SharedConnection;
use overcoil_app::client::Paths;
use overcoil_app::core::{
    Action, AppCore, ApprovalStage, Clock, Config, DecisionBody, DecisionPageView, FailureCause,
    PresenceResult, strings,
};
use overcoil_protocol::presence::PresenceMethod;
use std::sync::Arc;
use support::runtime::{AcceptingVerifier, Fixture};
use support::variant;

/// The page the decision window shows.
#[cfg(test)]
fn page(app: &AppCore<SharedConnection, SharedConnection>) -> DecisionPageView {
    app.state()
        .decision_window
        .clone()
        .expect("the decision window is open")
        .page
}

/// A touch_id command proposed in a runtime of this process, and the app's core over its own
/// approval connection, with the decision window the person opened showing the proposal.
#[cfg(test)]
fn proposed() -> (Fixture, AppCore<SharedConnection, SharedConnection>) {
    let mut fixture = Fixture::new();
    let file = String::from_utf8(variant(
        "2c1e",
        "print-a-message",
        r#"["/usr/bin/printf", "%s", {"param": "word"}]"#,
    ))
    .unwrap()
    .replace("risk: low\n", "risk: low\nrun: touch_id\n");
    fixture.command("print", file.as_bytes(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();

    let paths = Paths::new(&fixture.support);
    let connection =
        SharedConnection::new(paths.clone(), overcoil_runtime::platform::current_uid());
    let mut app = AppCore::new(
        connection.clone(),
        connection,
        Config {
            paths,
            instance: "test".to_owned(),
            clock: Clock::system(),
            placement: Default::default(),
            time_zone: None,
        },
    );
    app.dispatch(Action::Refresh).unwrap();
    // Under the settings file's defaults only the person opens the window: Needs you.
    assert!(app.state().decision_window.is_none());
    app.dispatch(Action::OpenDecisions { page: None }).unwrap();
    let shown = page(&app);
    assert!(
        matches!(shown.body, DecisionBody::Review { .. }),
        "the proposal's page: {:?}",
        shown.body
    );
    (fixture, app)
}

/// The presence the shell reports for the dialog's success.
#[cfg(test)]
fn presence() -> PresenceResult {
    PresenceResult {
        method: PresenceMethod::Biometry,
        authenticated_at: "2026-12-03T10:00:00.000Z".to_owned(),
    }
}

/// The token of the Touch ID ask the app's last action made, which the shell carries back with
/// the dialog's answer.
#[cfg(test)]
fn ask(app: &AppCore<SharedConnection, SharedConnection>) -> u64 {
    app.state()
        .effects
        .iter()
        .find_map(|effect| match effect {
            overcoil_app::core::Effect::AuthenticatePresence { token, .. } => Some(*token),
            _ => None,
        })
        .unwrap_or(0)
}

/// Answers the page's presence, asked under `token`, and asserts the restart sentence, then
/// answers again, which takes a new challenge and approves the version.
#[cfg(test)]
fn refused_as_restarted_then_approved(
    fixture: &mut Fixture,
    app: &mut AppCore<SharedConnection, SharedConnection>,
    token: u64,
) {
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap_err();
    assert_eq!(
        page(app).stage,
        ApprovalStage::Failed {
            cause: FailureCause::Refused,
            message: strings::presence_refused("unknown_challenge")
                .unwrap()
                .to_owned(),
        }
    );

    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: ask(app),
    })
    .unwrap_or_else(|error| panic!("answering again: {error:?}"));
    assert!(
        app.state()
            .decision_window
            .as_ref()
            .map(|window| &window.page)
            .is_none(),
        "the approved version leaves nothing waiting"
    );
    fixture.stop();
}

#[test]
fn a_challenge_lost_to_a_restart_says_so_and_answering_again_approves() {
    let (mut fixture, mut app) = proposed();
    app.dispatch(Action::Decide).unwrap();
    let token = ask(&app);
    // A restart removes every challenge nothing consumed. The shell reads the runtime again
    // every 2 seconds while the window is open: the first read after the restart goes on a new
    // session, so the answer finds the new runtime.
    fixture.stop();
    fixture.start();
    app.dispatch(Action::RefreshPending).unwrap();
    refused_as_restarted_then_approved(&mut fixture, &mut app, token);
}

/// The person answers before the shell's next read: the core still holds the session the
/// earlier runtime ended, finds it closed before writing the answer, and sends the same answer,
/// once, on a new session, where the new runtime judges it.
#[test]
fn an_answer_right_after_a_restart_reaches_the_new_runtime_and_says_so() {
    let (mut fixture, mut app) = proposed();
    app.dispatch(Action::Decide).unwrap();
    let token = ask(&app);
    fixture.stop();
    fixture.start();
    refused_as_restarted_then_approved(&mut fixture, &mut app, token);
}
