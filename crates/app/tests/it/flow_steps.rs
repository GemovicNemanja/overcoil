//! A flow's Steps panel while the flow runs, and long texts folded in a result
//! (`spec/design/core-screens.md`, run result), against the fake runtime on a hand-moved clock:
//! every step from the start in the file's order, how each stands, the running times counted with
//! no call, a running step opened and the way back, the panel as the flow ends and as it stops,
//! the steps of the version that runs after an edit, and each text's fold kept through a step.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_app::core::{Action, ResultWindowView, StepLineMark, WindowAction, strings};
use overcoil_protocol::ops::{
    OperationName, RunState, StepLane, StepRow, StepSettled, StepWaiting, WaitingOn,
};
use serde_json::json;

use crate::support::{self, Core, World};
use crate::windows::helpers as windows;

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;
    use crate::windows::flow_results::{ended_flow, flow_result, step_result, step_run};
    use overcoil_protocol::ops::{ClientKind, RequesterKind};
    use support::flow_runs::row;

    pub const LIST: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6r1";
    pub const CACHES: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6r2";
    pub const WORKTREES: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6r3";

    pub const SUMMARY: &str =
        "Nothing to clean up. Checked 10 caches, 20 repositories and old downloads.";

    pub const STEPS: [(&str, &str); 4] = [
        ("scan", "List what the morning cleanup can clear"),
        ("caches", "Clear developer caches"),
        ("worktrees", "Remove clean, merged worktrees"),
        ("downloads", "Remove old downloads"),
    ];

    /// The report `scan` leaves, 41 lines long.
    pub fn report() -> String {
        let mut lines = vec![
            "CACHES KEPT".to_owned(),
            "- Downloads: 5 GB, only old ones are ever offered".to_owned(),
            "- Build cache: 1 GB, never cleared by this command".to_owned(),
        ];
        lines.extend((1..=38).map(|at| format!("- Repository {at}: clean, nothing merged")));
        lines.join("\n") + "\n"
    }

    pub fn pending(step: &str) -> StepRow {
        StepRow {
            waiting: Some(StepWaiting {
                on: WaitingOn::Steps,
                until: None,
                run_ids: Vec::new(),
            }),
            ..row(step, StepLane::Pending)
        }
    }

    pub fn active(step: &str, run_id: &str) -> StepRow {
        StepRow {
            run_id: Some(run_id.to_owned()),
            run_state: Some(RunState::Running),
            ..row(step, StepLane::Active)
        }
    }

    /// `row` waiting on `on`.
    pub fn waiting(row: StepRow, on: WaitingOn) -> StepRow {
        StepRow {
            waiting: Some(StepWaiting {
                on,
                until: None,
                run_ids: Vec::new(),
            }),
            ..row
        }
    }

    pub fn settled(step: &str, how: StepSettled, reason: Option<&str>) -> StepRow {
        StepRow {
            settled: Some(how),
            reason: reason.map(str::to_owned),
            failed: Some(false),
            ..row(step, StepLane::Settled)
        }
    }

    pub fn ran(step: &str, run_id: &str, state: RunState, began: &str, ended: &str) -> StepRow {
        StepRow {
            run_id: Some(run_id.to_owned()),
            run_state: Some(state),
            failed: Some(state != RunState::Succeeded),
            began_at: Some(began.to_owned()),
            settled_at: Some(ended.to_owned()),
            ..settled(step, StepSettled::Ran, None)
        }
    }

    /// `scan` done after 41 seconds.
    pub fn scanned() -> StepRow {
        ran(
            "scan",
            LIST,
            RunState::Succeeded,
            "2026-09-15T08:00:12.000Z",
            "2026-09-15T08:00:53.000Z",
        )
    }

    /// The flow half way: `scan` done, `caches` running for 6 seconds, two not started.
    pub fn half_way() -> Vec<StepRow> {
        vec![
            scanned(),
            active("caches", CACHES),
            pending("worktrees"),
            pending("downloads"),
        ]
    }

    /// "Daily morning cleanup", which the person started 48 seconds ago, its steps as `rows`.
    /// It keeps `scan` and `caches`, as the version that runs says.
    pub fn morning(rows: Vec<StepRow>) -> Rc<RefCell<World>> {
        let world = windows::world();
        let mut children = Vec::new();
        for (run_id, state, said) in [
            (LIST, RunState::Succeeded, Some(SUMMARY)),
            (CACHES, RunState::Running, None),
            (WORKTREES, RunState::Failed, Some("One worktree is locked.")),
        ] {
            let mut run = step_run(&world, run_id, state);
            run.flow = None;
            run.started_at = Some("2026-09-15T08:00:54.000Z".to_owned());
            run.ended_at = None;
            run.process_outcome = None;
            let read = said.map(|said| {
                let files = if run_id == LIST {
                    json!([{"path": "report.md", "label": "Cleanup candidates"}])
                } else {
                    json!([])
                };
                step_result(
                    &run,
                    i64::from(state != RunState::Succeeded),
                    Some(json!({
                        "overcoil_result": 2,
                        "status": if state == RunState::Succeeded { "complete" } else { "failed" },
                        "summary": said, "checks": [], "deliverables": files, "findings": null,
                        "links": if run_id == LIST {
                            json!([{"label": "Disk report", "url": "https://ci.example.com/disk/7"}])
                        } else {
                            json!([])
                        },
                    })),
                )
            });
            if let Some(read) = &read {
                run.process_outcome = read.process_outcome.clone();
                run.ended_at = Some("2026-09-15T08:00:56.000Z".to_owned());
            }
            children.push((run, read));
        }
        ended_flow(
            &world,
            RunState::Succeeded,
            Some(flow_result("succeeded", SUMMARY, json!([]), json!({}))),
            rows,
            children,
        );
        windows::keep_artifact_of(&world, LIST, "report.md", report().as_bytes());
        {
            let mut held = world.borrow_mut();
            let flow = held.runs.get_mut(windows::FLOW_RUN).unwrap();
            flow.state = RunState::Running;
            flow.command.title = Some("Daily morning cleanup".to_owned());
            flow.started_at = Some("2026-09-15T08:00:12.000Z".to_owned());
            flow.ended_at = None;
            flow.task_outcome = None;
            flow.requested_by.kind = RequesterKind::Principal;
            flow.requested_by.schedule_id = None;
            flow.requested_by.principal_name = Some("app".to_owned());
            flow.requested_by.principal_kind = Some(ClientKind::App);
            let command = flow.command.clone();
            let digest = flow.executable_digest.clone();
            let graph = graph(&command, &digest, &STEPS);
            held.graphs.insert(command.id, graph);
            held.outputs.insert(CACHES.to_owned(), Vec::new());
            // A flow reports once it ends.
            let read = held.results.get_mut(windows::FLOW_RUN).unwrap();
            read.task_outcome = None;
            read.flow_result = Some(None);
        }
        world
    }

    /// `command.graph` of a flow of `steps`, each a name and its command's title.
    pub fn graph(
        command: &overcoil_protocol::ops::CommandSummary,
        digest: &str,
        steps: &[(&str, &str)],
    ) -> overcoil_protocol::ops::CommandGraphResult {
        let rows: Vec<_> = steps
            .iter()
            .enumerate()
            .map(|(index, (step, _))| {
                json!({"step": step, "kind": "call", "scope": null, "child": child_id(index),
                       "follows": [], "always": false, "detached": false})
            })
            .collect();
        let children: Vec<_> = steps
            .iter()
            .enumerate()
            .map(|(index, (step, title))| {
                json!({"command_id": child_id(index), "kind": "command", "resolved": true,
                       "name": step, "title": title, "risk": null, "review_state": null,
                       "agent_routine": false, "pin": null})
            })
            .collect();
        serde_json::from_value(json!({
            "command": command, "full_file_revision": "a".repeat(64), "executable_digest": digest,
            "flow": {"keep": ["scan", "caches"], "result": "scan"}, "steps": rows,
            "children": children, "edges": [], "scratch": [],
        }))
        .unwrap()
    }

    pub fn child_id(index: usize) -> String {
        format!("5a4b3c2d-1e0f-4a9b-8c7d-0000000000{index:02}")
    }

    /// Ends the flow with `rows` as its steps, a minute and 24 seconds after it began.
    pub fn ends(world: &Rc<RefCell<World>>, state: RunState, rows: Vec<StepRow>) {
        let mut held = world.borrow_mut();
        held.step_rows.insert(windows::FLOW_RUN.to_owned(), rows);
        let flow = held.runs.get_mut(windows::FLOW_RUN).unwrap();
        flow.state = state;
        flow.ended_at = Some("2026-09-15T08:01:36.000Z".to_owned());
        let status = if state == RunState::Succeeded {
            "succeeded"
        } else {
            "failed"
        };
        let outcome: overcoil_protocol::ops::TaskOutcome = serde_json::from_value(json!({
            "status": if state == RunState::Succeeded { "complete" } else { "failed" },
            "result_file": "composed"
        }))
        .unwrap();
        flow.task_outcome = Some(outcome.clone());
        let read = held.results.get_mut(windows::FLOW_RUN).unwrap();
        read.state = state;
        read.task_outcome = Some(outcome);
        let said = flow_result(status, SUMMARY, json!([]), json!({}));
        read.flow_result = Some(said.as_object().cloned());
    }

    /// `caches` done and the last two skipped, as such a flow ends.
    pub fn done() -> Vec<StepRow> {
        vec![
            scanned(),
            settled("caches", StepSettled::Skipped, Some("condition")),
            settled("worktrees", StepSettled::Skipped, Some("condition")),
            settled("downloads", StepSettled::Skipped, Some("condition")),
        ]
    }

    pub fn window(app: &Core) -> ResultWindowView {
        app.state().result_window.clone().unwrap()
    }

    /// The flow's result opened in a core on a clock moved by hand.
    pub fn opened(world: &Rc<RefCell<World>>) -> (Core, Arc<AtomicI64>) {
        let (clock, now) = crate::waits::helpers::hand_clock();
        let mut app = support::core_with_clock(world, clock);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: windows::FLOW_RUN.to_owned(),
        }))
        .unwrap();
        (app, now)
    }

    /// Each step's words and mark.
    pub fn said(window: &ResultWindowView) -> Vec<(&str, StepLineMark)> {
        window
            .steps
            .iter()
            .map(|step| (step.state.as_str(), step.mark))
            .collect()
    }
}

use helpers::*;

const DONE: StepLineMark = StepLineMark::Done;
const RUNNING: StepLineMark = StepLineMark::Running;
const AHEAD: StepLineMark = StepLineMark::Ahead;
const QUIET: StepLineMark = StepLineMark::Stopped;

/// From the moment it opens, a running flow's result has every step in the file's order: the
/// settled ones as in a finished flow with their summaries, the running one with its time and the
/// ones that haven't started; and how many settled, skipped and offered ones counted.
#[test]
fn a_running_flow_shows_every_step() {
    let world = morning(half_way());
    let (mut app, _) = opened(&world);
    let shown = window(&app);
    assert_eq!(shown.steps_title.as_deref(), Some(strings::RESULT_STEPS));
    assert_eq!(shown.steps_progress.as_deref(), Some("1 of 4 done"));
    let titles: Vec<&str> = shown.steps.iter().map(|step| step.title.as_str()).collect();
    assert_eq!(titles, STEPS.map(|(_, title)| title));
    let names: Vec<&str> = shown.steps.iter().map(|step| step.step.as_str()).collect();
    assert_eq!(names, STEPS.map(|(name, _)| name));
    assert_eq!(
        said(&shown),
        [
            ("Finished", DONE),
            ("Running \u{b7} 6s", RUNNING),
            ("Not started", AHEAD),
            ("Not started", AHEAD)
        ]
    );
    assert_eq!(shown.steps[0].summary.as_deref(), Some(SUMMARY));
    assert_eq!(shown.steps[1].phase, "Running");
    // What the steps produced waits for the flow's end.
    assert!(shown.files.is_empty() && shown.links.is_empty() && shown.summary.is_none());
    support::record_screen("engine-result-flow-running", &app);

    // Before any began, none is done; an offer and a skip count as they settle.
    let set = |rows: Vec<StepRow>| {
        let mut held = world.borrow_mut();
        held.step_rows.insert(windows::FLOW_RUN.to_owned(), rows);
    };
    set(STEPS.iter().map(|(step, _)| pending(step)).collect());
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(window(&app).steps_progress.as_deref(), Some("0 of 4 done"));
    assert!(
        said(&window(&app))
            .iter()
            .all(|step| *step == ("Not started", AHEAD))
    );
    set(vec![
        scanned(),
        settled("caches", StepSettled::Offered, Some("person_offer")),
        settled("worktrees", StepSettled::Skipped, Some("condition")),
        pending("downloads"),
    ]);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(window(&app).steps_progress.as_deref(), Some("3 of 4 done"));
}

/// A step under way says what it does or waits for, in words.
#[test]
fn a_step_under_way_says_what_it_waits_for() {
    let parked = |step| support::flow_runs::row(step, StepLane::Parked);
    let begun = |step| StepRow {
        began_at: Some(support::NOW.to_owned()),
        ..support::flow_runs::row(step, StepLane::Pending)
    };
    let item = |at: u16, lane| StepRow {
        items: vec![at],
        ..support::flow_runs::row("caches", lane)
    };
    let fans_out = || StepRow {
        fans_out: true,
        ..support::flow_runs::row("caches", StepLane::Active)
    };
    let cases: Vec<(&str, StepLineMark, Vec<StepRow>)> = vec![
        (
            "Waiting for you",
            RUNNING,
            vec![waiting(parked("caches"), WaitingOn::Person)],
        ),
        (
            "Waiting for you",
            RUNNING,
            vec![waiting(active("caches", CACHES), WaitingOn::Confirmation)],
        ),
        (
            "Trying again",
            RUNNING,
            vec![waiting(parked("caches"), WaitingOn::NextAttempt)],
        ),
        (
            "Waiting to start",
            RUNNING,
            vec![waiting(active("caches", CACHES), WaitingOn::RunningLimit)],
        ),
        (
            "Waiting to start",
            RUNNING,
            vec![waiting(active("caches", CACHES), WaitingOn::RunAhead)],
        ),
        (
            "Waiting to start",
            RUNNING,
            vec![waiting(pending("caches"), WaitingOn::MaxParallel)],
        ),
        ("Waiting to start", RUNNING, vec![begun("caches")]),
        ("Not started", AHEAD, vec![pending("caches")]),
        (
            "Running \u{b7} 1 of 3",
            RUNNING,
            vec![
                fans_out(),
                item(0, StepLane::Settled),
                item(1, StepLane::Active),
                item(2, StepLane::Pending),
            ],
        ),
        // A fan-out whose begun items all wait for the person waits for them itself.
        (
            "Waiting for you",
            RUNNING,
            vec![
                fans_out(),
                waiting(item(0, StepLane::Parked), WaitingOn::Person),
                item(1, StepLane::Pending),
            ],
        ),
    ];
    for (words, mark, rows) in cases {
        let world = morning(rows);
        let (app, _) = opened(&world);
        let shown = window(&app);
        assert_eq!(said(&shown), [(words, mark)]);
        let phase = words.split(strings::SOURCE_SEPARATOR).next().unwrap();
        assert_eq!(shown.steps[0].phase, phase);
    }
}

/// The running step's time counts each second at the instant the snapshot names, with no call to
/// the runtime, and the words a change of which crossfades stay the same.
#[test]
fn a_running_steps_time_counts_with_no_call() {
    let world = morning(half_way());
    // 400 ms after the flow's own second, so each has an instant of its own.
    world.borrow_mut().runs.get_mut(CACHES).unwrap().started_at =
        Some("2026-09-15T08:00:54.400Z".to_owned());
    let (mut app, now) = opened(&world);
    let calls = world.borrow().calls.len();
    let mut instants = Vec::new();
    let mut words = Vec::new();
    for _ in 0..4 {
        let next = app
            .state()
            .running_times
            .iter()
            .find(|time| time.surface == overcoil_app::core::RunningSurface::Result)
            .unwrap()
            .changes_at;
        instants.push(next - now.load(Ordering::SeqCst));
        now.store(next, Ordering::SeqCst);
        app.dispatch(Action::CountRunning).unwrap();
        let shown = window(&app);
        assert_eq!(shown.steps[1].phase, "Running");
        words.push(shown.steps[1].state.clone());
    }
    assert_eq!(instants, [400, 600, 400, 600]);
    assert_eq!(
        words,
        ["6s", "6s", "7s", "7s"].map(|time| format!("Running \u{b7} {time}"))
    );
    assert_eq!(world.borrow().calls.len(), calls);
}

/// A running step opens its run's result under the way back, its output as it is written, and the
/// way back leads to the flow as it stands by then.
#[test]
fn a_running_step_opens_and_leads_back_to_the_live_flow() {
    let world = morning(half_way());
    let (mut app, _) = opened(&world);
    let shown = window(&app);
    let opens: Vec<bool> = shown.steps.iter().map(|step| step.open.is_some()).collect();
    assert_eq!(opens, [true, true, false, false]);
    app.dispatch(shown.steps[1].open.clone().unwrap()).unwrap();
    let step = window(&app);
    assert_eq!((step.run_id.as_str(), step.running), (CACHES, true));
    assert_eq!(step.output, None);
    assert_eq!(step.back.as_ref().unwrap().label, "Daily morning cleanup");

    let written = serde_json::from_value(json!({
        "kind": "data", "stream": "stdout", "seq": 1, "offset": 0, "length": 13,
        "encoding": "utf8", "data": "npm: 1 GB\n\n", "redacted": false
    }))
    .unwrap();
    world
        .borrow_mut()
        .outputs
        .insert(CACHES.to_owned(), vec![written]);
    app.dispatch(Action::RefreshPending).unwrap();
    let step = window(&app);
    assert_eq!(step.output.unwrap().lines.len(), 2);

    world.borrow_mut().step_rows.insert(
        windows::FLOW_RUN.to_owned(),
        vec![
            scanned(),
            settled("caches", StepSettled::Skipped, Some("condition")),
            pending("worktrees"),
            pending("downloads"),
        ],
    );
    app.dispatch(step.back.unwrap().action).unwrap();
    let shown = window(&app);
    assert_eq!(shown.run_id, windows::FLOW_RUN);
    assert_eq!(shown.steps_progress.as_deref(), Some("2 of 4 done"));
    assert_eq!(shown.back, None);
}

/// When the flow ends in the open window the same steps stay in the same order, the count goes,
/// and the summary and the kept files arrive. A step's result is read once, however often the
/// window reads the flow.
#[test]
fn the_steps_stay_as_the_flow_ends() {
    let world = morning(half_way());
    let (mut app, _) = opened(&world);
    let before: Vec<String> = window(&app)
        .steps
        .iter()
        .map(|step| step.step.clone())
        .collect();
    for _ in 0..3 {
        app.dispatch(Action::RefreshPending).unwrap();
    }
    ends(&world, RunState::Succeeded, done());
    app.dispatch(Action::RefreshPending).unwrap();
    let shown = window(&app);
    let after: Vec<String> = shown.steps.iter().map(|step| step.step.clone()).collect();
    assert_eq!(after, before);
    assert_eq!(shown.steps_progress, None);
    assert_eq!(shown.summary.as_deref(), Some(SUMMARY));
    assert_eq!(shown.files.len(), 1);
    assert_eq!(shown.links.len(), 1);
    assert_eq!(
        said(&shown),
        [
            ("Finished", DONE),
            ("Skipped, nothing to do", QUIET),
            ("Skipped, nothing to do", QUIET),
            ("Skipped, nothing to do", QUIET)
        ]
    );
    support::record_screen("engine-result-flow-ended", &app);

    let reads = |world: &Rc<RefCell<World>>| {
        world
            .borrow()
            .calls
            .iter()
            .filter(|call| {
                call.op == OperationName::ResultGet.as_str() && call.params["run_id"] == json!(LIST)
            })
            .count()
    };
    // A refresh reads it for the menu's own row, and no more with the window open.
    let refresh = |open: bool| {
        let world = morning(half_way());
        let (mut app, _) = opened(&world);
        if !open {
            app.dispatch(Action::from(WindowAction::CloseResult))
                .unwrap();
        }
        let from = reads(&world);
        app.dispatch(Action::RefreshPending).unwrap();
        reads(&world) - from
    };
    assert_eq!(refresh(true), refresh(false));
}

/// One waiting for the person, beside a step that is done.
#[test]
fn a_flow_waits_for_the_person() {
    let world = morning(vec![
        scanned(),
        waiting(
            support::flow_runs::row("caches", StepLane::Parked),
            WaitingOn::Person,
        ),
        pending("worktrees"),
        pending("downloads"),
    ]);
    let (app, _) = opened(&world);
    let shown = window(&app);
    assert_eq!(said(&shown)[1], ("Waiting for you", RUNNING));
    assert_eq!(shown.steps[1].open, None, "it has no run yet");
    support::record_screen("engine-result-flow-waiting", &app);
}

/// A flow being stopped: the step whose run is being cancelled is stopping, and once the flow
/// ended the ones that never started didn't run.
#[test]
fn a_stopped_flow_says_which_steps_never_ran() {
    let world = morning(half_way());
    {
        let mut held = world.borrow_mut();
        for run_id in [windows::FLOW_RUN, CACHES] {
            held.runs.get_mut(run_id).unwrap().cancellation = Some(
                serde_json::from_value(json!({
                    "requested_at": support::NOW, "principal_id": null, "before_dispatch": false
                }))
                .unwrap(),
            );
        }
    }
    let (mut app, _) = opened(&world);
    assert_eq!(
        said(&window(&app)),
        [
            ("Finished", DONE),
            ("Stopping", RUNNING),
            ("Not started", AHEAD),
            ("Not started", AHEAD)
        ]
    );
    let stopped = StepRow {
        run_state: Some(RunState::Cancelled),
        failed: Some(true),
        ..ran(
            "caches",
            CACHES,
            RunState::Cancelled,
            support::NOW,
            support::NOW,
        )
    };
    ends(
        &world,
        RunState::Cancelled,
        vec![
            scanned(),
            stopped,
            settled("worktrees", StepSettled::Skipped, Some("flow_stopped")),
            // A step the runtime never settled reads the same.
            pending("downloads"),
        ],
    );
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        said(&window(&app)),
        [
            ("Finished", DONE),
            ("Stopped", QUIET),
            ("Didn\u{2019}t run", QUIET),
            ("Didn\u{2019}t run", QUIET)
        ]
    );
}

/// After the flow's file is edited the window still says what the version that runs says: its
/// steps' commands and which of them it keeps come from the run's revision. With that revision
/// gone the file as it is now is all there is.
#[test]
fn an_edit_changes_nothing_of_the_version_that_runs() {
    let world = morning(half_way());
    let source = {
        let mut held = world.borrow_mut();
        let run = held.runs[windows::FLOW_RUN].clone();
        // The edited file runs other commands and keeps nothing.
        let mut edited = graph(
            &run.command,
            &"c".repeat(64),
            &[("scan", "Something else"), ("extra", "A new step")],
        );
        edited.flow.clear();
        held.graphs.insert(run.command.id.clone(), edited);
        let steps: String = STEPS
            .iter()
            .enumerate()
            .map(|(index, (step, _))| {
                format!(
                    "  - {{id: {step}, command: {{id: \"{}\", name: {step}-command}}}}\n",
                    child_id(index)
                )
            })
            .collect();
        let content = format!(
            "---\novercoil: 2\nid: \"{}\"\nname: morning\ntitle: Morning\nrisk: low\ntimeout_seconds: 600\n---\n\n# Morning\n\n## Run\n\n```flow\nkeep: [scan]\nsteps:\n{steps}```\n",
            run.command.id
        );
        let mut source: overcoil_protocol::ops::CommandSourceResult =
            support::file_with(&held, &[]);
        source.full_file_revision = run.full_file_revision.clone();
        source.size = content.len() as u64;
        source.content = content;
        held.revision_sources
            .insert(run.full_file_revision, source.clone());
        source
    };
    let (mut app, _) = opened(&world);
    let titles: Vec<String> = window(&app)
        .steps
        .iter()
        .map(|step| step.title.clone())
        .collect();
    // The first step's command is the edited graph's too, by its ID, so its title is known; the
    // others go by the name the version that runs gives them.
    assert_eq!(
        titles,
        [
            "Something else",
            "A new step",
            "worktrees-command",
            "downloads-command"
        ]
    );
    ends(&world, RunState::Succeeded, done());
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        window(&app).files.len(),
        1,
        "it keeps what the run's version keeps"
    );

    world
        .borrow_mut()
        .revision_sources
        .remove(&source.full_file_revision);
    let (app, _) = opened(&world);
    assert_eq!(window(&app).steps.len(), 4, "the rows are the run's own");
}

/// A long text folds: a flow's by 8 and 6 drawn lines, a command's own by 20 and 16. Its row says
/// how many lines the file has; each text's fold is its own and stays through a step and back,
/// and a result opened anew starts folded.
#[test]
fn a_texts_fold_is_kept_through_a_step() {
    let world = morning(half_way());
    ends(&world, RunState::Succeeded, done());
    let (mut app, _) = opened(&world);
    let fold = |app: &Core| window(app).files[0].fold.clone().unwrap();
    let folded = fold(&app);
    assert!(!folded.open);
    assert_eq!((folded.whole_lines, folded.first_lines), (8, 6));
    assert_eq!(folded.label, "Show all 41 lines");
    assert_eq!(folded.state, strings::RESULT_FOLD_COLLAPSED);
    support::record_screen("engine-result-flow-folded", &app);

    app.dispatch(folded.action.clone()).unwrap();
    let open = fold(&app);
    assert!(open.open);
    assert_eq!(
        (open.label.as_str(), open.state.as_str()),
        ("Show less", "Expanded")
    );
    assert_eq!(
        window(&app).files[0].text.as_deref(),
        Some(report().trim_end())
    );
    support::record_screen("engine-result-flow-unfolded", &app);

    // The step's own result starts folded, and folds as a command's.
    app.dispatch(window(&app).steps[0].open.clone().unwrap())
        .unwrap();
    let step = fold(&app);
    assert_eq!((step.whole_lines, step.first_lines), (20, 16));
    assert!(!step.open);
    support::record_screen("engine-result-long-text", &app);
    app.dispatch(window(&app).back.unwrap().action).unwrap();
    assert!(fold(&app).open, "as it was left");
    app.dispatch(fold(&app).action).unwrap();
    assert!(!fold(&app).open);

    app.dispatch(fold(&app).action).unwrap();
    app.dispatch(Action::from(WindowAction::OpenResult {
        run_id: windows::FLOW_RUN.to_owned(),
    }))
    .unwrap();
    assert!(!fold(&app).open);
}

/// Long output has the same row under its last 12 lines, with how many the run wrote.
#[test]
fn long_output_has_the_same_row() {
    let world = windows::world();
    let lines: Vec<String> = (1..=240).map(|line| format!("line {line}")).collect();
    let lines: Vec<(&str, &str)> = lines.iter().map(|line| ("stdout", line.as_str())).collect();
    windows::end_run(
        &world,
        &windows::Ending {
            state: RunState::Failed,
            started_at: "2026-09-15T07:00:00.000Z",
            seconds: 14,
            exit_code: 1,
            report: None,
            lines: &lines,
        },
    );
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let mut app = windows::refreshed(&world);
    app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
        .unwrap();
    let output = window(&app).output.unwrap();
    let fold = output.fold.unwrap();
    assert_eq!(
        (output.lines.len(), fold.label.as_str()),
        (12, "Show all 240 lines")
    );
    app.dispatch(fold.action).unwrap();
    let output = window(&app).output.unwrap();
    let fold = output.fold.unwrap();
    assert_eq!(
        (output.lines.len(), fold.label.as_str()),
        (240, "Show less")
    );
    assert_eq!(strings::result_show_all(1), "Show the whole line");
}
