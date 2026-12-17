//! The app's side of the helper's notifications (`spec/design/core-screens.md`,
//! Notifications): each link a notification carries opens the surface for its item, and decides
//! nothing. A link that names a run opens exactly that run, one that names a command waiting for
//! approval, a client's request or a client asking to connect opens its page, a link that names a command's
//! failures, findings or finish its last run's result, a blocked command its page in the decision
//! window, and the lockdown the recovery page; a link of any other form is refused and opens
//! nothing. Nothing here posts a notification or asks for permission; the
//! shell performs the effects.

use crate::support;

use overcoil_app::core::{Action, ActionError, DecisionBody, DecisionPage, WindowAction};
use overcoil_protocol::decisions::{PendingEnrollment, PendingRequest, Requester};
use overcoil_protocol::ops::{
    ClientKind, ClientRequestKind, Integrity, LockdownCause, LockdownStatus, ReviewState,
};
use serde_json::json;
use support::{core, shared};

/// A command's failures, findings and finish open the result of its last run.
#[test]
fn a_commands_links_open_its_last_runs_result() {
    let world = shared();
    let (command_id, run_id) = {
        let held = world.borrow();
        let entry = &held.commands[0];
        (
            entry.core.id.clone().unwrap(),
            entry.core.last_run.as_ref().unwrap().run_id.clone(),
        )
    };
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    for item in ["failures", "findings", "finished"] {
        app.dispatch(Action::from(WindowAction::CloseResult))
            .unwrap();
        app.dispatch(Action::OpenItem {
            url: format!("overcoil://item/{item}.{command_id}"),
        })
        .unwrap();
        let shown = app.state().result_window.clone().expect("the result opens");
        assert_eq!(shown.run_id, run_id, "{item}");
    }
    assert!(
        world.borrow().decisions.is_empty(),
        "a link decides nothing"
    );
}

/// A notification about one run opens that run (`spec/design/core-screens.md`, Notifications):
/// its link names the run, and the app shows exactly that run's result even when a later run of
/// its command ended since, as the command's last run. Only a link that names the command opens
/// the command's last run.
#[test]
fn a_runs_link_opens_that_run_never_its_commands_latest() {
    let world = shared();
    let (command_id, earlier, later) = {
        let mut held = world.borrow_mut();
        let command_id = held.commands[0].core.id.clone().unwrap();
        let earlier = held.command_last_run(&command_id);
        let later = "run_01j8x9a0b2c4d6e8f0g2h4j6k8".to_owned();
        let mut run = held.runs[&earlier].clone();
        run.run_id = later.clone();
        held.runs.insert(later.clone(), run);
        held.commands[0].core.last_run.as_mut().unwrap().run_id = later.clone();
        (command_id, earlier, later)
    };
    assert_ne!(earlier, later);
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    for (url, shown) in [
        (format!("overcoil://item/{earlier}"), &earlier),
        (format!("overcoil://item/{later}"), &later),
        (format!("overcoil://item/finished.{command_id}"), &later),
    ] {
        app.dispatch(Action::from(WindowAction::CloseResult))
            .unwrap();
        app.dispatch(Action::OpenItem { url: url.clone() }).unwrap();
        let result = app.state().result_window.clone().expect("the result opens");
        assert_eq!(&result.run_id, shown, "{url}");
    }
    assert!(
        world.borrow().decisions.is_empty(),
        "a link decides nothing"
    );
}

/// A blocked command waiting for approval opens its page in the decision window.
#[test]
fn a_blocked_commands_link_opens_its_page() {
    let world = shared();
    let command_id = {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, show) = held.command_mut();
        entry.core.needs_approval = Some(true);
        entry.core.approval = None;
        show.core.needs_approval = Some(true);
        show.core.approval = None;
        entry.core.id.clone().unwrap()
    };
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/blocked.{command_id}"),
    })
    .unwrap();
    let page = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("its page shows");
    assert_eq!(page.key, DecisionPage::Command { command_id });
    assert!(
        world.borrow().decisions.is_empty(),
        "a link decides nothing"
    );
}

/// What joins Needs you opens its own page from its notification: a command waiting for approval
/// its command's page, a client's request its request's page and a client asking to connect its
/// Connect page, each read again first, since it may have joined after the last read. A link to
/// one answered meanwhile opens the window at what waits now.
#[test]
fn a_waiting_items_link_opens_its_own_page() {
    let world = shared();
    let command_id = {
        let mut held = world.borrow_mut();
        held.requests.push(PendingRequest {
            request_id: REQUEST.to_owned(),
            requester: Requester {
                principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                name: "claude-code".to_owned(),
            },
            kind: ClientRequestKind::GrantCapability,
            decision: json!({"principal_id": "prn_01j8x3n1b3c5d7e9f1g3h5j7k9", "capability": "runs.observe_scheduled"})
                .as_object()
                .cloned()
                .unwrap(),
            created_at: "2026-09-13T07:30:00.000Z".to_owned(),
        });
        held.pending_enrollments.push(PendingEnrollment {
            enrollment_id: ENROLLMENT.to_owned(),
            principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7k8".to_owned(),
            name: "codex".to_owned(),
            kind: ClientKind::Mcp,
            display_name: "Codex".to_owned(),
            client_version: "0.1.0".to_owned(),
            claimed_info: serde_json::Map::new(),
            pairing_code: "K7F3-QX9M".to_owned(),
            proposed_capabilities: overcoil_protocol::capabilities::proposed(ClientKind::Mcp)
                .unwrap(),
            begun_at: "2026-09-15T07:59:00.000Z".to_owned(),
            expires_at: "2099-09-15T08:09:00.000Z".to_owned(),
        });
        held.commands[0].core.id.clone().unwrap()
    };
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    // The command joins Needs you after the app's last read.
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, show) = held.command_mut();
        entry.core.needs_approval = Some(true);
        entry.core.approval = None;
        show.core.needs_approval = Some(true);
        show.core.approval = None;
    }
    for (url, page) in [
        (
            format!("overcoil://item/approval.{command_id}"),
            DecisionPage::Command {
                command_id: command_id.clone(),
            },
        ),
        (
            format!("overcoil://item/{REQUEST}"),
            DecisionPage::Request {
                request_id: REQUEST.to_owned(),
            },
        ),
        (
            format!("overcoil://item/{ENROLLMENT}"),
            DecisionPage::Connect {
                enrollment_id: ENROLLMENT.to_owned(),
            },
        ),
    ] {
        app.dispatch(Action::CloseDecisions).unwrap();
        app.dispatch(Action::OpenItem { url: url.clone() }).unwrap();
        let shown = app
            .state()
            .decision_window
            .clone()
            .map(|window| window.page)
            .expect("its page shows");
        assert_eq!(shown.key, page, "{url}");
    }

    // Answered elsewhere meanwhile: the window opens at what waits now, never a stale page.
    world.borrow_mut().requests.clear();
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/{REQUEST}"),
    })
    .unwrap();
    let shown = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("what waits now shows");
    assert_ne!(
        shown.key,
        DecisionPage::Request {
            request_id: REQUEST.to_owned()
        }
    );
    assert!(
        world.borrow().decisions.is_empty(),
        "a link decides nothing"
    );
}

const REQUEST: &str = "req_01j8x3n1b3c5d7e9f1g3h5j7k7";
const ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7k7";

/// The lockdown's link opens the recovery page.
#[test]
fn the_lockdowns_link_opens_the_recovery_page() {
    let world = shared();
    {
        let mut held = world.borrow_mut();
        held.runtime.integrity = Integrity::Lockdown;
        held.runtime.lockdown = Some(LockdownStatus {
            cause: LockdownCause::HeadBehind,
            since: "2026-09-15T08:00:00.000Z".to_owned(),
        });
    }
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/lockdown".to_owned(),
    })
    .unwrap();
    let page = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("the recovery page shows");
    assert!(matches!(page.body, DecisionBody::Recovery { .. }));
    assert!(
        world.borrow().decisions.is_empty(),
        "a link decides nothing"
    );
}

/// A link of any other form opens nothing.
#[test]
fn a_link_of_another_form_is_refused() {
    let world = shared();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    for url in [
        "overcoil://item/failures.",
        "overcoil://item/failures.4B3A2C1D-0E9F-4A8B-9C7D-6E5F4A3B2C1D",
        "overcoil://item/blocked.not-a-command",
        "overcoil://item/findings.",
        "overcoil://item/lockdown/",
        "overcoil://item/full-disk-access?grant=1",
        "overcoil://item/flow.not-a-run",
        "overcoil://item/approval.not-a-command",
        "overcoil://item/req_01J8X3N1B3C5D7E9F1G3H5J7K7",
        "overcoil://item/enr_01j8x3n1b3c5d7e9f1g3h5j7k",
        "overcoil://item/request.req_01j8x3n1b3c5d7e9f1g3h5j7k7",
    ] {
        assert_eq!(
            app.dispatch(Action::OpenItem {
                url: url.to_owned()
            }),
            Err(ActionError::UnknownItemUrl),
            "{url}"
        );
    }
    assert!(app.state().effects.is_empty());
    assert!(app.state().result_window.is_none());
    assert!(
        world.borrow().decisions.is_empty(),
        "a link decides nothing"
    );
}
