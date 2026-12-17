//! Run again on a result window (`spec/design/core-screens.md`, run result): the window follows
//! the run it asked for. A run that starts at once shows in the same window straight away, as
//! running with its elapsed time, no output panel until it writes some and no Run again, and then
//! as its result once it ends. A run that waits for Touch ID is followed only once the person
//! confirms it; declined, the window keeps the run it showed.

use crate::decision_window::helpers::presence;
use crate::support;
use crate::windows::helpers::{Ending, act, end_run, refreshed, words_of, world};

use overcoil_app::core::{Action, DecisionPage, Effect, WindowAction, strings};
use overcoil_protocol::ops::RunState;
use support::{Core, World};

use std::cell::RefCell;
use std::rc::Rc;

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A core whose result window shows the example run, which failed.
    pub fn showing_a_failed_run(world: &Rc<RefCell<World>>) -> (Core, String) {
        end_run(
            world,
            &Ending {
                state: RunState::Failed,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 14,
                exit_code: 1,
                report: None,
                lines: &[("stderr", "boom")],
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = refreshed(world);
        app.dispatch(act(WindowAction::OpenResult {
            run_id: run_id.clone(),
        }))
        .unwrap();
        (app, run_id)
    }

    /// The run `run.request` made last: the one whose ID isn't `before`.
    pub fn requested(world: &Rc<RefCell<World>>, before: &str) -> String {
        world
            .borrow()
            .runs
            .keys()
            .find(|run_id| *run_id != before)
            .unwrap()
            .clone()
    }

    pub fn result_window(app: &Core) -> overcoil_app::core::ResultWindowView {
        app.state().result_window.clone().unwrap()
    }

    pub fn shown(app: &Core) -> String {
        app.state().result_window.clone().unwrap().run_id
    }
}

use helpers::*;

/// A run that starts at once: the window shows it at once, running with its elapsed time and the
/// loader in its chip, nothing to run again or fix, and no output panel until it writes. Once it
/// ends, the timer's read shows its result.
#[test]
fn run_again_follows_a_run_that_starts_at_once() {
    let world = world();
    crate::windows::helpers::approved_automatic(&world);
    let (mut app, old) = showing_a_failed_run(&world);
    world.borrow_mut().request_state = Some(RunState::Running);
    app.dispatch(act(WindowAction::ResultRunAgain)).unwrap();
    let new = requested(&world, &old);
    assert_eq!(shown(&app), new, "the window follows the new run");

    // Started a minute and 12 seconds before the fakes' clock, with nothing written yet.
    world.borrow_mut().runs.get_mut(&new).unwrap().started_at =
        Some("2026-09-15T07:59:48.000Z".to_owned());
    app.dispatch(Action::RefreshPending).unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.run_id, new);
    assert_eq!(window.chip, strings::OUTCOME_RUNNING);
    assert!(window.running, "the chip takes the loader");
    assert!(
        words_of(&window.line).ends_with(&strings::short_duration(72)),
        "{}",
        words_of(&window.line)
    );
    assert_eq!(window.output, None, "no output panel before any output");
    assert_eq!(window.run_again, None);
    assert_eq!(window.fix_with, None);
    assert_eq!(window.refusal, None);
    support::record_screen("engine-result-running", &app);

    // What it writes shows as it arrives.
    {
        let mut held = world.borrow_mut();
        let chunk = held.outputs[&old][0].clone();
        held.outputs.insert(new.clone(), vec![chunk]);
    }
    app.dispatch(Action::RefreshPending).unwrap();
    let output = app.state().result_window.clone().unwrap().output;
    assert_eq!(output.unwrap().lines.len(), 1);

    // Ended, it is a result like any other.
    {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(&new).unwrap();
        run.state = RunState::Succeeded;
        run.ended_at = Some("2026-09-15T08:00:30.000Z".to_owned());
    }
    app.dispatch(Action::RefreshPending).unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.run_id, new);
    assert_eq!(window.chip, strings::OUTCOME_FINISHED);
    assert!(!window.running);
    assert!(window.run_again.is_some());
}

/// A run that waits for Touch ID opens its page; the window keeps the run it showed until the
/// person confirms, then follows the new one.
#[test]
fn run_again_follows_a_touch_id_run_once_it_is_confirmed() {
    let world = world();
    let (mut app, old) = showing_a_failed_run(&world);
    {
        let mut held = world.borrow_mut();
        held.request_state = Some(RunState::AwaitingConfirmation);
        held.request_waits = Some(support::Waits {
            policy: "confirm",
            target: serde_json::Value::Null,
            fingerprint: support::FINGERPRINT.to_owned(),
        });
    }
    app.dispatch(act(WindowAction::ResultRunAgain)).unwrap();
    let new = requested(&world, &old);
    assert_eq!(
        app.state().decision_window.clone().unwrap().page.key,
        DecisionPage::Run {
            run_id: new.clone()
        }
    );
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. })),
        "Touch ID is asked at once"
    );
    assert_eq!(shown(&app), old, "nothing to follow before the touch");
    let token = support::ask(&app);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(shown(&app), old, "still waiting");

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    assert_eq!(world.borrow().answers.len(), 1);
    assert_eq!(shown(&app), new, "confirmed, the window follows it");
    assert!(app.state().result_window.is_some());
}

/// Declined, the run never starts, and the window keeps the run it showed, now and after the
/// timer's next read.
#[test]
fn a_declined_run_again_leaves_the_window_on_its_run() {
    let world = world();
    let (mut app, old) = showing_a_failed_run(&world);
    {
        let mut held = world.borrow_mut();
        held.request_state = Some(RunState::AwaitingConfirmation);
        held.request_waits = Some(support::Waits {
            policy: "confirm",
            target: serde_json::Value::Null,
            fingerprint: support::FINGERPRINT.to_owned(),
        });
    }
    app.dispatch(act(WindowAction::ResultRunAgain)).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    app.dispatch(Action::DismissDecision).unwrap();
    assert_eq!(shown(&app), old);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(shown(&app), old);
    assert!(
        app.state()
            .result_window
            .clone()
            .unwrap()
            .run_again
            .is_some()
    );
}

/// A confirmation the window didn't see, such as one through the run's notification after the
/// page was closed, is found by the timer's read, and the window follows the run then.
#[test]
fn run_again_follows_a_run_confirmed_elsewhere() {
    let world = world();
    let (mut app, old) = showing_a_failed_run(&world);
    {
        let mut held = world.borrow_mut();
        held.request_state = Some(RunState::AwaitingConfirmation);
        held.request_waits = Some(support::Waits {
            policy: "confirm",
            target: serde_json::Value::Null,
            fingerprint: support::FINGERPRINT.to_owned(),
        });
    }
    app.dispatch(act(WindowAction::ResultRunAgain)).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    app.dispatch(Action::CloseDecisions).unwrap();
    let new = requested(&world, &old);
    {
        let mut held = world.borrow_mut();
        held.pending.retain(|run| run.run_id != new);
        held.runs.get_mut(&new).unwrap().state = RunState::Queued;
    }
    assert_eq!(shown(&app), old);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(shown(&app), new);
    assert_eq!(
        app.state().result_window.clone().unwrap().chip,
        strings::OUTCOME_WAITING_TO_START
    );
}

/// Makes the example command one that needs no approval and has none in force, as setup's
/// example is: proposed, with no approval and no run setting recorded.
fn without_approval(world: &Rc<RefCell<World>>) {
    use overcoil_protocol::ops::ReviewState;
    let mut held = world.borrow_mut();
    held.set_review_state(ReviewState::Proposed);
    let (entry, show) = held.command_mut();
    for core in [&mut entry.core, &mut show.core] {
        core.needs_approval = Some(false);
        core.approval = None;
        core.effective_policy = None;
    }
}

/// A command that needs no approval runs again from its result as the person's own run, as
/// Try it and the Commands window's Run start it: Run again shows, with no Touch ID mark while
/// its file runs automatically, and the window follows the run it starts.
#[test]
fn run_again_runs_a_command_that_needs_no_approval() {
    let world = world();
    without_approval(&world);
    let (mut app, old) = showing_a_failed_run(&world);
    let again = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .run_again
        .expect("a command that needs no approval runs again");
    assert_eq!(again.label, strings::RUN_AGAIN);
    assert!(!again.touch_id, "its file runs automatically");
    assert_eq!(again.touch_id_label, None);

    world.borrow_mut().request_state = Some(RunState::Running);
    app.dispatch(again.action).unwrap();
    let requests = world
        .borrow()
        .calls_of(overcoil_protocol::ops::OperationName::RunRequest)
        .len();
    assert_eq!(requests, 1);
    let new = requested(&world, &old);
    assert_eq!(shown(&app), new, "the window follows the new run");
    assert_eq!(app.state().result_window.clone().unwrap().refusal, None);
}

/// A file that needs no approval and sets `run: touch_id` asks for Touch ID on every run: Run
/// again carries the mark, and the run it asks for is followed once the person confirms it.
#[test]
fn run_again_of_a_command_without_approval_that_asks_every_run_says_so() {
    use overcoil_protocol::ops::CommandSourceResult;
    use overcoil_protocol::ops::OperationName;
    let world = world();
    without_approval(&world);
    {
        let mut held = world.borrow_mut();
        let mut source: CommandSourceResult = held.examples.result(OperationName::CommandSource);
        source.content = source
            .content
            .replacen("risk: low\n", "risk: low\nrun: touch_id\n", 1);
        source.full_file_revision = "sha256:touch".to_owned();
        let (entry, _) = held.command_mut();
        entry.core.full_file_revision = Some("sha256:touch".to_owned());
        let id = entry.core.id.clone().unwrap();
        held.sources.insert(id, source);
    }
    let (mut app, old) = showing_a_failed_run(&world);
    let again = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .run_again
        .unwrap();
    assert!(again.touch_id, "its file asks for Touch ID on every run");
    assert_eq!(
        again.touch_id_label.as_deref(),
        Some(strings::ASKS_FOR_TOUCH_ID)
    );

    {
        let mut held = world.borrow_mut();
        held.request_state = Some(RunState::AwaitingConfirmation);
        held.request_waits = Some(support::Waits {
            policy: "confirm",
            target: serde_json::Value::Null,
            fingerprint: support::FINGERPRINT.to_owned(),
        });
    }
    app.dispatch(again.action).unwrap();
    let new = requested(&world, &old);
    assert_eq!(shown(&app), old, "nothing to follow before the touch");
    let token = support::ask(&app);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    assert_eq!(shown(&app), new, "confirmed, the window follows it");
}

/// Run again shows only where a run could start: not for a command that needs no approval once
/// it is turned off, nor for one whose file needs approval again and waits for review.
#[test]
fn run_again_hides_where_a_command_without_approval_cant_start() {
    use overcoil_protocol::ops::ReviewState;
    let run_again = |change: &dyn Fn(&mut World)| {
        let world = world();
        without_approval(&world);
        change(&mut world.borrow_mut());
        let (app, _) = showing_a_failed_run(&world);
        app.state().result_window.clone().unwrap().run_again
    };
    assert!(run_again(&|_| {}).is_some());
    assert_eq!(
        run_again(&|held| {
            let (entry, show) = held.command_mut();
            entry.core.disabled = true;
            show.core.disabled = true;
        }),
        None,
        "turned off"
    );
    assert_eq!(
        run_again(&|held| {
            held.set_review_state(ReviewState::NeedsReview);
            let (entry, show) = held.command_mut();
            entry.core.needs_approval = Some(true);
            show.core.needs_approval = Some(true);
        }),
        None,
        "needs review"
    );
    assert_eq!(
        run_again(&|held| {
            let (entry, show) = held.command_mut();
            entry.core.needs_approval = Some(true);
            show.core.needs_approval = Some(true);
        }),
        None,
        "a new file that needs approval"
    );
}

/// A run that ends while its result shows it under way puts Run again where Stop sat, and Run
/// again takes no press for a second after the window saw it end, so a second press meant for
/// Stop starts nothing; a press after that second runs it again. The second is the core's
/// clock, moved by hand.
#[test]
fn run_again_waits_a_second_after_the_run_ends_where_stop_sat() {
    use std::sync::atomic::Ordering;
    let world = world();
    crate::windows::helpers::approved_automatic(&world);
    let run_id = {
        let mut held = world.borrow_mut();
        let run_id = held.runs.keys().next().unwrap().clone();
        let run = held.runs.get_mut(&run_id).unwrap();
        run.state = RunState::Running;
        run.started_at = Some("2026-09-15T07:59:48.000Z".to_owned());
        run.ended_at = None;
        run.cancellation = None;
        run_id
    };
    let (clock, now) = crate::waits::helpers::hand_clock();
    let mut app = support::core_with_clock(&world, clock);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    assert!(result_window(&app).stop.is_some(), "Stop while it runs");

    // It ends while the window shows it: Run again takes Stop's place.
    {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(&run_id).unwrap();
        run.state = RunState::Cancelled;
        run.ended_at = Some(support::NOW.to_owned());
    }
    app.dispatch(Action::RefreshPending).unwrap();
    let again = result_window(&app)
        .run_again
        .expect("Run again where Stop was");
    world.borrow_mut().request_state = Some(RunState::Running);
    let runs = world.borrow().runs.len();

    // Within the second, a press does nothing.
    now.fetch_add(999, Ordering::SeqCst);
    app.dispatch(again.action.clone()).unwrap();
    assert_eq!(world.borrow().runs.len(), runs, "no run was asked for");
    assert_eq!(shown(&app), run_id);

    // From the second on, it runs again and the window follows the new run.
    now.fetch_add(1, Ordering::SeqCst);
    app.dispatch(again.action).unwrap();
    assert_eq!(world.borrow().runs.len(), runs + 1);
    assert_eq!(shown(&app), requested(&world, &run_id));
}

/// A result opened on a run that had already ended runs again at the first press.
#[test]
fn run_again_on_a_run_that_had_ended_takes_the_first_press() {
    let world = world();
    crate::windows::helpers::approved_automatic(&world);
    let (mut app, old) = showing_a_failed_run(&world);
    world.borrow_mut().request_state = Some(RunState::Running);
    let again = result_window(&app).run_again.expect("Run again");
    app.dispatch(again.action).unwrap();
    assert_eq!(shown(&app), requested(&world, &old));
}
