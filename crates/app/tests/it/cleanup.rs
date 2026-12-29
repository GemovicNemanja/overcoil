//! A stopped flow's clean-up (`spec/design/core-screens.md`, Skip clean-up) against the fake
//! runtime and approval channel: a flow's run that a stop reached reads "Stopping" in the menu's
//! Running, and while a clean-up step is left its row opens the decision window at the clean-up's
//! page, which never opens by itself and is no page of Needs you. Skip clean-up sends
//! `decision.skip_cleanup` with no presence; Let it clean up decides nothing and closes the window;
//! a skipped or finished clean-up moves the window on to what waits, or closes it when nothing
//! does.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, AppWindow, ApprovalStage, DecisionBody, DecisionPage, Effect,
    StepLineMark, WindowAction, strings,
};
use overcoil_protocol::ops::{RunState, StepSettled};

#[cfg(test)]
pub(crate) mod helpers {
    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_protocol::ops::{
        Cancellation, ClientKind, FlowStop, FlowStopCause, GraphStep, RunState, StepLane, StepRow,
        StepSettled,
    };

    use crate::support::{self, World, flow_runs, flows};
    use crate::windows::helpers as windows;

    pub const FLOW_RUN: &str = flows::FLOW_RUN;
    /// When the flow started, an hour before the samples' clock.
    pub const STARTED_AT: &str = "2026-09-15T07:02:00.000Z";
    /// When Codex stopped it, a minute before the samples' clock.
    pub const STOPPED_AT: &str = "2026-09-15T08:00:00.000Z";
    /// When its first clean-up step began, 12 seconds before the samples' clock.
    pub const CLEANUP_BEGAN_AT: &str = "2026-09-15T08:00:48.000Z";
    /// The second clean-up step the canvas's flow adds after `note`.
    pub const POST: &str = "post";
    /// The app principal, the person.
    pub const APP: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6c9";

    /// A settled row of `step` that ran from `began` to `settled` and ended `state`.
    fn ran(step: &str, began: &str, settled: &str, state: RunState) -> StepRow {
        StepRow {
            settled: Some(StepSettled::Ran),
            run_id: Some(format!("run_{step}")),
            run_state: Some(state),
            failed: Some(state != RunState::Succeeded),
            began_at: Some(began.to_owned()),
            settled_at: Some(settled.to_owned()),
            ..flow_runs::row(step, StepLane::Settled)
        }
    }

    /// The canvas's Release: `tidy-folder`'s run under that title, its children by the canvas's
    /// titles, a second clean-up step `post` after `note`, stopped by Codex a minute ago while
    /// `remove` ran, so `remove` was cancelled and `note` runs, with `post` still to come.
    pub fn world() -> Rc<RefCell<World>> {
        let world = flows::world(Vec::new());
        {
            let mut held = world.borrow_mut();
            flows::list_flow(&mut held);
            if let Some(authored) = held
                .commands
                .last_mut()
                .and_then(|flow| flow.authored.as_mut())
            {
                authored.title = "Release".to_owned();
            }
            held.clients = Some(vec![
                windows::client("codex", ClientKind::Mcp, windows::CODEX),
                windows::client("app", ClientKind::App, APP),
            ]);
            let graph = held.graphs.get_mut(flows::FLOW_ID).unwrap();
            let note = graph
                .steps
                .iter()
                .find(|step| step.step == "note")
                .cloned()
                .unwrap();
            let mut child = graph
                .children
                .iter()
                .find(|child| Some(&child.command_id) == note.child.as_ref())
                .cloned()
                .unwrap();
            child.command_id = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d".to_owned();
            child.title = Some("Post a note in #releases".to_owned());
            graph.steps.push(GraphStep {
                step: POST.to_owned(),
                child: Some(child.command_id.clone()),
                follows: vec!["note".to_owned()],
                ..note
            });
            graph.children.push(child);
            let titles = [
                ("scan", "Build"),
                ("archive", "Deploy staging"),
                ("remove", "Smoke tests"),
                ("note", "Remove the staging deploy"),
            ];
            for (step, title) in titles {
                let child = graph
                    .steps
                    .iter()
                    .find(|entry| entry.step == step)
                    .and_then(|entry| entry.child.clone())
                    .unwrap();
                if let Some(entry) = graph
                    .children
                    .iter_mut()
                    .find(|entry| entry.command_id == child)
                {
                    entry.title = Some(title.to_owned());
                }
            }
            held.step_rows.insert(
                FLOW_RUN.to_owned(),
                vec![
                    ran(
                        "scan",
                        "2026-09-15T07:02:00.000Z",
                        "2026-09-15T07:03:12.000Z",
                        RunState::Succeeded,
                    ),
                    ran(
                        "archive",
                        "2026-09-15T07:03:12.000Z",
                        "2026-09-15T07:05:52.000Z",
                        RunState::Succeeded,
                    ),
                    ran(
                        "remove",
                        "2026-09-15T07:05:52.000Z",
                        STOPPED_AT,
                        RunState::Cancelled,
                    ),
                    StepRow {
                        began_at: Some(CLEANUP_BEGAN_AT.to_owned()),
                        ..flow_runs::running("note", "run_note")
                    },
                    flow_runs::row(POST, StepLane::Pending),
                ],
            );
            held.cleanup_steps.insert(
                FLOW_RUN.to_owned(),
                vec!["note".to_owned(), POST.to_owned()],
            );
            let run = held.runs.get_mut(FLOW_RUN).unwrap();
            run.started_at = Some(STARTED_AT.to_owned());
            run.requested_at = STARTED_AT.to_owned();
            run.cancellation = Some(Cancellation {
                requested_at: STOPPED_AT.to_owned(),
                principal_id: Some(windows::CODEX.to_owned()),
                before_dispatch: false,
            });
            run.flow.as_mut().unwrap().stop = Some(FlowStop {
                cause: FlowStopCause::Cancellation,
                at: STOPPED_AT.to_owned(),
                command_id: None,
            });
            let mut entry = held.run_entry(FLOW_RUN, RunState::Running, "");
            entry.command_id = Some(flows::FLOW_ID.to_owned());
            held.history = vec![entry];
        }
        world
    }

    /// The menu's row of the flow's run.
    pub fn row(app: &support::Core) -> overcoil_app::core::MenuRunView {
        app.state()
            .menu
            .clone()
            .expect("the menu shows")
            .running
            .into_iter()
            .find(|row| row.run_id == FLOW_RUN)
            .expect("the flow runs")
    }

    /// Whether the row says its run is stopping, with its time so far.
    pub fn says_stopping(row: &overcoil_app::core::MenuRunView) -> bool {
        row.line
            .as_deref()
            .is_some_and(|line| line.starts_with("Stopping \u{b7} "))
    }

    /// Takes the stop back: the flow runs, at its third step.
    pub fn no_stop(world: &Rc<RefCell<World>>) {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(FLOW_RUN).unwrap();
        run.cancellation = None;
        run.flow.as_mut().unwrap().stop = None;
        let rows = held.step_rows.get_mut(FLOW_RUN).unwrap();
        rows[2].lane = StepLane::Active;
        rows[2].settled = None;
    }

    pub fn refreshed(world: &Rc<RefCell<World>>) -> support::Core {
        let mut app = support::core(world);
        app.dispatch(overcoil_app::core::Action::Refresh).unwrap();
        app
    }

    /// The page the window shows: the clean-up's page.
    pub fn cleanup_page(app: &support::Core) -> overcoil_app::core::DecisionPageView {
        app.state()
            .decision_window
            .clone()
            .map(|window| window.page)
            .expect("a page shows")
    }

    /// Settles the flow's clean-up steps as having run.
    pub fn cleaned_up(world: &Rc<RefCell<World>>) {
        let mut held = world.borrow_mut();
        for row in held.step_rows.get_mut(FLOW_RUN).unwrap() {
            if row.step == "note" || row.step == POST {
                *row = ran(
                    &row.step.clone(),
                    CLEANUP_BEGAN_AT,
                    STOPPED_AT,
                    RunState::Succeeded,
                );
            }
        }
    }
}

#[test]
fn a_stopping_flow_reads_stopping_and_opens_its_clean_up() {
    let world = helpers::world();
    let app = helpers::refreshed(&world);
    // The page waits for nothing: no window opened, no Needs you row, no badge.
    assert!(app.state().decision_window.is_none());
    assert!(support::waiting(&app).is_empty());
    let menu = app.state().menu.clone().unwrap();
    assert!(!menu.icon.needs_you);
    assert!(menu.needs_you.is_empty());
    let row = helpers::row(&app);
    assert!(helpers::says_stopping(&row), "{row:?}");
    assert_eq!(
        row.open,
        Action::OpenDecisions {
            page: Some(DecisionPage::Cleanup {
                run_id: helpers::FLOW_RUN.to_owned(),
            }),
        }
    );
}

#[test]
fn the_page_shows_the_stop_the_steps_and_the_clean_up() {
    let world = helpers::world();
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    let window = app.state().decision_window.clone().unwrap();
    assert_eq!(window.title, strings::STOPPING);
    assert!(window.position.is_none() && window.previous.is_none() && window.next.is_none());
    let page = helpers::cleanup_page(&app);
    // "Release · started <time> · Codex stopped it <when>".
    assert_eq!(
        support::words_of(&page.asked),
        "Release \u{b7} started  \u{b7} Codex stopped it "
    );
    assert_eq!(
        support::phrases(&page.asked),
        format!(
            "Release \u{b7} started {} \u{b7} Codex stopped it {}",
            helpers::STARTED_AT,
            helpers::STOPPED_AT
        )
    );
    assert_eq!(page.title, "Release is cleaning up");
    let DecisionBody::Cleanup { cleanup } = &page.body else {
        panic!("a clean-up page");
    };
    let lines: Vec<(&str, &str, StepLineMark)> = cleanup
        .steps
        .iter()
        .map(|line| (line.title.as_str(), line.state.as_str(), line.mark))
        .collect();
    assert_eq!(
        lines,
        vec![
            ("Build", "1m 12s", StepLineMark::Done),
            ("Deploy staging", "2m 40s", StepLineMark::Done),
            ("Smoke tests", strings::STEP_STOPPED, StepLineMark::Stopped),
        ]
    );
    assert_eq!(cleanup.cleanup_label, strings::CLEANUP_LABEL);
    let cleanup: Vec<(&str, &str, &str, StepLineMark)> = cleanup
        .cleanup
        .iter()
        .map(|line| {
            (
                line.number.as_str(),
                line.title.as_str(),
                line.state.as_str(),
                line.mark,
            )
        })
        .collect();
    assert_eq!(
        cleanup,
        vec![
            (
                "1",
                "Remove the staging deploy",
                "Running \u{b7} 12s",
                StepLineMark::Running
            ),
            ("2", "Post a note in #releases", "", StepLineMark::Ahead),
        ]
    );
    assert_eq!(
        page.footer,
        "Skipping stops the clean-up and ends Release now."
    );
    assert_eq!(page.dismiss.label, strings::LET_IT_CLEAN_UP);
    assert_eq!(page.dismiss.action, Action::DismissDecision);
    let decide = page.decide.expect("Skip clean-up");
    assert_eq!(decide.label, strings::SKIP_CLEANUP);
    assert_eq!(decide.action, Action::Decide);
    assert!(!decide.touch_id);
    crate::decision_window::helpers::no_straight_apostrophes(&app);
}

#[test]
fn a_step_routine_summary_and_who_stopped_it_read_as_the_runtime_says() {
    let world = helpers::world();
    {
        let mut held = world.borrow_mut();
        // The person stopped it from the app; `archive`'s routine reported a summary.
        let run = held.runs.get_mut(helpers::FLOW_RUN).unwrap();
        run.cancellation.as_mut().unwrap().principal_id = Some(helpers::APP.to_owned());
        let mut result = held.results.values().next().cloned().unwrap();
        result.run_id = "run_archive".to_owned();
        result.result = serde_json::json!({"summary": "3 files"})
            .as_object()
            .cloned();
        held.results.insert("run_archive".to_owned(), result);
    }
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    let page = helpers::cleanup_page(&app);
    assert!(
        support::words_of(&page.asked).ends_with(&format!(
            "{}{}",
            strings::SOURCE_SEPARATOR,
            strings::STOPPED_BY_YOU
        )),
        "{:?}",
        page.asked
    );
    let DecisionBody::Cleanup { cleanup } = &page.body else {
        panic!("a clean-up page");
    };
    assert_eq!(cleanup.steps[1].state, "3 files");

    // A withdrawn requester is the person's decision too.
    let world = helpers::world();
    {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(helpers::FLOW_RUN).unwrap();
        run.cancellation = None;
        let stop = run.flow.as_mut().unwrap().stop.as_mut().unwrap();
        stop.cause = overcoil_protocol::ops::FlowStopCause::RequesterWithdrawn;
    }
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    assert!(
        support::words_of(&helpers::cleanup_page(&app).asked).ends_with(strings::STOPPED_BY_YOU)
    );
}

#[test]
fn skip_clean_up_sends_the_decision_with_no_presence() {
    let world = helpers::world();
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    app.dispatch(Action::Decide).unwrap();
    let held = world.borrow();
    assert_eq!(held.skipped_cleanups, vec![helpers::FLOW_RUN.to_owned()]);
    // No challenge asked, no Touch ID dialog.
    assert!(held.challenges.is_empty());
    drop(held);
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );
    // The flow ended, so its row left Running, and with nothing waiting the window closes
    // itself.
    assert_eq!(app.state().decision_window, None);
    assert!(app.state().effects.contains(&Effect::CloseWindow {
        window: AppWindow::Decisions
    }));
    let menu = app.state().menu.clone().unwrap();
    assert!(
        menu.running
            .iter()
            .all(|row| row.run_id != helpers::FLOW_RUN)
    );
    let skipped: Vec<_> = world.borrow().step_rows[helpers::FLOW_RUN]
        .iter()
        .filter(|row| row.settled == Some(StepSettled::Skipped))
        .map(|row| row.step.clone())
        .collect();
    assert_eq!(skipped, vec!["note".to_owned(), helpers::POST.to_owned()]);
}

#[test]
fn a_refused_skip_stays_on_the_page_in_the_runtime_s_words() {
    let world = helpers::world();
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    world.borrow_mut().channel_refusal = Some(support::refusal(
        "integrity_lockdown",
        "Overcoil is in lockdown.",
    ));
    assert!(app.dispatch(Action::Decide).is_err());
    let page = helpers::cleanup_page(&app);
    assert!(matches!(page.stage, ApprovalStage::Failed { .. }));
    assert!(matches!(page.body, DecisionBody::Cleanup { .. }));
}

#[test]
fn let_it_clean_up_and_closing_decide_nothing() {
    let world = helpers::world();
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    // Let it clean up is the page's own close: it decides nothing and leaves nothing to show.
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(app.state().decision_window.is_none());
    assert!(app.state().effects.contains(&Effect::CloseWindow {
        window: AppWindow::Decisions
    }));
    app.dispatch(helpers::row(&app).open).unwrap();
    app.dispatch(Action::CloseDecisions).unwrap();
    assert!(app.state().decision_window.is_none());
    assert!(app.state().effects.contains(&Effect::CloseWindow {
        window: AppWindow::Decisions
    }));
    let held = world.borrow();
    assert!(held.skipped_cleanups.is_empty());
    assert!(held.challenges.is_empty());
    assert_eq!(held.runs[helpers::FLOW_RUN].state, RunState::Running);
}

#[test]
fn with_no_clean_up_left_the_row_opens_the_result() {
    let world = helpers::world();
    helpers::cleaned_up(&world);
    let mut app = helpers::refreshed(&world);
    let row = helpers::row(&app);
    // Still stopping, the flow settles its own end; its row opens its result.
    assert!(helpers::says_stopping(&row), "{row:?}");
    assert_eq!(
        row.open,
        Action::from(WindowAction::OpenResult {
            run_id: helpers::FLOW_RUN.to_owned(),
        })
    );
    let refused = app.dispatch(Action::OpenDecisions {
        page: Some(DecisionPage::Cleanup {
            run_id: helpers::FLOW_RUN.to_owned(),
        }),
    });
    assert!(matches!(refused, Err(ActionError::UnknownDecision(_))));
    // The result reads "Stopping" in place of "Running" too.
    app.dispatch(row.open).unwrap();
    let result = app.state().result_window.clone().expect("the result opens");
    assert_eq!(result.chip, strings::STOPPING);
}

/// Once the clean-up is done the page leaves, and with nothing waiting the window closes itself
/// on the timer's read, deciding nothing.
#[test]
fn the_page_leaves_once_the_clean_up_is_done_and_the_window_closes() {
    let world = helpers::world();
    let mut app = helpers::refreshed(&world);
    app.dispatch(helpers::row(&app).open).unwrap();
    helpers::cleaned_up(&world);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().decision_window, None);
    assert_eq!(
        app.state().effects,
        [Effect::CloseWindow {
            window: AppWindow::Decisions
        }]
    );
    assert!(world.borrow().skipped_cleanups.is_empty());
}

#[test]
fn a_flow_stopped_by_its_deadline_has_no_clean_up_page() {
    let world = helpers::world();
    {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(helpers::FLOW_RUN).unwrap();
        run.cancellation = None;
        run.flow.as_mut().unwrap().stop.as_mut().unwrap().cause =
            overcoil_protocol::ops::FlowStopCause::Deadline;
    }
    let app = helpers::refreshed(&world);
    let row = helpers::row(&app);
    assert!(helpers::says_stopping(&row), "{row:?}");
    assert!(matches!(row.open, Action::Window { .. }));
}

#[test]
fn a_flow_no_stop_reached_reads_its_step() {
    let world = helpers::world();
    helpers::no_stop(&world);
    let app = helpers::refreshed(&world);
    let row = helpers::row(&app);
    assert!(!helpers::says_stopping(&row), "{row:?}");
    assert!(
        row.line.clone().unwrap().starts_with("Step 3 of "),
        "{row:?}"
    );
    assert!(matches!(row.open, Action::Window { .. }));
}
