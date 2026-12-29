//! Stopping a run from the app (`spec/design/core-screens.md`, stopping a run) against the fake
//! runtime: a running row of the menu and a result under way offer Stop, which asks in place
//! first; Cancel sends nothing, and Stop sends `run.cancel` at once with no Touch ID, after which
//! the run reads "Stopping" with no Stop until it ends. A run that ended before the answer stops
//! nothing, a refusal is the result's line or the log's, and a flow the person stopped still
//! cleans up, its page naming the person.

use std::cell::RefCell;
use std::rc::Rc;

use crate::support::{self, Core, World};
use crate::windows::helpers::{act, refreshed, words_of, world};

use overcoil_app::core::{
    Action, ActionError, Effect, MenuRunView, ResultWindowView, RowIcon, WindowAction, strings,
};
use overcoil_protocol::ops::{CommandSummary, RunState};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// The run Deploy staging, which runs a command the catalogue doesn't list under the title
    /// its run was requested under.
    pub const DEPLOY: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6d1";
    /// When it started: a minute and 12 seconds before the samples' clock.
    pub const DEPLOY_STARTED: &str = "2026-09-15T07:59:48.000Z";

    /// Adds Deploy staging, running for a minute and 12 seconds, as the newest run.
    pub fn deploying(world: &Rc<RefCell<World>>) {
        let mut held = world.borrow_mut();
        let mut run = held.runs.values().next().unwrap().clone();
        run.run_id = DEPLOY.to_owned();
        run.state = RunState::Running;
        run.command = CommandSummary {
            id: "4d1c9a2e-7b3f-4e5a-9c8d-1f2e3a4b5c6d".to_owned(),
            title: Some("Deploy staging".to_owned()),
            ..run.command
        };
        run.started_at = Some(DEPLOY_STARTED.to_owned());
        run.ended_at = None;
        run.cancellation = None;
        let mut entry = held.run_entry(DEPLOY, RunState::Running, "");
        entry.command_id = Some(run.command.id.clone());
        held.runs.insert(DEPLOY.to_owned(), run);
        held.history.insert(0, entry);
    }

    /// The menu's row of `run_id` in Running.
    pub fn running_row(app: &Core, run_id: &str) -> Option<MenuRunView> {
        app.state()
            .menu
            .clone()
            .expect("the menu shows")
            .running
            .into_iter()
            .find(|row| row.run_id == run_id)
    }

    pub fn result(app: &Core) -> ResultWindowView {
        app.state().result_window.clone().expect("the result shows")
    }

    /// Ends Deploy staging as `state`, in its record and its history entry.
    pub fn ended(world: &Rc<RefCell<World>>, state: RunState) {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(DEPLOY).unwrap();
        run.state = state;
        run.ended_at = Some(support::NOW.to_owned());
        for entry in &mut held.history {
            if entry.run_id.as_deref() == Some(DEPLOY) {
                entry.state = state.as_str().to_owned();
            }
        }
    }

    /// A world where Deploy staging runs, and a core that has read it.
    pub fn running() -> (Rc<RefCell<World>>, Core) {
        let world = world();
        deploying(&world);
        let app = refreshed(&world);
        (world, app)
    }
}

use helpers::*;

/// A running row has Stop after its time, an icon button named and tipped "Stop" that asks for
/// no Touch ID; pressing it asks under the row and opens and closes nothing, and Cancel takes
/// the question away with nothing sent.
#[test]
fn a_running_row_asks_before_it_stops() {
    let (world, mut app) = running();
    let row = running_row(&app, DEPLOY).expect("Deploy staging runs");
    assert_eq!(row.title, "Deploy staging");
    assert_eq!(row.line.as_deref(), Some("1m 12s"));
    let stop = row.stop.expect("Stop");
    assert_eq!(stop.icon, RowIcon::Stop);
    assert_eq!(stop.label, strings::STOP_RUN);
    assert_eq!(stop.help, strings::STOP_RUN);
    assert!(!stop.touch_id && stop.hint.is_none() && !stop.off);
    assert_eq!(row.stop_question, None);

    app.dispatch(stop.action.unwrap()).unwrap();
    let effects = app.state().effects.clone();
    assert!(
        effects.iter().all(|effect| !matches!(
            effect,
            Effect::CloseMenu | Effect::RaiseWindow { .. } | Effect::AuthenticatePresence { .. }
        )),
        "{effects:?}"
    );
    assert!(app.state().menu.is_some(), "the menu stays");
    let question = running_row(&app, DEPLOY)
        .and_then(|row| row.stop_question)
        .expect("the question under the row");
    assert_eq!(question.title, "Stop Deploy staging?");
    assert_eq!(
        question.message,
        "Overcoil stops it now. What it already did stays done."
    );
    assert_eq!(question.confirm.label, strings::STOP_RUN);
    assert!(!question.confirm.touch_id && question.confirm.touch_id_label.is_none());
    assert_eq!(question.cancel.label, strings::CANCEL);
    assert_eq!(app.state().result_window, None, "no window opens");

    app.dispatch(question.cancel.action).unwrap();
    let row = running_row(&app, DEPLOY).unwrap();
    assert_eq!(row.stop_question, None);
    assert!(row.stop.is_some());
    assert!(world.borrow().cancels.is_empty(), "Cancel sends nothing");
    assert_eq!(
        app.dispatch(act(WindowAction::CancelStopRun)),
        Err(ActionError::NoStopRunQuestion)
    );
}

/// The question's Stop sends `run.cancel` for the run at once, with no challenge, dialog or
/// decision on the approval channel; the row then reads "Stopping" with no Stop until the run
/// ends, and the ended run is in Recent as the runtime says it ended.
#[test]
fn stop_cancels_the_run_with_no_touch_id_and_the_row_reads_stopping() {
    let (world, mut app) = running();
    app.dispatch(act(WindowAction::MenuStopRun {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    let effects = app.state().effects.clone();
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, Effect::AuthenticatePresence { .. })),
        "{effects:?}"
    );
    assert_eq!(world.borrow().cancels, vec![DEPLOY.to_owned()]);
    assert!(world.borrow().challenges.is_empty(), "no challenge");
    assert!(world.borrow().decisions.is_empty(), "no decision");

    let row = running_row(&app, DEPLOY).expect("still under way");
    assert_eq!(row.line.as_deref(), Some("Stopping \u{b7} 1m 12s"));
    assert_eq!(row.stop, None, "a stopping run has no Stop");
    assert_eq!(row.stop_question, None);
    assert_eq!(
        app.dispatch(act(WindowAction::MenuStopRun {
            run_id: DEPLOY.to_owned(),
        })),
        Err(ActionError::NotStoppable(DEPLOY.to_owned()))
    );

    ended(&world, RunState::Cancelled);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(running_row(&app, DEPLOY), None);
    let recent = app
        .state()
        .menu
        .clone()
        .unwrap()
        .recent
        .into_iter()
        .find(|row| row.run_id == DEPLOY)
        .expect("in Recent");
    assert_eq!(recent.word, strings::OUTCOME_CANCELLED);
}

/// A run that ended before the person answered stops nothing: the runtime says no stop was
/// needed, the question closes and the run shows how it ended. A run that ends while the question
/// asks takes the question with it.
#[test]
fn a_run_that_ended_meanwhile_stops_nothing() {
    let (world, mut app) = running();
    app.dispatch(act(WindowAction::MenuStopRun {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    ended(&world, RunState::Succeeded);
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    assert_eq!(world.borrow().cancels, vec![DEPLOY.to_owned()]);
    assert_eq!(
        world.borrow().runs[DEPLOY].state,
        RunState::Succeeded,
        "nothing stopped"
    );
    assert_eq!(running_row(&app, DEPLOY), None);
    assert_eq!(
        app.dispatch(act(WindowAction::ConfirmStopRun)),
        Err(ActionError::NoStopRunQuestion)
    );

    let (world, mut app) = running();
    app.dispatch(act(WindowAction::MenuStopRun {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    ended(&world, RunState::Failed);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        app.dispatch(act(WindowAction::ConfirmStopRun)),
        Err(ActionError::NoStopRunQuestion),
        "the question went with its run"
    );
    assert!(world.borrow().cancels.is_empty());
}

/// A result under way has Stop, a secondary button, before Done; pressing it asks above the
/// footer in its place, and the question's Stop stops the run, which then reads "Stopping" with
/// no Stop. A run that ended, or one waiting for the person, offers no Stop.
#[test]
fn a_result_under_way_asks_above_its_footer_before_it_stops() {
    let (world, mut app) = running();
    app.dispatch(act(WindowAction::OpenResult {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    let window = result(&app);
    assert!(window.running);
    let stop = window.stop.expect("Stop");
    assert_eq!(stop.label, strings::STOP_RUN);
    assert!(!stop.touch_id && !stop.off);
    assert_eq!(window.stop_question, None);

    app.dispatch(stop.action).unwrap();
    let window = result(&app);
    assert_eq!(
        window.stop, None,
        "the footer's Stop is hidden while it asks"
    );
    let question = window.stop_question.expect("the question");
    assert_eq!(question.title, "Stop Deploy staging?");
    assert_eq!(
        running_row(&app, DEPLOY).unwrap().stop_question,
        None,
        "the menu asks nothing"
    );

    app.dispatch(question.confirm.action).unwrap();
    assert_eq!(world.borrow().cancels, vec![DEPLOY.to_owned()]);
    let window = result(&app);
    assert_eq!(window.chip, strings::STOPPING);
    assert!(
        window.running,
        "the chip keeps its loader until the run ends"
    );
    assert_eq!(window.stop, None);
    assert_eq!(window.stop_question, None);
    assert_eq!(window.refusal, None);

    ended(&world, RunState::Cancelled);
    app.dispatch(Action::RefreshPending).unwrap();
    let window = result(&app);
    assert_eq!(window.chip, strings::OUTCOME_CANCELLED);
    assert_eq!(window.stop, None);
    assert_eq!(
        app.dispatch(act(WindowAction::ResultStopRun)),
        Err(ActionError::NotStoppable(DEPLOY.to_owned()))
    );

    // Cancel and closing the window each take the question away with nothing sent.
    let (world, mut app) = running();
    app.dispatch(act(WindowAction::OpenResult {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::ResultStopRun)).unwrap();
    app.dispatch(act(WindowAction::CancelStopRun)).unwrap();
    assert!(result(&app).stop.is_some());
    app.dispatch(act(WindowAction::ResultStopRun)).unwrap();
    app.dispatch(act(WindowAction::CloseResult)).unwrap();
    assert_eq!(
        app.dispatch(act(WindowAction::ConfirmStopRun)),
        Err(ActionError::NoStopRunQuestion)
    );
    assert!(world.borrow().cancels.is_empty());
}

/// A refusal is the result's line in the runtime's words, and in the menu, which has no line, a
/// line in the log; either way the question closes.
#[test]
fn a_refusal_is_the_results_line_or_the_logs() {
    let (world, mut app) = running();
    world.borrow_mut().cancel_refusal =
        Some(support::refusal("run_not_found", "No run has that ID."));
    app.dispatch(act(WindowAction::OpenResult {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::ResultStopRun)).unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    let window = result(&app);
    assert_eq!(window.refusal.as_deref(), Some("No run has that ID."));
    assert_eq!(window.stop_question, None);

    app.dispatch(act(WindowAction::MenuStopRun {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    let effects = app.state().effects.clone();
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Log { line } if line.contains(DEPLOY) && line.contains("run_not_found")
        )),
        "{effects:?}"
    );
    assert_eq!(running_row(&app, DEPLOY).unwrap().stop_question, None);
}

/// A flow the person stops still cleans up: its row reads "Stopping" and opens Skip clean-up,
/// whose line names the person, the app principal `client.list` never lists.
#[test]
fn a_flow_the_person_stops_cleans_up_and_names_the_person() {
    use crate::cleanup::helpers as cleanup;
    let world = cleanup::world();
    {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(cleanup::FLOW_RUN).unwrap();
        run.cancellation = None;
        run.flow.as_mut().unwrap().stop = None;
        // `client.list` lists no app principal, as the runtime's never does.
        held.clients = held.clients.take().map(|clients| {
            clients
                .into_iter()
                .filter(|client| client.principal_id != cleanup::APP)
                .collect()
        });
    }
    let mut app = cleanup::refreshed(&world);
    let row = cleanup::row(&app);
    assert!(!cleanup::says_stopping(&row), "{row:?}");
    app.dispatch(row.stop.expect("Stop").action.unwrap())
        .unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    assert_eq!(world.borrow().cancels, vec![cleanup::FLOW_RUN.to_owned()]);
    assert!(
        world.borrow().skipped_cleanups.is_empty(),
        "the clean-up runs"
    );

    let row = cleanup::row(&app);
    assert!(cleanup::says_stopping(&row), "{row:?}");
    assert_eq!(row.stop, None);
    app.dispatch(row.open).unwrap();
    let page = cleanup::cleanup_page(&app);
    assert!(
        words_of(&page.asked).contains(strings::STOPPED_BY_YOU),
        "{}",
        words_of(&page.asked)
    );

    // From a runtime that lists no clients, nothing says who the unlisted principal is.
    world.borrow_mut().unserved.insert("client.list".to_owned());
    let mut app = cleanup::refreshed(&world);
    app.dispatch(cleanup::row(&app).open).unwrap();
    let asked = words_of(&cleanup::cleanup_page(&app).asked);
    assert!(
        asked.contains(strings::STOPPED_BY_NOBODY_KNOWN)
            && !asked.contains(strings::STOPPED_BY_YOU),
        "{asked}"
    );
}

/// The canvas's samples: the menu with Deploy staging running and with its question open, and
/// the result under way with its question open, as the shell's snapshots draw them.
#[test]
fn samples() {
    use crate::canvas_engine::samples::titled;
    use crate::decision_window::helpers as decisions;
    let world = world();
    crate::schedules_window::helpers::canvas(&world);
    decisions::proposed(&world);
    decisions::naming_secret(&world, "ga_api_key");
    titled(&world, "Fetch Slack feedback", None);
    deploying(&world);
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).unwrap();
    assert!(running_row(&app, DEPLOY).unwrap().stop.is_some());
    support::record_screen("engine-menu-stop", &app);
    app.dispatch(act(WindowAction::MenuStopRun {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    assert!(running_row(&app, DEPLOY).unwrap().stop_question.is_some());
    support::record_screen("engine-menu-stop-question", &app);
    crate::decision_window::helpers::no_straight_apostrophes(&app);

    // Menu Running Row: a flow with its step beside a command that isn't one.
    let world = crate::cleanup::helpers::world();
    crate::cleanup::helpers::no_stop(&world);
    deploying(&world);
    let app = refreshed(&world);
    let lines: Vec<Option<String>> = app
        .state()
        .menu
        .clone()
        .unwrap()
        .running
        .into_iter()
        .map(|row| row.line)
        .collect();
    assert_eq!(
        lines,
        [
            Some("1m 12s".to_owned()),
            Some("Step 3 of 5 \u{b7} 59m".to_owned())
        ]
    );
    support::record_screen("engine-menu-running-row", &app);

    let (_, mut app) = running();
    app.dispatch(act(WindowAction::OpenResult {
        run_id: DEPLOY.to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::ResultStopRun)).unwrap();
    assert!(result(&app).stop_question.is_some());
    support::record_screen("engine-result-stop-question", &app);
}

/// A run an agent started and the person stopped from its result is in Recent once, on the grey
/// cross with when it ended and the agent's name, no word saying it stopped, and its result keeps
/// saying who stopped it. Run again in that result, which sits where Stop sat, starts a run of the
/// person's own that the window follows; stopped too, it is a second row, "manually" on the grey
/// cross, beside the agent's: two runs, never one run twice.
#[test]
fn a_stopped_run_is_in_recent_once_and_run_again_is_a_run_of_its_own() {
    use crate::windows::refusals::asked_by;
    use overcoil_app::core::Tone;
    use overcoil_protocol::ops::ClientKind;
    const CLAUDE: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6c2";
    let world = world();
    crate::windows::helpers::approved_automatic(&world);
    let first = {
        let mut held = world.borrow_mut();
        let run_id = held.runs.keys().next().unwrap().clone();
        let run = held.runs.get_mut(&run_id).unwrap();
        run.state = RunState::Running;
        run.started_at = Some(DEPLOY_STARTED.to_owned());
        run.ended_at = None;
        run.cancellation = None;
        run.requested_by = asked_by(ClientKind::Mcp, "claude-code", CLAUDE);
        held.history = vec![held.run_entry(&run_id, RunState::Running, "")];
        run_id
    };
    let (clock, now) = crate::waits::helpers::hand_clock();
    let mut app = support::core_with_clock(&world, clock);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).ok();
    let stop_from_result = |app: &mut Core, world: &Rc<RefCell<World>>, run_id: &str| {
        app.dispatch(act(WindowAction::ResultStopRun)).unwrap();
        app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(run_id).unwrap();
        run.state = RunState::Cancelled;
        run.ended_at = Some(support::NOW.to_owned());
        for entry in &mut held.history {
            if entry.run_id.as_deref() == Some(run_id) {
                entry.state = RunState::Cancelled.as_str().to_owned();
            }
        }
        drop(held);
        app.dispatch(Action::RefreshPending).unwrap();
    };
    let recent = |app: &Core| -> Vec<(String, Tone, String)> {
        app.state()
            .menu
            .clone()
            .unwrap()
            .recent
            .into_iter()
            .map(|row| (row.run_id, row.tone, words_of(&row.line)))
            .collect()
    };
    let stopped = |who: &str| format!("<time>{}{who}", strings::SOURCE_SEPARATOR);

    app.dispatch(act(WindowAction::OpenResult {
        run_id: first.clone(),
    }))
    .unwrap();
    stop_from_result(&mut app, &world, &first);
    assert_eq!(
        recent(&app),
        vec![(first.clone(), Tone::Neutral, stopped("Claude Code"))],
        "the stopped run is in Recent once"
    );
    assert!(running_row(&app, &first).is_none());
    let window = result(&app);
    assert_eq!(window.chip, strings::OUTCOME_CANCELLED);
    let again = window.run_again.expect("Run again where Stop was");

    // Run again starts the person's own run, which the window follows; the runtime lists it. It
    // sits where Stop sat, so it takes a press only once its first second has passed.
    now.fetch_add(1000, std::sync::atomic::Ordering::SeqCst);
    world.borrow_mut().request_state = Some(RunState::Running);
    app.dispatch(again.action).unwrap();
    let second = crate::run_again::helpers::requested(&world, &first);
    {
        let mut held = world.borrow_mut();
        // The fake makes the new run from the first one's record; it has no cancellation yet.
        let run = held.runs.get_mut(&second).unwrap();
        run.started_at = Some(DEPLOY_STARTED.to_owned());
        run.cancellation = None;
        let entry = held.run_entry(&second, RunState::Running, "");
        held.history.insert(0, entry);
    }
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        result(&app).run_id,
        second,
        "the window follows the new run"
    );
    stop_from_result(&mut app, &world, &second);
    assert_eq!(
        recent(&app),
        vec![
            (second, Tone::Neutral, stopped(strings::WHO_LINE_MANUALLY)),
            (first, Tone::Neutral, stopped("Claude Code")),
        ]
    );
}
