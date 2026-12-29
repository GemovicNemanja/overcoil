//! What a run's result shows of the files it names (`spec/design/core-screens.md`, run result): a
//! text file's words in full, read through the runtime and escaped, and the card for every other
//! file; and the output, left out when a file already says it.

use overcoil_app::core::{Action, ResultWindowView, WindowAction, strings};
use overcoil_protocol::ops::{ArtifactRemovalReason, BoundValue, Masked, RunState};

use crate::support;
use crate::windows::helpers as windows;

/// The bound on the file text one window shows, as the spec states it.
const BOUND: usize = 65_536;

#[cfg(test)]
mod helpers {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::rc::Rc;
    use support::World;

    /// The example run ended well with `files` kept as artifacts and named as deliverables, and
    /// `lines` as its output.
    pub fn ended(files: &[(&str, &[u8])], lines: &[(&str, &str)]) -> Rc<RefCell<World>> {
        let world = windows::world();
        let deliverables: Vec<_> = files
            .iter()
            .map(|(name, _)| json!({"path": name}))
            .collect();
        windows::end_run(
            &world,
            &windows::Ending {
                state: RunState::Succeeded,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 14,
                exit_code: 0,
                report: Some(json!({
                    "overcoil_result": 1,
                    "status": "complete",
                    "summary": "Wrote the files.",
                    "deliverables": deliverables,
                })),
                lines,
            },
        );
        for (name, bytes) in files {
            windows::keep_artifact(&world, name, bytes);
        }
        world
    }

    pub fn open(world: &Rc<RefCell<World>>) -> ResultWindowView {
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = windows::refreshed(world);
        app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
            .unwrap();
        app.state().result_window.clone().unwrap()
    }

    /// The text shown for each file, in the result's order.
    pub fn texts(window: &ResultWindowView) -> Vec<Option<&str>> {
        window
            .files
            .iter()
            .map(|file| file.text.as_deref())
            .collect()
    }
}

use helpers::*;

/// A text file shows its whole text with its line breaks, under what the routine calls it, or its
/// name when it gave no label, with Open, whatever its
/// extension; Markdown and addresses in it stay the characters the routine wrote.
#[test]
fn a_text_file_shows_its_whole_text() {
    let message =
        "Good morning.\n\n# 3 pull requests\n- [one](https://example.com/1)\n<b>two</b>\n";
    let world = ended(&[("message.md", message.as_bytes())], &[("stdout", "done")]);
    let window = open(&world);
    assert_eq!(texts(&window), [Some(message.trim_end_matches('\n'))]);
    assert_eq!(window.files[0].name, "message.md");
    assert_eq!(window.files[0].open_label, strings::RESULT_OPEN);
    assert!(window.links.is_empty());
    assert_eq!(window.output.unwrap().lines.len(), 1);

    // A label heads the text on one line and escaped; a blank one is none, and a card keeps the
    // file's name.
    for (label, bytes, name) in [
        (
            "Today\u{2019}s\nmessage",
            &b"words"[..],
            "Today\u{2019}s\\x0amessage",
        ),
        ("  ", b"words", "message.md"),
        ("Message", b"\xff", "message.md"),
    ] {
        let world = ended(&[("message.md", bytes)], &[]);
        for result in world.borrow_mut().results.values_mut() {
            if let Some(report) = &mut result.result {
                report["deliverables"][0]["label"] = label.into();
            }
        }
        assert_eq!(open(&world).files[0].name, name, "{label:?}");
    }
}

/// Control and invisible characters are written as the output log writes them, a tab kept.
#[test]
fn a_files_text_is_escaped_as_output_is() {
    let world = ended(
        &[(
            "notes.txt",
            "a\u{1b}[31mb\tc\u{202e}d\r\nnext\u{200b}".as_bytes(),
        )],
        &[],
    );
    assert_eq!(
        texts(&open(&world)),
        [Some("a\\x1b[31mb\tc\\u{202e}d\\x0d\nnext\\u{200b}")]
    );
}

/// A file that isn't UTF-8, holds nothing to read, is no longer kept or lies outside the run's
/// artifact directory keeps its card.
#[test]
fn a_file_without_readable_text_keeps_its_card() {
    let world = ended(
        &[
            ("chart.png", b"\x89PNG\r\n"),
            ("late.txt", b"text, then \xff"),
            ("empty.txt", b""),
            ("blank.txt", b" \n\n"),
            ("gone.txt", b"words"),
            ("/Users/someone/Feedback/today.md", b"words"),
        ],
        &[],
    );
    {
        let mut held = world.borrow_mut();
        for artifact in held.artifacts.values_mut().flatten() {
            if artifact.name == "gone.txt" {
                artifact.removed_at = Some("2026-09-15T08:00:00.000Z".to_owned());
                artifact.removal_reason = Some(ArtifactRemovalReason::Expired);
            }
        }
    }
    let window = open(&world);
    assert_eq!(texts(&window), [None; 6]);
    // A file at the top of the artifact directory has no folder to name.
    assert_eq!(window.files[0].folder, "");
    let read: Vec<String> = world
        .borrow()
        .artifact_reads
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    assert!(!read.iter().any(|name| name.starts_with('/')), "{read:?}");
}

/// The window's files share one bound: a file of exactly the bound shows, one byte more keeps the
/// card, and a file that would pass what the ones before it left keeps its card while a later one
/// that fits still shows. No read asks for more than is left.
#[test]
fn file_text_is_bounded_across_the_window() {
    let full = vec![b'a'; BOUND];
    let over = vec![b'a'; BOUND + 1];
    assert!(texts(&open(&ended(&[("a.txt", &full)], &[])))[0].is_some());
    assert_eq!(texts(&open(&ended(&[("a.txt", &over)], &[]))), [None]);

    let most = vec![b'a'; BOUND - 10];
    let world = ended(
        &[
            ("most.txt", &most),
            ("eleven.txt", b"eleven byte"),
            ("ten.txt", b"ten bytes."),
            ("none.txt", b"x"),
        ],
        &[],
    );
    let window = open(&world);
    let shown: Vec<bool> = texts(&window).iter().map(Option::is_some).collect();
    assert_eq!(shown, [true, false, true, false]);
    let asked: Vec<u64> = world.borrow().artifact_reads.iter().map(|r| r.1).collect();
    assert_eq!(asked, [BOUND as u64, 10, 10]);
}

/// The runtime redacts output and never files, so a run given a value its output is redacted of,
/// a saved secret or a sensitive input, or whose record doesn't say what it was given, reads no
/// file and keeps every card.
#[test]
fn a_run_given_a_redacted_value_shows_no_file_text() {
    for case in ["secret", "sensitive input", "unrecorded"] {
        let world = ended(&[("message.md", b"token")], &[]);
        {
            let mut held = world.borrow_mut();
            let run = held.runs.values_mut().next().unwrap();
            match case {
                "secret" => {
                    let variables = run.environment.as_mut().unwrap();
                    let mut secret = variables[0].clone();
                    secret.source = overcoil_protocol::ops::EnvSource::Secret;
                    secret.slot = Some("slack_token".to_owned());
                    variables.push(secret);
                }
                "sensitive input" => {
                    let masked = Masked {
                        masked: true,
                        param: None,
                    };
                    run.inputs
                        .insert("password".to_owned(), BoundValue::Masked(masked));
                }
                _ => run.environment = None,
            }
        }
        assert_eq!(texts(&open(&world)), [None], "{case}");
        assert!(world.borrow().artifact_reads.is_empty(), "{case}");
    }
}

/// Output that is the text of a file shown in full isn't shown again; output that says anything
/// else, on standard error too, or whose file kept its card, is.
#[test]
fn output_a_file_already_says_is_left_out() {
    let message: &[u8] = b"Good morning.\n\nAll clear.\n";
    let same = [
        ("stdout", "Good morning."),
        ("stdout", ""),
        ("stdout", "All clear."),
    ];
    assert_eq!(open(&ended(&[("m.md", message)], &same)).output, None);
    // The last line feed is the only difference allowed.
    assert_eq!(
        open(&ended(&[("m.md", b"Good morning.\n\nAll clear.")], &same)).output,
        None
    );

    let mut more = same.to_vec();
    more.push(("stdout", "Saved."));
    assert!(open(&ended(&[("m.md", message)], &more)).output.is_some());
    let mut failed = same.to_vec();
    failed[2].0 = "stderr";
    assert!(open(&ended(&[("m.md", message)], &failed)).output.is_some());
    let card = open(&ended(&[("m.md", b"\xff")], &same));
    assert!(card.output.is_some());
}

/// A flow's result (`spec/design/core-screens.md`, run result, a flow's run).
#[cfg(test)]
pub(crate) mod flows {
    use super::*;
    use crate::windows::flow_results::{ended_flow, flow_result, step_result, step_run};
    use overcoil_app::core::{Effect, StepLineMark};
    use overcoil_protocol::ops::{StepLane, StepRow, StepSettled};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;
    use support::World;
    use support::flow_runs::row;

    const SCAN: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6q1";
    const CACHES: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6q2";
    const PRUNE: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6q3";

    pub const REPORT: &str = "# Cleanup candidates\n\n- 10 downloads older than a week, 2 GB\n- 5 old archives, 1 GB\n- [the clean-up log](https://ci.example.com/cleanup)\n";

    /// A step's report with its `files`, each a path and a label, and `links`.
    fn report(summary: &str, files: &[(&str, &str)], links: Value) -> Value {
        let files: Vec<Value> = files
            .iter()
            .map(|(path, label)| json!({"path": path, "label": label}))
            .collect();
        json!({
            "overcoil_result": 2, "status": "complete", "summary": summary, "checks": [],
            "deliverables": files, "findings": null, "links": links,
        })
    }

    fn settled(step: &str, how: StepSettled, reason: Option<&str>) -> StepRow {
        StepRow {
            settled: Some(how),
            reason: reason.map(str::to_owned),
            failed: Some(false),
            ..row(step, StepLane::Settled)
        }
    }

    fn ran(step: &str, run_id: &str, state: RunState) -> StepRow {
        StepRow {
            run_id: Some(run_id.to_owned()),
            run_state: Some(state),
            failed: Some(state != RunState::Succeeded),
            ..settled(step, StepSettled::Ran, None)
        }
    }

    /// `Daily morning cleanup` ended: `scan` wrote a report and a chart, `caches` a report,
    /// `prune` a list the flow didn't keep, and three steps ran nothing. `flow` is the members
    /// of its file's flow block beside its steps.
    pub fn cleanup(flow: Value) -> Rc<RefCell<World>> {
        let world = windows::world();
        let titles = [
            ("scan", "Find cleanup candidates"),
            ("caches", "Clear old caches"),
            ("prune", "Prune worktrees"),
            ("remove", "Remove the candidates"),
            ("notify", "Tell the team"),
        ];
        let mut children = Vec::new();
        for (run_id, state, exit, said) in [
            (
                SCAN,
                RunState::Succeeded,
                0,
                report(
                    "Found 20 candidates, 3 GB.",
                    &[("chart.png", "Chart"), ("report.md", "Cleanup candidates")],
                    json!([{"label": "Disk report", "url": "https://ci.example.com/disk/7"}]),
                ),
            ),
            (
                CACHES,
                RunState::Succeeded,
                0,
                report("Freed 2 GB.", &[("caches.txt", "")], json!([])),
            ),
            (
                PRUNE,
                RunState::Failed,
                1,
                report(
                    "One worktree is locked.",
                    &[("pruned.txt", "Pruned")],
                    json!([]),
                ),
            ),
        ] {
            let mut run = step_run(&world, run_id, state);
            run.flow = None;
            let read = step_result(&run, exit, Some(said));
            children.push((run, Some(read)));
        }
        ended_flow(
            &world,
            RunState::Succeeded,
            Some(flow_result(
                "succeeded",
                "Found 20 candidates, 3 GB.",
                json!([]),
                json!({}),
            )),
            vec![
                ran("scan", SCAN, RunState::Succeeded),
                ran("caches", CACHES, RunState::Succeeded),
                ran("prune", PRUNE, RunState::Failed),
                settled("remove", StepSettled::Offered, Some("person_offer")),
                settled("notify", StepSettled::Skipped, Some("condition")),
            ],
            children,
        );
        for (run_id, name, bytes) in [
            (SCAN, "chart.png", &b"\x89PNG\r\n"[..]),
            (SCAN, "report.md", REPORT.as_bytes()),
            (CACHES, "caches.txt", b"Homebrew: 1 GB\nnpm: 1 GB\n"),
            (PRUNE, "pruned.txt", b"none"),
        ] {
            windows::keep_artifact_of(&world, run_id, name, bytes);
        }
        {
            let mut held = world.borrow_mut();
            // The runtime removes at the flow's end what `keep` doesn't name.
            for artifact in held.artifacts.get_mut(PRUNE).unwrap() {
                artifact.removed_at = Some("2026-09-15T08:00:00.000Z".to_owned());
            }
            let command = held.runs[windows::FLOW_RUN].command.clone();
            let id = |index: usize| format!("5a4b3c2d-1e0f-4a9b-8c7d-0000000000{index:02}");
            let steps: Vec<Value> = titles
                .iter()
                .enumerate()
                .map(|(index, (step, _))| {
                    json!({"step": step, "kind": "call", "scope": null, "child": id(index),
                           "follows": [], "always": false, "detached": false})
                })
                .collect();
            let children: Vec<Value> = titles
                .iter()
                .enumerate()
                .map(|(index, (step, title))| {
                    json!({"command_id": id(index), "kind": "command", "resolved": true,
                           "name": step, "title": title, "risk": null, "review_state": null,
                           "agent_routine": false, "pin": null})
                })
                .collect();
            let graph = json!({
                "command": serde_json::to_value(&command).unwrap(),
                "full_file_revision": "a".repeat(64),
                "executable_digest": "b".repeat(64),
                "flow": flow, "steps": steps, "children": children, "edges": [], "scratch": [],
            });
            held.graphs
                .insert(command.id, serde_json::from_value(graph).unwrap());
        }
        world
    }

    pub fn open(world: &Rc<RefCell<World>>) -> (support::Core, ResultWindowView) {
        let mut app = windows::refreshed(world);
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: windows::FLOW_RUN.to_owned(),
        }))
        .unwrap();
        let window = app.state().result_window.clone().unwrap();
        (app, window)
    }

    fn names(window: &ResultWindowView) -> Vec<(&str, bool)> {
        window
            .files
            .iter()
            .map(|file| (file.name.as_str(), file.text.is_some()))
            .collect()
    }

    /// A flow's result shows the texts of the steps it keeps, in step order and headed by their
    /// labels, then their other files and links; nothing of a step it doesn't keep; and every
    /// step with how it settled. Pressing a step that ran opens its run's result.
    #[test]
    fn a_flow_shows_the_files_of_the_steps_it_keeps_and_every_step() {
        let world = cleanup(json!({"keep": ["scan", "caches"], "result": "prune"}));
        let (mut app, window) = open(&world);
        assert_eq!(
            names(&window),
            [
                ("Cleanup candidates", true),
                ("caches.txt", true),
                ("chart.png", false)
            ]
        );
        assert_eq!(window.files[0].text.as_deref(), Some(REPORT.trim_end()));
        // Open names the step run's own artifact.
        let Effect::OpenPath { path } = &window.files[0].open else {
            panic!("a file opens its path");
        };
        assert!(
            path.ends_with(&format!("runs/{SCAN}/artifacts/report.md")),
            "{path}"
        );
        let links: Vec<&str> = window
            .links
            .iter()
            .map(|link| link.label.as_str())
            .collect();
        assert_eq!(links, ["Disk report"]);
        assert_eq!(window.output, None);

        assert_eq!(window.steps_title.as_deref(), Some(strings::RESULT_STEPS));
        let steps: Vec<_> = window
            .steps
            .iter()
            .map(|step| {
                (
                    step.title.as_str(),
                    step.state.as_str(),
                    step.mark,
                    step.summary.as_deref(),
                    step.open.is_some(),
                )
            })
            .collect();
        assert_eq!(
            steps,
            [
                (
                    "Find cleanup candidates",
                    "Finished",
                    StepLineMark::Done,
                    Some("Found 20 candidates, 3 GB."),
                    true
                ),
                (
                    "Clear old caches",
                    "Finished",
                    StepLineMark::Done,
                    Some("Freed 2 GB."),
                    true
                ),
                (
                    "Prune worktrees",
                    "Failed",
                    StepLineMark::Failed,
                    Some("One worktree is locked."),
                    true
                ),
                (
                    "Remove the candidates",
                    "Offered to you",
                    StepLineMark::Stopped,
                    None,
                    false
                ),
                (
                    "Tell the team",
                    "Skipped, nothing to do",
                    StepLineMark::Stopped,
                    None,
                    false
                ),
            ]
        );
        let press = window.steps[1].open.clone().unwrap();
        app.dispatch(press).unwrap();
        let step = app.state().result_window.clone().unwrap();
        assert_eq!(step.run_id, CACHES);
        assert_eq!(names(&step), [("caches.txt", true)]);
        assert!(step.steps.is_empty());
        assert_eq!(step.steps_title, None);
        // The back row leads to the flow's result again, which has none of its own.
        assert_eq!(window.back, None);
        let back = step.back.expect("a step's result leads back");
        assert_eq!(back.label, window.title);
        assert_eq!(
            back.accessibility_label,
            format!("Back to {}", window.title)
        );
        app.dispatch(back.action).unwrap();
        assert_eq!(app.state().result_window.clone().unwrap(), window);

        // The same step's result opened any other way, from a step's result too, has none.
        app.dispatch(window.steps[1].open.clone().unwrap()).unwrap();
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: CACHES.to_owned(),
        }))
        .unwrap();
        let step = app.state().result_window.clone().unwrap();
        assert_eq!((step.run_id.as_str(), step.back), (CACHES, None));
        app.dispatch(Action::from(WindowAction::ResultBack))
            .unwrap();
        assert_eq!(app.state().result_window.clone().unwrap().run_id, CACHES);
    }

    /// A flow that keeps no step shows its `result` steps' links, and their files that are
    /// still there; the runtime removed the rest when the flow ended, so they have no card to
    /// open nothing with.
    #[test]
    fn a_flow_that_keeps_nothing_shows_its_result_steps() {
        let world = cleanup(json!({"result": ["scan", "prune"]}));
        for artifact in world.borrow_mut().artifacts.values_mut().flatten() {
            artifact.removed_at = Some("2026-09-15T08:00:00.000Z".to_owned());
        }
        let folder = "/Users/someone/Reports/disk.md";
        {
            let mut held = world.borrow_mut();
            let read = held.results.get_mut(SCAN).unwrap().result.as_mut().unwrap();
            read["deliverables"] =
                json!([{"path": folder, "label": "Disk"}, {"path": "report.md"}]);
        }
        let (_, window) = open(&world);
        assert_eq!(names(&window), [("disk.md", false)]);
        assert_eq!(window.links.len(), 1);
        assert_eq!(window.steps.len(), 5);
        assert!(world.borrow().artifact_reads.is_empty());
    }

    /// The bound on file text is the window's, across its steps, and a step given a value its
    /// output is redacted of shows its files as cards.
    #[test]
    fn a_flows_files_share_the_bound_and_keep_to_redaction() {
        let world = cleanup(json!({"keep": ["scan", "caches"]}));
        let most = vec![b'a'; BOUND - 5];
        world
            .borrow_mut()
            .artifact_bytes
            .insert((SCAN.to_owned(), "report.md".to_owned()), most);
        let (_, window) = open(&world);
        assert_eq!(
            names(&window),
            [
                ("Cleanup candidates", true),
                ("chart.png", false),
                ("caches.txt", false)
            ]
        );

        let world = cleanup(json!({"keep": ["scan", "caches"]}));
        world.borrow_mut().runs.get_mut(SCAN).unwrap().environment = None;
        let (_, window) = open(&world);
        assert_eq!(
            names(&window),
            [
                ("caches.txt", true),
                ("chart.png", false),
                ("report.md", false)
            ]
        );
    }

    /// A kept step that is a flow shows what its own flow shows.
    #[test]
    fn a_kept_sub_flow_shows_what_it_kept() {
        let world = cleanup(json!({"keep": ["scan", "caches"]}));
        let outer = "run_01j9t0a0b2c4d6e8f0g2h4j6q9";
        {
            let mut held = world.borrow_mut();
            let mut run = held.runs[windows::FLOW_RUN].clone();
            run.run_id = outer.to_owned();
            run.command.id = "5a4b3c2d-1e0f-4a9b-8c7d-000000000099".to_owned();
            let mut read = held.results[windows::FLOW_RUN].clone();
            read.run_id = outer.to_owned();
            let mut graph = held.graphs[&held.runs[windows::FLOW_RUN].command.id].clone();
            graph.flow = json!({"keep": ["scan"]}).as_object().unwrap().clone();
            held.graphs.insert(run.command.id.clone(), graph);
            held.step_rows.insert(
                outer.to_owned(),
                vec![ran("scan", windows::FLOW_RUN, RunState::Succeeded)],
            );
            held.results.insert(outer.to_owned(), read);
            held.runs.insert(outer.to_owned(), run);
        }
        let mut app = windows::refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: outer.to_owned(),
        }))
        .unwrap();
        let window = app.state().result_window.clone().unwrap();
        assert_eq!(names(&window).len(), 3);
        assert_eq!(names(&window)[0], ("Cleanup candidates", true));
        assert_eq!(window.steps.len(), 1);

        // Two steps in, the back row leads out one flow a press.
        let press = |app: &mut support::Core, action: Action| {
            app.dispatch(action).unwrap();
            app.state().result_window.clone().unwrap()
        };
        let inner = press(&mut app, window.steps[0].open.clone().unwrap());
        assert_eq!(inner.run_id, windows::FLOW_RUN);
        let step = press(&mut app, inner.steps[0].open.clone().unwrap());
        assert_eq!(step.run_id, SCAN);
        assert_eq!(step.back.as_ref().unwrap().label, inner.title);
        let shown = press(&mut app, step.back.unwrap().action);
        assert_eq!(shown, inner);
        let shown = press(&mut app, shown.back.unwrap().action);
        assert_eq!(shown, window);

        // A flow's result that can't be read again leaves the step's where it was.
        let inner = press(&mut app, window.steps[0].open.clone().unwrap());
        world.borrow_mut().runs.remove(outer);
        app.dispatch(inner.back.clone().unwrap().action).ok();
        assert_eq!(app.state().result_window.clone().unwrap().back, inner.back);
    }

    /// Every reason `spec/protocol/operations.md` gives a skipped step has the words of its own
    /// the design lists.
    #[test]
    fn every_skip_reason_has_words() {
        let spec = overcoil_fixtures::spec_text("protocol/operations.md").unwrap();
        let reasons: Vec<&str> = spec
            .lines()
            .filter(|line| line.contains("| `skipped` |"))
            .filter_map(|line| line.split('`').nth(1))
            .collect();
        assert_eq!(reasons.len(), 11, "{reasons:?}");
        let other = strings::result_step_skipped(None);
        let design = overcoil_fixtures::spec_text("design/core-screens.md").unwrap();
        for reason in reasons {
            let words = strings::result_step_skipped(Some(reason));
            assert_ne!(words, other, "{reason}");
            let row = format!("| `{reason}` | \"{words}\" |");
            assert!(design.contains(&row), "{row}");
        }
    }

    /// Result Flow: the flow's kept report, its links and its steps.
    #[test]
    fn result_flow() {
        let world = cleanup(json!({"keep": ["scan", "caches"]}));
        for run in world.borrow_mut().runs.values_mut() {
            if run.run_id == windows::FLOW_RUN {
                run.command.title = Some("Daily morning cleanup".to_owned());
            }
        }
        let (mut app, window) = open(&world);
        support::record_screen("engine-result-flow", &app);
        // The first step's result, opened from the flow's.
        app.dispatch(window.steps[0].open.clone().unwrap()).unwrap();
        support::record_screen("engine-result-step", &app);
    }
}
