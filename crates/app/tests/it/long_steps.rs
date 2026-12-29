//! A flow whose steps run for hours in its result and the menu (`spec/design/core-screens.md`, a
//! flow's run), against the fake runtime on a hand-moved clock: the rows a flow of a scope
//! with a service and a poll gave after an hour, a scope that runs once for each item, a poll
//! between its checks and after one that failed, and a running step's latest line with its age,
//! read only when the run wrote more.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_app::core::{
    Action, Effect, ResultWindowView, RunningSurface, StepLineMark, WindowAction,
};
use overcoil_protocol::envelope::Chunk;
use overcoil_protocol::ops::{
    OperationName, RunState, StepAttempt, StepKind, StepLane, StepRow, StepSettled, WaitingOn,
};
use serde_json::{Value, json};

use crate::flow_steps::helpers::{active, child_id, opened, pending, settled, waiting, window};
use crate::support::{self, Core, World};
use crate::windows::helpers as windows;

#[cfg(test)]
mod helpers {
    use super::*;
    use crate::windows::flow_results::{ended_flow, step_run};

    pub const RESOLVE: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6s1";
    pub const STATUS: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6s2";
    pub const MINUTE: i64 = 60_000;

    const STEPS: [(&str, &str, Option<&str>, &str); 6] = [
        ("fix", "scope", None, ""),
        (
            "resolve",
            "service",
            Some("fix"),
            "Fix the issue and open a pull request",
        ),
        ("status", "call", Some("fix"), "Wait for the pull request"),
        ("tell", "call", None, "Send the result to the team"),
        ("post", "call", None, "Note the result on the issue"),
        ("clean", "call", None, "Remove the run\u{2019}s worktrees"),
    ];

    fn of(kind: StepKind, row: StepRow) -> StepRow {
        StepRow { kind, ..row }
    }

    fn item(row: StepRow, at: u16) -> StepRow {
        StepRow {
            items: vec![at],
            ..row
        }
    }

    /// The scope's own row while what is inside it runs, as the runtime gives it.
    fn scope() -> StepRow {
        StepRow {
            began_at: Some("2026-09-15T07:02:58.000Z".to_owned()),
            ..of(
                StepKind::Scope,
                support::flow_runs::row("fix", StepLane::Pending),
            )
        }
    }

    /// The poll parked until its next check, after `checks` that ended `state`.
    pub fn polled(checks: u64, state: RunState) -> StepRow {
        StepRow {
            run_id: Some(STATUS.to_owned()),
            run_state: Some(RunState::Running),
            began_at: Some("2026-09-15T07:03:10.000Z".to_owned()),
            attempts: (1..=checks)
                .map(|attempt| StepAttempt {
                    attempt,
                    claim: 1,
                    run_id: STATUS.to_owned(),
                    state,
                    started_at: Some("2026-09-15T08:00:10.000Z".to_owned()),
                    ended_at: Some("2026-09-15T08:00:11.000Z".to_owned()),
                    until_held: Some(false),
                })
                .collect(),
            ..waiting(
                support::flow_runs::row("status", StepLane::Parked),
                WaitingOn::NextAttempt,
            )
        }
    }

    fn after() -> Vec<StepRow> {
        ["tell", "post", "clean"].map(pending).to_vec()
    }

    /// The rows after an hour: the scope pending, its service running, its poll parked after 62
    /// checks that went well, and nothing after it begun.
    pub fn an_hour_in() -> Vec<StepRow> {
        let mut rows = vec![
            scope(),
            of(StepKind::Service, active("resolve", RESOLVE)),
            polled(62, RunState::Succeeded),
        ];
        rows.extend(after());
        rows
    }

    /// The same flow just started: its service runs and the poll waits for it to be ready.
    pub fn just_started() -> Vec<StepRow> {
        let mut rows = an_hour_in();
        rows[2] = waiting(
            support::flow_runs::row("status", StepLane::Pending),
            WaitingOn::Readiness,
        );
        rows
    }

    /// The scope run once for each of eight issues: three settled, two under way.
    pub fn fanned_out() -> Vec<StepRow> {
        let mut rows = vec![StepRow {
            fans_out: true,
            ..scope()
        }];
        for at in 0..8 {
            let done = at < 3;
            let begun = at < 5;
            rows.push(item(
                match (done, begun) {
                    (true, _) => of(StepKind::Scope, settled("fix", StepSettled::Ran, None)),
                    (_, true) => scope(),
                    _ => waiting(
                        of(
                            StepKind::Scope,
                            support::flow_runs::row("fix", StepLane::Pending),
                        ),
                        WaitingOn::MaxParallel,
                    ),
                },
                at,
            ));
        }
        for at in 3..5 {
            rows.push(item(of(StepKind::Service, active("resolve", RESOLVE)), at));
            rows.push(item(polled(9, RunState::Succeeded), at));
        }
        rows.extend(after());
        rows
    }

    /// "Resolve one issue" with `rows`, 58 minutes in, or 6 seconds when it just started.
    pub fn world(rows: Vec<StepRow>, every: u64, each: bool, started: &str) -> Rc<RefCell<World>> {
        let world = windows::world();
        let mut resolve = step_run(&world, RESOLVE, RunState::Running);
        resolve.flow = None;
        resolve.started_at = Some(started.to_owned());
        resolve.ended_at = None;
        resolve.process_outcome = None;
        resolve.last_output_seq = 0;
        ended_flow(&world, RunState::Running, None, rows, vec![(resolve, None)]);
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(windows::FLOW_RUN).unwrap();
        run.command.title = Some("Resolve one issue".to_owned());
        run.started_at = Some(started.to_owned());
        run.ended_at = None;
        run.task_outcome = None;
        let (command, digest) = (run.command.clone(), run.executable_digest.clone());
        let steps: Vec<Value> = STEPS
            .iter()
            .enumerate()
            .map(|(index, (step, kind, scope, _))| {
                let child = (*kind != "scope").then(|| child_id(index));
                json!({"step": step, "kind": kind, "scope": scope, "child": child,
                       "follows": [], "always": *step == "clean", "detached": false})
            })
            .collect();
        let children: Vec<Value> = STEPS
            .iter()
            .enumerate()
            .filter(|(_, step)| step.1 != "scope")
            .map(|(index, (step, _, _, title))| {
                json!({"command_id": child_id(index), "kind": "command", "resolved": true,
                       "name": step, "title": title, "risk": null, "review_state": null,
                       "agent_routine": false, "pin": null})
            })
            .collect();
        let mut fix = json!({
            "id": "fix",
            "services": [{"id": "resolve", "command": {"id": child_id(1)}}],
            "steps": [{"id": "status", "command": {"id": child_id(2)},
                       "poll": {"every_seconds": every, "max_seconds": 86400, "until": {}}}],
        });
        if each {
            fix["for_each"] = json!({"over": {"literal": []}, "as": "issue", "max_items": 8});
        }
        let graph = serde_json::from_value(json!({
            "command": command, "full_file_revision": "a".repeat(64), "executable_digest": digest,
            "flow": {"steps": [fix]}, "steps": steps, "children": children, "edges": [],
            "scratch": [],
        }))
        .unwrap();
        held.graphs.insert(command.id, graph);
        held.outputs.insert(RESOLVE.to_owned(), Vec::new());
        // A flow reports once it ends.
        let read = held.results.get_mut(windows::FLOW_RUN).unwrap();
        read.task_outcome = None;
        read.flow_result = Some(None);
        drop(held);
        world
    }

    pub fn an_hour(rows: Vec<StepRow>) -> Rc<RefCell<World>> {
        world(rows, 60, false, "2026-09-15T07:03:00.000Z")
    }

    /// Writes `text` as the run's next chunk of `stream`.
    pub fn writes(world: &Rc<RefCell<World>>, stream: &str, text: &str) {
        let mut held = world.borrow_mut();
        let chunks = held.outputs.get_mut(RESOLVE).unwrap();
        let seq = chunks.len() as u64 + 1;
        let chunk: Chunk = serde_json::from_value(json!({
            "kind": "data", "stream": stream, "seq": seq, "offset": 0, "length": text.len(),
            "encoding": "utf8", "data": text, "redacted": false
        }))
        .unwrap();
        chunks.push(chunk);
        held.runs.get_mut(RESOLVE).unwrap().last_output_seq = seq;
    }

    pub fn tick(app: &mut Core, now: &Arc<AtomicI64>, ms: i64) {
        now.fetch_add(ms, Ordering::SeqCst);
        app.dispatch(Action::RefreshPending).unwrap();
    }

    pub fn said(window: &ResultWindowView) -> Vec<(&str, &str, StepLineMark)> {
        window
            .steps
            .iter()
            .map(|step| (step.title.as_str(), step.state.as_str(), step.mark))
            .collect()
    }

    /// The running step's latest line with its age.
    pub fn latest(app: &Core) -> Option<String> {
        let step = window(app)
            .steps
            .into_iter()
            .find(|step| step.step == "resolve")?;
        Some(format!(
            "{}{}",
            step.latest?,
            step.latest_age.unwrap_or_default()
        ))
    }

    /// What Copy details copies of the open result.
    pub fn copied(app: &mut Core) -> String {
        app.dispatch(Action::from(WindowAction::CopyResultDetails))
            .unwrap();
        app.state()
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::CopyText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .unwrap()
    }

    pub fn output_reads(world: &Rc<RefCell<World>>) -> Vec<Value> {
        let held = world.borrow();
        let reads = held.calls.iter().filter(|call| {
            call.op == OperationName::RunOutput.as_str() && call.params["run_id"] == json!(RESOLVE)
        });
        reads
            .map(|call| Value::Object(call.params.clone()))
            .collect()
    }
}

use helpers::*;

const RUNNING: StepLineMark = StepLineMark::Running;
const AHEAD: StepLineMark = StepLineMark::Ahead;

/// The rows after an hour: the scope has no row, its service runs with its time, its poll
/// says how often it checks, the count is of what shows, and the menu names the step that works.
/// Copy details lists the same rows.
#[test]
fn a_scope_gives_its_place_to_what_is_inside_it() {
    let world = an_hour(an_hour_in());
    writes(&world, "stdout", "Stage 3: write the fix\n");
    let (mut app, now) = opened(&world);
    writes(&world, "stdout", "Stage 4: test the change\n");
    tick(&mut app, &now, 0);
    tick(&mut app, &now, 3 * MINUTE);
    let shown = window(&app);
    assert_eq!(
        said(&shown),
        [
            (
                "Fix the issue and open a pull request",
                "Running \u{b7} 1h 1m",
                RUNNING
            ),
            ("Wait for the pull request", "Checks every minute", AHEAD),
            ("Send the result to the team", "Not started", AHEAD),
            ("Note the result on the issue", "Not started", AHEAD),
            ("Remove the run\u{2019}s worktrees", "Not started", AHEAD),
        ]
    );
    assert_eq!(shown.steps_progress.as_deref(), Some("0 of 5 done"));
    assert_eq!(shown.outcome, None);
    assert_eq!(
        latest(&app).as_deref(),
        Some("Stage 4: test the change \u{b7} 3 min ago")
    );
    let opens: Vec<bool> = shown.steps.iter().map(|step| step.open.is_some()).collect();
    assert_eq!(opens, [true, false, false, false, false]);
    support::record_screen("engine-result-long-step", &app);

    let row = app.state().menu.clone().unwrap().running[0].clone();
    assert_eq!(row.line.as_deref(), Some("Step 1 of 5 \u{b7} 1h 1m"));

    let copied = copied(&mut app);
    assert!(
        copied.ends_with(
            "\nSteps\n\
             1. Fix the issue and open a pull request: Running \u{b7} 1h 1m\n   \
             Stage 4: test the change \u{b7} 3 min ago\n\
             2. Wait for the pull request: Checks every minute\n\
             3. Send the result to the team: Not started\n\
             4. Note the result on the issue: Not started\n\
             5. Remove the run\u{2019}s worktrees: Not started"
        ),
        "{copied}"
    );

    // The running row opens its run with the output so far, and leads back.
    app.dispatch(shown.steps[0].open.clone().unwrap()).unwrap();
    let step = window(&app);
    assert_eq!((step.run_id.as_str(), step.running), (RESOLVE, true));
    assert_eq!(step.output.unwrap().lines.len(), 2);
    app.dispatch(step.back.unwrap().action).unwrap();
    assert!(
        latest(&app).unwrap().ends_with("3 min ago"),
        "its age is kept"
    );
}

/// Once the service and the poll settle the count and the menu move on together, a settled step
/// has its summary's place back, and an inner step a scope settled without beginning says why.
#[test]
fn the_count_and_the_menu_move_on_together() {
    let world = an_hour(an_hour_in());
    writes(&world, "stdout", "Stage 5\n");
    let (mut app, now) = opened(&world);
    assert_eq!(latest(&app).as_deref(), Some("Stage 5"));
    {
        let mut held = world.borrow_mut();
        let rows = held.step_rows.get_mut(windows::FLOW_RUN).unwrap();
        for row in &mut rows[..3] {
            row.lane = StepLane::Settled;
            row.settled = Some(StepSettled::Ran);
            row.failed = Some(false);
            row.waiting = None;
        }
        rows[1].run_state = Some(RunState::Succeeded);
        rows[3] = active("tell", RESOLVE);
    }
    tick(&mut app, &now, 0);
    let shown = window(&app);
    assert_eq!(shown.steps_progress.as_deref(), Some("2 of 5 done"));
    assert_eq!(shown.steps[0].state, "Finished");
    assert_eq!(shown.steps[0].latest, None);
    let row = app.state().menu.clone().unwrap().running[0].clone();
    assert!(row.line.unwrap().starts_with("Step 3 of 5"));

    let mut rows = an_hour_in();
    rows[0] = StepRow {
        kind: StepKind::Scope,
        ..settled("fix", StepSettled::Skipped, Some("condition"))
    };
    rows[1] = StepRow {
        kind: StepKind::Service,
        ..pending("resolve")
    };
    rows[2] = pending("status");
    let (app, _) = opened(&an_hour(rows));
    let shown = window(&app);
    assert_eq!(shown.steps_progress.as_deref(), Some("2 of 5 done"));
    assert_eq!(shown.steps[0].state, "Skipped, nothing to do");
    assert_eq!(shown.steps[1].state, "Skipped, nothing to do");
}

#[test]
fn a_flow_that_just_started_shows_its_service_running() {
    let world = world(just_started(), 60, false, "2026-09-15T08:00:54.000Z");
    let (app, _) = opened(&world);
    let shown = window(&app);
    assert_eq!(shown.steps[0].state, "Running \u{b7} 6s");
    assert_eq!(shown.steps[0].latest, None, "it wrote nothing yet");
    assert_eq!(shown.steps[1].state, "Not started");
    assert_eq!(output_reads(&world).len(), 0);
    support::record_screen("engine-result-long-step-started", &app);
}

/// A scope that runs once for each item keeps one row, by its first command's title, and never
/// waits while anything in it runs.
#[test]
fn a_scope_over_items_is_one_row() {
    let world = world(fanned_out(), 60, true, "2026-09-15T07:03:00.000Z");
    let (app, _) = opened(&world);
    let shown = window(&app);
    assert_eq!(shown.steps.len(), 4);
    assert_eq!(
        said(&shown)[0],
        (
            "Fix the issue and open a pull request",
            "Running \u{b7} 3 of 8",
            RUNNING
        )
    );
    assert_eq!(shown.steps_progress.as_deref(), Some("0 of 4 done"));
    support::record_screen("engine-result-scope-items", &app);

    // Its polls alone left: still under way, not waiting.
    let mut rows = fanned_out();
    rows.retain(|row| row.step != "resolve");
    let (app, _) = opened(&helpers::world(rows, 60, true, "2026-09-15T07:03:00.000Z"));
    assert_eq!(window(&app).steps[0].state, "Running \u{b7} 3 of 8");
}

/// A poll says how often it checks between checks that went well and while it checks again, and
/// tries again after one that failed; its first check is a step running.
#[test]
fn a_poll_says_how_often_it_checks() {
    let shown = |every: u64, row: StepRow| {
        let mut rows = an_hour_in();
        rows[2] = row;
        let world = world(rows, every, false, "2026-09-15T07:03:00.000Z");
        let (app, _) = opened(&world);
        let step = window(&app).steps[1].clone();
        (step.state, step.mark)
    };
    for (every, words) in [
        (60, "Checks every minute"),
        (30, "Checks every 30 seconds"),
        (90, "Checks every 90 seconds"),
        (300, "Checks every 5 minutes"),
        (3600, "Checks every hour"),
    ] {
        let said = shown(every, polled(2, RunState::Succeeded));
        assert_eq!(said, (words.to_owned(), AHEAD));
    }
    let checking = StepRow {
        lane: StepLane::Active,
        waiting: None,
        ..polled(2, RunState::Succeeded)
    };
    assert_eq!(shown(60, checking.clone()).0, "Checks every minute");
    let first = StepRow {
        attempts: Vec::new(),
        ..checking
    };
    assert!(shown(60, first).0.starts_with("Running"));
    assert_eq!(
        shown(60, polled(3, RunState::Failed)),
        ("Trying again".to_owned(), RUNNING)
    );
}

/// The latest line is the last with more than blanks of either stream, its colors gone, a
/// progress line as it stands and hidden characters escaped. It is read once per change, bounded,
/// and its age counts from when the core saw it, with no call.
#[test]
fn a_running_steps_latest_line() {
    let world = an_hour(an_hour_in());
    writes(&world, "stdout", "old\n");
    let (mut app, now) = opened(&world);
    assert_eq!(latest(&app).as_deref(), Some("old"));
    tick(&mut app, &now, 5 * MINUTE);
    assert_eq!(
        latest(&app).as_deref(),
        Some("old"),
        "nobody saw when it came"
    );

    for (stream, text, line) in [
        (
            "stderr",
            "\u{1b}[31mTests failed\u{1b}[0m\n\n  \n",
            "Tests failed",
        ),
        ("stdout", "10%\r55%\r", "55%"),
        ("stdout", "a\tb\u{200b}\u{202e}\n", "a b\\u{200b}\\u{202e}"),
        ("stdout", "\u{1b}]0;title\u{7}Done \u{1b}(B\n", "Done"),
        ("stdout", "\n\n", "Done"),
    ] {
        writes(&world, stream, text);
        tick(&mut app, &now, 0);
        assert_eq!(latest(&app).as_deref(), Some(line));
    }
    let reads = output_reads(&world).len();
    tick(&mut app, &now, 0);
    assert_eq!(
        output_reads(&world).len(),
        reads,
        "nothing more was written"
    );

    for _ in 0..40 {
        writes(&world, "stdout", "more\n");
    }
    tick(&mut app, &now, 0);
    let last = output_reads(&world).pop().unwrap();
    assert_eq!(
        (&last["limit"], &last["after_seq"]),
        (&json!(8), &json!(38))
    );

    let calls = world.borrow().calls.len();
    for (ms, words) in [
        (59_999, "more"),
        (1, "more \u{b7} 1 min ago"),
        (59 * MINUTE, "more \u{b7} 1 hour ago"),
    ] {
        now.fetch_add(ms, Ordering::SeqCst);
        app.dispatch(Action::CountRunning).unwrap();
        assert_eq!(latest(&app).as_deref(), Some(words));
        let next = app
            .state()
            .running_times
            .iter()
            .find(|time| time.surface == RunningSurface::Result)
            .unwrap()
            .changes_at;
        assert!(next - now.load(Ordering::SeqCst) <= MINUTE);
    }
    assert_eq!(world.borrow().calls.len(), calls);
}

/// A failure names the step by its command's title, as its row does, with the row's number only
/// where another row has that title too, and never by the name the flow's file gives it.
#[test]
fn a_failure_is_named_as_its_row_is() {
    let failed = |rows: Vec<StepRow>, each: bool, twin: bool| {
        let world = world(rows, 60, each, "2026-09-15T07:03:00.000Z");
        {
            let mut held = world.borrow_mut();
            let run = held.runs.get_mut(windows::FLOW_RUN).unwrap();
            run.state = RunState::Failed;
            run.ended_at = Some(support::NOW.to_owned());
            let command = run.command.id.clone();
            let children = &mut held.graphs.get_mut(&command).unwrap().children;
            if twin {
                let title = children[0].title.clone();
                children.last_mut().unwrap().title = title;
            }
        }
        let (mut app, _) = opened(&world);
        let line = window(&app).failed_step.unwrap();
        let copied = copied(&mut app);
        assert!(copied.contains(&line), "{copied}");
        for name in ["resolve", "status", "clean", "fix"] {
            assert!(!copied.contains(&format!("\u{201c}{name}")), "{copied}");
        }
        line
    };
    let fails = |mut rows: Vec<StepRow>, at: usize| {
        rows[at].lane = StepLane::Settled;
        rows[at].settled = Some(StepSettled::Ran);
        rows[at].failed = Some(true);
        rows[at].run_state = Some(RunState::Failed);
        rows[at].waiting = None;
        rows
    };
    let title = "\u{201c}Fix the issue and open a pull request\u{201d}";
    let service = || fails(an_hour_in(), 1);
    let said = failed(service(), false, false);
    assert!(said.starts_with(&format!("{title} failed")), "{said}");
    let said = failed(service(), false, true);
    assert!(
        said.starts_with(&format!("{title} (step 1) failed")),
        "{said}"
    );
    let said = failed(fails(an_hour_in(), 5), false, true);
    assert!(
        said.starts_with(&format!("{title} (step 5) failed")),
        "{said}"
    );
    // Inside a scope over items, by the item's place.
    let rows = fails(fanned_out(), 9);
    let said = failed(rows, true, false);
    assert!(
        said.starts_with(&format!("{title} failed on item 4")),
        "{said}"
    );
}

/// The Commands window says the same step as the menu, and for a command allowed several runs
/// that it is, in the step's place.
#[test]
fn the_commands_window_names_the_same_step() {
    let world = world(just_started(), 60, false, "2026-09-15T08:00:54.000Z");
    support::flows::list_flow(&mut world.borrow_mut());
    let words = |app: &Core| {
        let window = app.state().commands_window.clone().unwrap();
        let mut rows = window.folders.into_iter().flat_map(|folder| folder.rows);
        rows.find_map(|row| row.run_line).unwrap().words
    };
    let mut app = windows::refreshed(&world);
    app.dispatch(Action::from(WindowAction::OpenCommandsWindow))
        .unwrap();
    assert_eq!(words(&app), "Running \u{b7} step 1 of 5 \u{b7} 6s");
    let menu = app.state().menu.clone().unwrap().running[0].clone();
    assert_eq!(menu.line.as_deref(), Some("Step 1 of 5 \u{b7} 6s"));

    world
        .borrow_mut()
        .commands
        .last_mut()
        .unwrap()
        .core
        .allow_parallel_runs = true;
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(words(&app), "Running \u{b7} 6s \u{b7} several at once");
    let menu = app.state().menu.clone().unwrap().running[0].clone();
    assert_eq!(menu.line.as_deref(), Some("Step 1 of 5 \u{b7} 6s"));
}
