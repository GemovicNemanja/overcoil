//! A command's runs on its row in the Commands window (`spec/design/core-screens.md`, the Commands
//! window): Run's loader from the press until the answer, the line and Stop while a run is under
//! way whoever started it, a flow's step, one waiting for a free place or for the person, the
//! question Stop asks under the row, and how a run that ended says so for six seconds on a clock
//! moved by hand.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::commands_run::helpers::{command_id, press_run, row, run_action};
use crate::support::{self, Core, World};
use crate::waits::helpers::hand_clock;
use crate::windows::helpers::{act, approved_automatic, world};

use overcoil_app::core::{
    Action, ActionError, CommandRunMark, Effect, RowIcon, RunningSurface, WindowAction, strings,
};
use overcoil_protocol::ops::{OperationName, RequesterKind, ReviewState, RunState};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const FIRST: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6e1";
    pub const SECOND: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6e2";
    /// Twelve seconds before the fakes' clock.
    pub const STARTED: &str = "2026-09-15T08:00:48.000Z";

    /// Adds a run of the example command in `state` as the newest, asked for by a schedule and
    /// started twelve seconds ago when it runs.
    pub fn add(world: &Rc<RefCell<World>>, run_id: &str, state: RunState) {
        let mut held = world.borrow_mut();
        let mut run = held.runs.values().next().unwrap().clone();
        run.run_id = run_id.to_owned();
        run.command.id = held.commands[0].core.id.clone().unwrap();
        run.requested_by.kind = RequesterKind::Schedule;
        run.state = state;
        run.started_at = (state == RunState::Running).then(|| STARTED.to_owned());
        run.ended_at = None;
        run.cancellation = None;
        run.parent = None;
        let entry = held.run_entry(run_id, state, "");
        held.runs.insert(run_id.to_owned(), run);
        held.history.insert(0, entry);
    }

    /// Adds a run as `add` does, of the command `command_id`.
    pub fn add_of(world: &Rc<RefCell<World>>, command_id: &str, run_id: &str, state: RunState) {
        add(world, run_id, state);
        let mut held = world.borrow_mut();
        held.runs.get_mut(run_id).unwrap().command.id = command_id.to_owned();
        held.history[0].command_id = Some(command_id.to_owned());
    }

    /// Moves a run to `state`, ended at `ended_at` when that is given.
    pub fn becomes(
        world: &Rc<RefCell<World>>,
        run_id: &str,
        state: RunState,
        ended_at: Option<&str>,
    ) {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(run_id).unwrap();
        run.state = state;
        run.ended_at = ended_at.map(str::to_owned);
        for entry in &mut held.history {
            if entry.run_id.as_deref() == Some(run_id) {
                entry.state = state.as_str().to_owned();
            }
        }
    }

    /// The Commands window over the example command, approved and automatic, on a clock moved by
    /// hand.
    pub fn opened(world: &Rc<RefCell<World>>) -> (Core, Arc<AtomicI64>) {
        approved_automatic(world);
        let (clock, now) = hand_clock();
        let mut app = support::core_with_clock(world, clock);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
        (app, now)
    }

    /// What the row says of a run: its mark and words.
    pub fn says(app: &Core) -> Option<(CommandRunMark, String)> {
        row(app).run_line.map(|line| (line.mark, line.words))
    }

    pub fn said(mark: CommandRunMark, words: &str) -> Option<(CommandRunMark, String)> {
        Some((mark, words.to_owned()))
    }

    pub fn icon(app: &Core) -> RowIcon {
        row(app).run.expect("the row has Run's place").icon
    }

    /// The surfaces that show a running time, each with how long until one changes.
    pub fn changes_in(app: &Core, now: &AtomicI64) -> Vec<(RunningSurface, i64)> {
        let now = now.load(Ordering::SeqCst);
        app.state()
            .running_times
            .iter()
            .map(|time| (time.surface, time.changes_at - now))
            .collect()
    }

    pub fn asks_to_end(app: &Core) -> bool {
        app.state()
            .effects
            .contains(&Effect::EndRunShownAfter { ms: 6000 })
    }
}

use helpers::*;

/// The press alone sends nothing: the button turns to the loader, takes no second press, and the
/// request goes with the shell's answer, once. The answer brings the button back.
#[test]
fn run_shows_its_loader_before_the_runtime_answers() {
    let world = world();
    world.borrow_mut().request_state = Some(RunState::Queued);
    let (mut app, _) = opened(&world);
    let line = row(&app).line;
    let press = run_action(&app);
    app.dispatch(press.clone()).unwrap();
    let asked =
        |world: &Rc<RefCell<World>>| world.borrow().calls_of(OperationName::RunRequest).len();
    assert_eq!(asked(&world), 0, "drawn before the runtime is asked");
    let starting = row(&app).run.unwrap();
    assert_eq!(starting.icon, RowIcon::Starting);
    assert_eq!(starting.action, None);
    assert_eq!(starting.label, strings::COMMANDS_WINDOW_RUN);
    assert_eq!(row(&app).line, line, "the row's own line stays");
    assert_eq!(says(&app), None);

    let id = command_id(&world);
    assert_eq!(
        app.dispatch(press),
        Err(ActionError::NotRunnable(id.clone())),
        "no second press"
    );
    // A timer's read in between leaves the loader.
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(icon(&app), RowIcon::Starting);

    let send = act(WindowAction::CommandsSendRun {
        command_id: id.clone(),
    });
    app.dispatch(send.clone()).unwrap();
    assert_eq!(asked(&world), 1);
    assert_eq!(icon(&app), RowIcon::Run);
    assert_eq!(app.dispatch(send), Err(ActionError::NotRunnable(id)));
    assert_eq!(asked(&world), 1, "one press, one request");
}

/// A refusal keeps the window's line and brings Run back, and so does a core mended after a
/// panic, whose shell may never answer.
#[test]
fn a_refused_or_interrupted_press_brings_run_back() {
    let world = world();
    world.borrow_mut().request_state = Some(RunState::Queued);
    let (mut app, _) = opened(&world);
    world.borrow_mut().refusals.insert(
        "run.request".to_owned(),
        support::refusal("integrity_lockdown", "Overcoil is locked."),
    );
    let press = run_action(&app);
    press_run(&mut app, press.clone());
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(window.refusal.as_deref(), Some("Overcoil is locked."));
    assert_eq!(icon(&app), RowIcon::Run);
    assert_eq!(says(&app), None);

    app.dispatch(press).unwrap();
    assert_eq!(icon(&app), RowIcon::Starting);
    app.recover();
    assert_eq!(icon(&app), RowIcon::Run);
}

/// Whoever started it, a run under way is the row's line, its time counted to the core's clock,
/// with Stop in Run's place; the row's own line stays beside it.
#[test]
fn a_run_under_way_is_the_rows_line_with_stop() {
    let world = world();
    let (mut app, now) = opened(&world);
    let own = row(&app).line;
    add(&world, FIRST, RunState::Queued);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Waiting, "Waiting to start")
    );
    assert_eq!(icon(&app), RowIcon::Stop);

    world.borrow_mut().runs.get_mut(FIRST).unwrap().started_at = Some(STARTED.to_owned());
    becomes(&world, FIRST, RunState::Running, None);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 12s")
    );
    assert_eq!(row(&app).line, own);
    assert_eq!(row(&app).run_line.unwrap().open, None);
    let stop = row(&app).run.unwrap();
    assert_eq!(stop.icon, RowIcon::Stop);
    assert_eq!(stop.help, strings::STOP_RUN);
    assert!(!stop.touch_id && !stop.off);

    now.fetch_add(2000, Ordering::SeqCst);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 14s")
    );
}

/// The window says what runs as it opens, before the timer reads again.
#[test]
fn the_window_opens_on_what_runs_now() {
    let world = world();
    approved_automatic(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    add(&world, FIRST, RunState::Running);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 12s")
    );
}

/// A run that waits for the person leaves the row as it is, and shows once it starts.
#[test]
fn a_run_waiting_for_the_person_shows_only_once_it_starts() {
    let world = world();
    let (mut app, _) = opened(&world);
    add(&world, FIRST, RunState::AwaitingConfirmation);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(says(&app), None);
    assert_eq!(icon(&app), RowIcon::Run);
    world.borrow_mut().runs.get_mut(FIRST).unwrap().started_at = Some(STARTED.to_owned());
    becomes(&world, FIRST, RunState::Running, None);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 12s")
    );

    // One the person declined never ran, so its row says nothing.
    add(&world, SECOND, RunState::AwaitingConfirmation);
    becomes(&world, FIRST, RunState::AwaitingConfirmation, None);
    app.dispatch(Action::RefreshPending).unwrap();
    becomes(&world, SECOND, RunState::Rejected, Some(support::NOW));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(says(&app), None);
    assert!(!asks_to_end(&app));
}

/// A flow's row says its place among its steps before its time.
#[test]
fn a_flows_row_says_its_step() {
    use crate::cleanup::helpers as flow;
    let world = flow::world();
    flow::no_stop(&world);
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let menu = flow::row(&app).line.unwrap();
    let shown = app
        .state()
        .commands_window
        .clone()
        .unwrap()
        .folders
        .into_iter()
        .flat_map(|folder| folder.rows)
        .find_map(|row| row.run_line)
        .expect("the flow's row says it runs");
    assert_eq!(shown.mark, CommandRunMark::Running);
    assert!(menu.starts_with("Step 3 of "), "{menu}");
    assert_eq!(
        shown.words,
        format!("Running \u{b7} {}", menu.replacen("Step", "step", 1))
    );
}

/// With two runs of the command under way the row shows the newest, and Stop asks about that one
/// under the row; the menu asks nothing. Cancel sends nothing; Stop sends `run.cancel` for it with
/// no Touch ID, and the row then reads "Stopping" with its Stop off.
#[test]
fn stop_asks_under_the_row_and_stops_the_newest() {
    let world = world();
    let (mut app, _) = opened(&world);
    add(&world, FIRST, RunState::Running);
    add(&world, SECOND, RunState::Running);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(row(&app).run_line.unwrap().run_id, SECOND);
    let press = row(&app).run.unwrap().action.unwrap();
    app.dispatch(press.clone()).unwrap();
    let question = row(&app).stop_question.expect("the question");
    assert!(question.title.starts_with("Stop "), "{}", question.title);
    assert_eq!(question.message, strings::STOP_RUN_MESSAGE);
    assert!(!question.confirm.touch_id);
    let menu = app.state().menu.clone().unwrap();
    assert!(menu.running.iter().all(|row| row.stop_question.is_none()));
    app.dispatch(question.cancel.action).unwrap();
    assert_eq!(row(&app).stop_question, None);
    assert!(world.borrow().cancels.is_empty());

    app.dispatch(press).unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    assert_eq!(world.borrow().cancels, vec![SECOND.to_owned()]);
    assert!(world.borrow().challenges.is_empty());
    assert_eq!(
        says(&app),
        said(CommandRunMark::Stopping, "Stopping \u{b7} 12s")
    );
    let stop = row(&app).run.unwrap();
    assert_eq!(stop.icon, RowIcon::Stop, "the place is kept");
    assert_eq!(stop.action, None);
    assert_eq!(stop.help, strings::STOPPING);
    assert_eq!(row(&app).stop_question, None);

    // Once it ends, the earlier run is the one under way.
    becomes(&world, SECOND, RunState::Cancelled, Some(support::NOW));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(row(&app).run_line.unwrap().run_id, FIRST);
}

/// A run still waiting for a free place stops too, before it starts; a refusal is the window's
/// line; and the question goes with its window and with its run.
#[test]
fn stop_reaches_a_waiting_run_and_a_refusal_is_the_windows_line() {
    let world = world();
    let (mut app, _) = opened(&world);
    add(&world, FIRST, RunState::Queued);
    app.dispatch(Action::RefreshPending).unwrap();
    let stop = act(WindowAction::CommandsStopRun {
        run_id: FIRST.to_owned(),
    });
    world.borrow_mut().cancel_refusal =
        Some(support::refusal("run_not_found", "No run has that ID."));
    app.dispatch(stop.clone()).unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(window.refusal.as_deref(), Some("No run has that ID."));
    assert_eq!(row(&app).stop_question, None);
    world.borrow_mut().cancel_refusal = None;

    app.dispatch(stop.clone()).unwrap();
    app.dispatch(act(WindowAction::CloseCommandsWindow))
        .unwrap();
    assert_eq!(
        app.dispatch(act(WindowAction::ConfirmStopRun)),
        Err(ActionError::NoStopRunQuestion)
    );
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    app.dispatch(stop.clone()).unwrap();
    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap();
    assert_eq!(says(&app), said(CommandRunMark::Stopped, "Cancelled"));
    assert_eq!(icon(&app), RowIcon::Run);
    assert_eq!(
        app.dispatch(stop),
        Err(ActionError::NotStoppable(FIRST.to_owned()))
    );
}

/// A run that ends while the window is open says how for six seconds by the core's clock and not
/// a millisecond longer, its line opening its result; then the row reads as before. The core asks
/// the shell once to read again then, and its answer keeps the notice.
#[test]
fn an_ended_run_says_how_for_six_seconds() {
    for (state, mark, words) in [
        (
            RunState::Succeeded,
            CommandRunMark::Finished,
            "Finished \u{b7} took 7s",
        ),
        (RunState::Failed, CommandRunMark::Failed, "Failed"),
        (RunState::TimedOut, CommandRunMark::Failed, "Timed out"),
        (RunState::Cancelled, CommandRunMark::Stopped, "Cancelled"),
    ] {
        let world = world();
        let (mut app, now) = opened(&world);
        add(&world, FIRST, RunState::Running);
        app.dispatch(Action::RefreshPending).unwrap();
        assert!(!asks_to_end(&app));
        becomes(&world, FIRST, state, Some("2026-09-15T08:00:55.000Z"));
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(says(&app), said(mark, words));
        assert!(asks_to_end(&app));
        assert_eq!(icon(&app), RowIcon::Run, "Run is back at once");

        now.fetch_add(5999, Ordering::SeqCst);
        app.dispatch(Action::RunEndShown).unwrap();
        assert_eq!(says(&app), said(mark, words));
        assert!(!asks_to_end(&app), "asked once");
        let open = row(&app).run_line.unwrap().open.unwrap();
        now.fetch_add(1, Ordering::SeqCst);
        app.dispatch(Action::RunEndShown).unwrap();
        assert_eq!(says(&app), None);
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(says(&app), None, "never again");

        app.dispatch(open).unwrap();
        assert_eq!(app.state().result_window.clone().unwrap().run_id, FIRST);
    }
}

/// A run too quick for the timer to see under way still says it finished, while one that ended
/// before the window opened, or while it was closed, says nothing.
#[test]
fn only_ends_while_the_window_is_open_are_said() {
    let world = world();
    let (mut app, _) = opened(&world);
    assert_eq!(says(&app), None, "the example's run ended before");
    add(&world, FIRST, RunState::Running);
    becomes(&world, FIRST, RunState::Succeeded, Some(support::NOW));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Finished, "Finished \u{b7} took 12s")
    );
    app.dispatch(act(WindowAction::CloseCommandsWindow))
        .unwrap();
    add(&world, SECOND, RunState::Running);
    becomes(&world, SECOND, RunState::Failed, Some(support::NOW));
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(!asks_to_end(&app));
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    assert_eq!(says(&app), None);
}

/// A version waiting for approval keeps Review and Archive while an earlier version's run is
/// under way: its line says the run, and only the menu stops it.
#[test]
fn a_waiting_versions_row_keeps_review_beside_the_runs_line() {
    let world = world();
    let (mut app, _) = opened(&world);
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::NeedsReview);
        held.command_mut().0.core.needs_approval = Some(true);
    }
    add(&world, FIRST, RunState::Running);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 12s")
    );
    let shown = row(&app);
    assert!(shown.review.is_some());
    assert_eq!(shown.run, None);
    assert_eq!(shown.stop_question, None);
}

/// The running times count each second from the start times the core holds: the snapshot names the
/// instant they change, aligned to the run's own second, `CountRunning` then says every surface's
/// next second, and none of it calls the runtime. Counted at each instant named, no number is
/// skipped or said twice.
#[test]
fn running_times_count_each_second_with_no_call_to_the_runtime() {
    use RunningSurface::{Commands, Menu, Result};
    let world = world();
    let (mut app, now) = opened(&world);
    assert_eq!(changes_in(&app, &now), []);
    add(&world, FIRST, RunState::Running);
    // The timer's read falls 300 ms into the run's second.
    now.fetch_add(300, Ordering::SeqCst);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(changes_in(&app, &now), [(Menu, 700), (Commands, 700)]);
    app.dispatch(act(WindowAction::OpenResult {
        run_id: FIRST.to_owned(),
    }))
    .unwrap();
    assert_eq!(
        changes_in(&app, &now),
        [(Menu, 700), (Commands, 700), (Result, 700)]
    );

    let calls = world.borrow().calls.len();
    // The first clears the opening's effects from the snapshot.
    app.dispatch(Action::CountRunning).unwrap();
    let revision = app.revision();
    app.dispatch(Action::CountRunning).unwrap();
    assert_eq!(app.revision(), revision, "the same second says nothing new");
    let mut said_in_turn = Vec::new();
    for _ in 0..3 {
        let wait = changes_in(&app, &now)[0].1;
        now.fetch_add(wait, Ordering::SeqCst);
        app.dispatch(Action::CountRunning).unwrap();
        assert!(app.state().effects.is_empty());
        assert_eq!(changes_in(&app, &now)[0], (Menu, 1000));
        let words = row(&app).run_line.unwrap().words;
        let seconds = words.rsplit(' ').next().unwrap().to_owned();
        let menu = app.state().menu.clone().unwrap().running[0].line.clone();
        assert_eq!(menu.as_deref(), Some(seconds.as_str()));
        let result = app.state().result_window.clone().unwrap();
        assert!(
            crate::windows::helpers::words_of(&result.line).ends_with(&seconds),
            "{result:?}"
        );
        said_in_turn.push(seconds);
    }
    assert_eq!(said_in_turn, ["13s", "14s", "15s"]);
    assert_eq!(world.borrow().calls.len(), calls, "nothing is read");
}

/// From an hour on the words change with the minute, so the next change is a minute's.
#[test]
fn an_hours_run_changes_by_the_minute() {
    let world = world();
    let (mut app, now) = opened(&world);
    add(&world, FIRST, RunState::Running);
    now.fetch_add(3_600_000 - 12_000 + 5_000, Ordering::SeqCst);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 1h")
    );
    assert_eq!(changes_in(&app, &now)[0].1, 55_000);
}

/// With two runs the first to complete a second is the one named. A run that waits, one that
/// ended and a closed window name nothing, so nothing counts for them, and a count leaves the
/// notice and a press under way as they are.
#[test]
fn counting_names_only_what_shows_a_running_time() {
    use RunningSurface::{Commands, Menu};
    let world = world();
    let (mut app, now) = opened(&world);
    add(&world, FIRST, RunState::Queued);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(changes_in(&app, &now), []);
    world.borrow_mut().runs.get_mut(FIRST).unwrap().started_at = Some(STARTED.to_owned());
    becomes(&world, FIRST, RunState::Running, None);
    add(&world, SECOND, RunState::Running);
    world.borrow_mut().runs.get_mut(SECOND).unwrap().started_at =
        Some("2026-09-15T08:00:50.400Z".to_owned());
    app.dispatch(Action::RefreshPending).unwrap();
    // The menu shows both runs, the row the newest alone.
    assert_eq!(changes_in(&app, &now), [(Menu, 400), (Commands, 400)]);
    becomes(&world, SECOND, RunState::Succeeded, Some(support::NOW));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(changes_in(&app, &now), [(Menu, 1000), (Commands, 1000)]);
    app.dispatch(act(WindowAction::CloseCommandsWindow))
        .unwrap();
    assert_eq!(changes_in(&app, &now), [(Menu, 1000)]);
    becomes(&world, FIRST, RunState::Failed, Some(support::NOW));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(changes_in(&app, &now), []);

    app.dispatch(act(WindowAction::ConfirmStopRun)).unwrap_err();
    let notice = app.state().notice.clone();
    assert!(notice.is_some());
    app.dispatch(Action::CountRunning).unwrap();
    assert_eq!(app.state().notice, notice);
}
