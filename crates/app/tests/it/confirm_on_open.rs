//! A waiting run the person opens goes straight to Touch ID (`spec/design/core-screens.md`, Run
//! with Touch ID): its Needs you row, its notification or a link to it opens the decision window
//! at its page and asks for presence at once, as Run would, with the dialog's reason naming the
//! command. The window opening by itself, the pager, a run that runs automatically and every other
//! kind of page ask for nothing until their button is pressed. A cancelled or failed dialog sends
//! nothing and leaves the page with Cancel and Run. Cancel declines the run and leaves its page
//! for what else waits, the window staying open, and opens nothing else.

use crate::decision_window::helpers::{
    naming_secret, page_of, pending_request, presence, proposed, refreshed,
};
use crate::support;

use overcoil_app::core::{
    Action, AppWindow, ApprovalStage, DecisionPage, Effect, FailureCause, WindowAction, strings,
};
use overcoil_protocol::decisions::RunAnswer;
use overcoil_protocol::ops::{ClientRequestKind, RunState};
use serde_json::{Value, json};
use support::{Core, World, shared};

use std::cell::RefCell;
use std::rc::Rc;

const RUN: &str = "run_01j8x4a0b2c4d6e8f0g2h4j6k9";
const OTHER_RUN: &str = "run_01j8x4a0b2c4d6e8f0g2h4j6m0";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A `touch_id` run of the example command, waiting for the person.
    pub fn waiting(world: &Rc<RefCell<World>>, run_id: &str) {
        world.borrow_mut().add_pending(
            run_id,
            "confirm",
            Value::Null,
            json!({"message": "hello"}),
            json!(["/usr/bin/printf", "%s\n", "hello"]),
        );
    }

    /// The reasons of the presence dialogs the last action asked the shell for.
    pub fn asked(app: &Core) -> Vec<String> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::AuthenticatePresence { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .collect()
    }

    /// The Needs you row that opens `page`.
    pub fn row(app: &Core, page: &DecisionPage) -> Action {
        support::waiting(app)
            .into_iter()
            .find(|row| &row.page == page)
            .expect("a Needs you row for the page")
            .open
    }

    pub fn run_page(run_id: &str) -> DecisionPage {
        DecisionPage::Run {
            run_id: run_id.to_owned(),
        }
    }

    /// A refreshed core whose window, opened by itself, the person closed.
    pub fn closed(world: &Rc<RefCell<World>>) -> Core {
        let mut app = refreshed(world);
        if app.state().decision_window.is_some() {
            app.dispatch(Action::CloseDecisions).unwrap();
        }
        app
    }
}

use helpers::*;

/// The menu's Needs you row of a waiting run opens its page with the Touch ID dialog already up,
/// its reason naming the command, and one touch confirms the run.
#[test]
fn a_waiting_runs_row_asks_for_touch_id_at_once() {
    let world = shared();
    waiting(&world, RUN);
    let mut app = closed(&world);
    app.dispatch(row(&app, &run_page(RUN))).unwrap();

    assert_eq!(
        asked(&app),
        [strings::run_presence_reason("Print a message")]
    );
    assert_eq!(
        strings::run_presence_reason("Print a message"),
        "run \u{201c}Print a message\u{201d}"
    );
    let page = page_of(&app);
    assert_eq!(page.key, run_page(RUN), "the page shows behind the dialog");
    assert_eq!(page.stage, ApprovalStage::Authenticating);
    assert_eq!(world.borrow().challenges.len(), 1);
    assert!(world.borrow().answers.is_empty(), "nothing is sent yet");
    assert!(app.state().effects.contains(&Effect::RaiseWindow {
        window: overcoil_app::core::AppWindow::Decisions
    }));

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let answers = world.borrow().answers.clone();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].run_id, RUN);
    assert_eq!(answers[0].answer, RunAnswer::Confirm);
    assert!(answers[0].presence.is_some());
}

/// Pressing Run names the command in the dialog too.
#[test]
fn run_names_the_command_in_the_dialog() {
    let world = shared();
    waiting(&world, RUN);
    let mut app = refreshed(&world);
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(
        asked(&app),
        [strings::run_presence_reason("Print a message")]
    );
}

/// A notification's click and a link reach the core as the same item URL: the run's page opens
/// with the dialog up, even for a run that joined after the last read.
#[test]
fn a_notification_or_a_link_to_a_waiting_run_asks_for_touch_id_at_once() {
    let world = shared();
    let mut app = refreshed(&world);
    assert!(app.state().decision_window.is_none());
    waiting(&world, RUN);
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/{RUN}"),
    })
    .unwrap();
    assert_eq!(
        asked(&app),
        [strings::run_presence_reason("Print a message")]
    );
    assert_eq!(page_of(&app).key, run_page(RUN));
    assert_eq!(page_of(&app).stage, ApprovalStage::Authenticating);

    // The link again while the dialog is up raises no second one.
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/{RUN}"),
    })
    .unwrap();
    assert!(asked(&app).is_empty());
    assert_eq!(world.borrow().challenges.len(), 1);
}

/// A window the core opens by itself asks for nothing: the timer's read, a launch and a plain
/// refresh show the run's page with Run and Cancel and no dialog.
#[test]
fn the_window_opening_by_itself_asks_for_nothing() {
    for opening in [
        Action::RefreshPending,
        Action::Launched { at_login: false },
        Action::Launched { at_login: true },
        Action::Refresh,
    ] {
        let world = shared();
        let mut app = support::core(&world);
        if opening == Action::RefreshPending {
            app.dispatch(Action::Refresh).unwrap();
        }
        waiting(&world, RUN);
        app.dispatch(opening.clone()).unwrap();
        assert_eq!(page_of(&app).key, run_page(RUN), "{opening:?}");
        assert_eq!(page_of(&app).stage, ApprovalStage::Deciding, "{opening:?}");
        assert!(asked(&app).is_empty(), "{opening:?}");
        assert!(world.borrow().challenges.is_empty(), "{opening:?}");
    }
}

/// Paging to a waiting run asks for nothing; only opening it directly does.
#[test]
fn the_pager_asks_for_nothing() {
    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k6",
        ClientRequestKind::StateReset,
        json!({"command_id": crate::decision_window::helpers::COMMAND}),
    )];
    waiting(&world, RUN);
    let mut app = closed(&world);
    let request = DecisionPage::Request {
        request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k6".to_owned(),
    };
    app.dispatch(row(&app, &request)).unwrap();
    assert_eq!(page_of(&app).key, request);
    let next = app.state().decision_window.clone().unwrap().next.unwrap();
    assert_eq!(
        next,
        Action::ShowDecision {
            page: run_page(RUN)
        }
    );
    app.dispatch(next).unwrap();
    assert_eq!(page_of(&app).key, run_page(RUN));
    assert_eq!(page_of(&app).stage, ApprovalStage::Deciding);
    assert!(asked(&app).is_empty());
    assert!(world.borrow().challenges.is_empty());
}

/// A version's approval, a missing secret, a connection, a client's request and a run that runs
/// automatically keep their page first: opening them asks for nothing and sends nothing.
#[test]
fn other_pages_ask_for_nothing_when_opened() {
    // A proposal, and the secret its file names with nothing saved.
    let world = shared();
    proposed(&world);
    naming_secret(&world, "slack_token");
    let mut app = closed(&world);
    for row in support::waiting(&app) {
        app.dispatch(row.open.clone()).unwrap();
        assert_eq!(page_of(&app).key, row.page);
        assert_eq!(
            page_of(&app).stage,
            ApprovalStage::Deciding,
            "{:?}",
            row.page
        );
        assert!(asked(&app).is_empty(), "{:?}", row.page);
    }

    // A client's request.
    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k7",
        ClientRequestKind::GrantCapability,
        json!({"principal_id": crate::decision_window::helpers::AGENT, "capability": "runs.observe_scheduled"}),
    )];
    // A client asking to connect.
    world.borrow_mut().pending_enrollments = vec![
        serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7k9",
            "principal_id": crate::decision_window::helpers::AGENT,
            "name": "claude-code",
            "kind": "mcp",
            "display_name": "Claude Code",
            "client_version": "1.0",
            "claimed_info": {},
            "pairing_code": "123-456",
            "proposed_capabilities": ["catalogue.read", "runs.request"],
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap(),
    ];
    let mut app = closed(&world);
    let rows = support::waiting(&app);
    assert_eq!(rows.len(), 2);
    for row in rows {
        app.dispatch(row.open.clone()).unwrap();
        assert_eq!(page_of(&app).key, row.page);
        assert_eq!(
            page_of(&app).stage,
            ApprovalStage::Deciding,
            "{:?}",
            row.page
        );
        assert!(asked(&app).is_empty(), "{:?}", row.page);
    }
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().decisions.is_empty());

    // An opened waiting step's run inside its step's grant: Run takes no Touch ID, so opening
    // its page presses nothing and confirms nothing.
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.add_flow_pending(RUN, false);
        world.pending[0].run_setting = overcoil_format::RunSetting::Automatic;
    }
    let mut app = closed(&world);
    app.dispatch(row(&app, &run_page(RUN))).unwrap();
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/{RUN}"),
    })
    .unwrap();
    assert_eq!(page_of(&app).key, run_page(RUN));
    assert!(asked(&app).is_empty());
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().answers.is_empty());
}

/// A cancelled or failed dialog sends nothing and leaves the person on the page with Run and
/// Cancel; pressing Run asks again.
#[test]
fn a_cancelled_or_failed_dialog_sends_nothing_and_stays_on_the_page() {
    let world = shared();
    waiting(&world, RUN);
    let mut app = closed(&world);

    app.dispatch(row(&app, &run_page(RUN))).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    let page = page_of(&app);
    assert_eq!(page.key, run_page(RUN));
    assert_eq!(page.stage, ApprovalStage::Deciding);
    assert!(page.decide.as_ref().is_some_and(|decide| decide.enabled));
    assert_eq!(page.dismiss.label, strings::CANCEL);
    assert!(world.borrow().answers.is_empty());
    assert_eq!(
        world.borrow().runs[RUN].state,
        RunState::AwaitingConfirmation
    );

    // The row again asks again, with a new challenge.
    app.dispatch(row(&app, &run_page(RUN))).unwrap();
    assert_eq!(asked(&app).len(), 1);
    app.dispatch(Action::PresenceFailed {
        token: support::ask(&app),
    })
    .unwrap();
    let page = page_of(&app);
    assert_eq!(page.key, run_page(RUN));
    assert_eq!(
        page.stage,
        ApprovalStage::Failed {
            cause: FailureCause::PresenceFailed,
            message: strings::PRESENCE_FAILED.to_owned(),
        }
    );
    assert!(world.borrow().answers.is_empty());

    app.dispatch(Action::Decide).unwrap();
    assert_eq!(asked(&app).len(), 1);
    assert_eq!(world.borrow().challenges.len(), 3);
}

/// No dialog is raised over another decision's: the run's row while a version's dialog is up
/// opens the run's page and asks for nothing, so that dialog's answer can't confirm the run.
#[test]
fn no_dialog_is_raised_over_another() {
    let world = shared();
    proposed(&world);
    waiting(&world, RUN);
    let mut app = refreshed(&world);
    assert!(matches!(page_of(&app).key, DecisionPage::Command { .. }));
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(asked(&app).len(), 1);
    app.dispatch(row(&app, &run_page(RUN))).unwrap();
    assert_eq!(page_of(&app).key, run_page(RUN));
    assert!(asked(&app).is_empty());
    assert_eq!(world.borrow().challenges.len(), 1);
    // The earlier dialog's answer reaches no decision.
    assert!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .is_err()
    );
    assert!(world.borrow().answers.is_empty());
    assert!(world.borrow().decisions.is_empty());
}

/// Cancel declines the run with no Touch ID and leaves its page for what else waits, and the
/// window stays open, as the result window showing the run does: only the person closes a
/// window. Nothing else is asked of the shell, and the timer's next read keeps both open.
#[test]
fn cancel_declines_and_the_window_moves_on_to_what_else_waits() {
    let world = shared();
    proposed(&world);
    waiting(&world, RUN);
    let mut app = closed(&world);
    // The run's result is open, as setup's example opens it.
    app.dispatch(Action::from(WindowAction::OpenResult {
        run_id: RUN.to_owned(),
    }))
    .unwrap();
    app.dispatch(row(&app, &run_page(RUN))).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();

    app.dispatch(Action::DismissDecision).unwrap();
    let answers = world.borrow().answers.clone();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].answer, RunAnswer::Decline);
    assert_eq!(answers[0].presence, None);
    assert_eq!(world.borrow().runs[RUN].state, RunState::Rejected);
    assert!(matches!(page_of(&app).key, DecisionPage::Command { .. }));
    let result = app
        .state()
        .result_window
        .clone()
        .expect("the result stays open");
    assert!(result.title.contains("Print a message"), "{}", result.title);
    assert!(app.state().effects.is_empty(), "{:?}", app.state().effects);
    let rows = support::waiting(&app);
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0].page, DecisionPage::Command { .. }));

    app.dispatch(Action::RefreshPending).unwrap();
    assert!(matches!(page_of(&app).key, DecisionPage::Command { .. }));
    assert!(app.state().result_window.is_some());
    assert!(app.state().effects.is_empty());
}

/// Cancel on a run that ended before the decline reached it leaves its page the same way: it
/// won't run either way, so nothing says why, and with nothing else waiting the window stays open
/// saying so.
#[test]
fn cancel_on_a_run_that_already_ended_moves_on_quietly() {
    let world = shared();
    waiting(&world, RUN);
    waiting(&world, OTHER_RUN);
    let mut app = closed(&world);
    app.dispatch(row(&app, &run_page(RUN))).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    world.borrow_mut().expire(RUN);
    app.dispatch(Action::DismissDecision).unwrap();
    assert_eq!(page_of(&app).key, run_page(OTHER_RUN));
    assert_eq!(app.state().result_window, None);
    assert!(app.state().effects.is_empty());
    assert_eq!(
        support::waiting(&app)
            .into_iter()
            .map(|row| row.page)
            .collect::<Vec<_>>(),
        [run_page(OTHER_RUN)]
    );

    // With the last run cancelled too, nothing waits, and the window closes itself.
    app.dispatch(Action::DismissDecision).unwrap();
    assert_eq!(app.state().decision_window, None);
    assert_eq!(
        app.state().effects,
        [Effect::CloseWindow {
            window: AppWindow::Decisions
        }]
    );
    assert_eq!(app.state().result_window, None);
}
