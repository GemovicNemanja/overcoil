//! What Copy details puts on the pasteboard (`spec/design/core-screens.md`, what Copy details
//! carries): everything the result can show, whole, for a flow that finished, failed or runs and
//! for a command; the rule for files of a run given a secret; the bound; and that what Fix with
//! hands an agent is no part of it.

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{Action, Effect, WindowAction, strings};
use overcoil_protocol::ops::{EnvSource, RunState, StepSettled};
use serde_json::json;

use crate::flow_steps::helpers as flow;
use crate::support::{self, Core, World};
use crate::windows::helpers as windows;

#[cfg(test)]
mod helpers {
    use super::*;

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

    /// The example command's run ended as `ending`, opened.
    pub fn command(ending: &windows::Ending<'_>, world: &Rc<RefCell<World>>) -> Core {
        windows::end_run(world, ending);
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = windows::refreshed(world);
        app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
            .unwrap();
        app
    }

    /// Puts `text` on `run_id`'s standard output.
    pub fn wrote(world: &Rc<RefCell<World>>, run_id: &str, text: &str) {
        let chunk = serde_json::from_value(json!({
            "kind": "data", "stream": "stdout", "seq": 1, "offset": 0, "length": text.len(),
            "encoding": "utf8", "data": text, "redacted": false
        }))
        .unwrap();
        world
            .borrow_mut()
            .outputs
            .insert(run_id.to_owned(), vec![chunk]);
    }
}

use helpers::*;

/// A morning flow, finished: its facts in the window's words with the day in full in
/// the Mac's own time, its summary, every step with its own, the kept report whole though the
/// window folds it, and the link's whole address.
#[test]
fn a_finished_flow_copies_its_steps_and_its_report() {
    let world = flow::morning(flow::half_way());
    flow::ends(&world, RunState::Succeeded, flow::done());
    let (mut app, _) = flow::opened(&world);
    let expected = format!(
        "Daily morning cleanup\n\
         Finished \u{b7} Sep 15, 2026 at 10:00 \u{b7} manually \u{b7} took 1m 24s\n\
         Run {run}\n\
         \n\
         {summary}\n\
         \n\
         Steps\n\
         1. List what the morning cleanup can clear: Finished \u{b7} took 41s\n   \
            {summary}\n\
         2. Clear developer caches: Skipped, nothing to do\n\
         3. Remove clean, merged worktrees: Skipped, nothing to do\n\
         4. Remove old downloads: Skipped, nothing to do\n\
         \n\
         Cleanup candidates\n\
         {report}\n\
         \n\
         Links\n\
         Disk report: https://ci.example.com/disk/7",
        run = windows::FLOW_RUN,
        summary = flow::SUMMARY,
        report = flow::report().trim_end(),
    );
    let text = copied(&mut app);
    assert_eq!(text, expected);
}

/// A step that failed adds why, its exit code and the last 40 lines it wrote, saying how many
/// came before them.
#[test]
fn a_failed_step_copies_why_and_its_last_lines() {
    let world = flow::morning(flow::half_way());
    let written: String = (1..=50)
        .map(|line| format!("prune: line {line}\n"))
        .collect();
    wrote(&world, flow::WORKTREES, &written);
    flow::ends(
        &world,
        RunState::Failed,
        vec![
            flow::scanned(),
            flow::settled("caches", StepSettled::Skipped, Some("condition")),
            flow::ran(
                "worktrees",
                flow::WORKTREES,
                RunState::Failed,
                "2026-09-15T08:00:54.000Z",
                "2026-09-15T08:00:56.000Z",
            ),
            flow::settled(
                "downloads",
                StepSettled::Skipped,
                Some("stopped_by_failure"),
            ),
        ],
    );
    let (mut app, _) = flow::opened(&world);
    let text = copied(&mut app);
    let tail: String = (11..=50)
        .map(|line| format!("   prune: line {line}\n"))
        .collect();
    let step = format!(
        "3. Remove clean, merged worktrees: Failed \u{b7} took 2s\n   \
         One worktree is locked.\n   \
         Exit code 1 \u{b7} this command accepts 0\n   \
         Last lines of output:\n   \
         [10 earlier lines left out]\n{tail}\
         4. Remove old downloads: Skipped after a failure\n"
    );
    assert!(text.contains(&step), "{text}");
    assert!(
        text.starts_with("Daily morning cleanup\nFailed \u{b7} "),
        "{text}"
    );
    assert!(text.contains("stopped after 1m 24s"), "{text}");
}

/// A flow under way copies what is known so far.
#[test]
fn a_running_flow_copies_what_is_known() {
    let world = flow::morning(flow::half_way());
    let (mut app, _) = flow::opened(&world);
    let text = copied(&mut app);
    let expected = format!(
        "Daily morning cleanup\n\
         Running \u{b7} Sep 15, 2026 at 10:00 \u{b7} manually \u{b7} 48s\n\
         Run {}\n\
         \n\
         Steps\n\
         1. List what the morning cleanup can clear: Finished \u{b7} took 41s\n   \
            {}\n\
         2. Clear developer caches: Running \u{b7} 6s\n\
         3. Remove clean, merged worktrees: Not started\n\
         4. Remove old downloads: Not started",
        windows::FLOW_RUN,
        flow::SUMMARY
    );
    assert_eq!(text, expected);
}

/// A command copies its summary, its checks, each file's text under its heading, the path of a
/// file the window shows as a card, its output with how it ended, and its links. Text is as
/// written but for the characters that would hide in it.
#[test]
fn a_command_copies_all_its_result_shows() {
    let world = windows::world();
    windows::keep_artifact(
        &world,
        "message.md",
        "Good morning.\n\nAll\u{200b} clear.\n".as_bytes(),
    );
    windows::keep_artifact(&world, "chart.png", b"\x89PNG\r\n");
    let report = json!({
        "overcoil_result": 2, "status": "complete", "summary": "Wrote today\u{2019}s message.",
        "deliverables": [
            {"path": "message.md", "label": "Message"},
            {"path": "chart.png", "label": "Chart"}
        ],
        "checks": [{"name": "tests", "ok": true}, {"name": "lint", "ok": false}],
        "findings": null,
        "links": [{"label": "Pull request 100", "url": "https://code.example.com/pull/100?q=a#f"}],
    });
    let ending = windows::Ending {
        state: RunState::Succeeded,
        started_at: "2026-09-15T07:00:00.000Z",
        seconds: 14,
        exit_code: 0,
        report: Some(report),
        lines: &[("stdout", "saved"), ("stderr", "one warning")],
    };
    let mut app = command(&ending, &world);
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let title = app.state().result_window.clone().unwrap().title;
    let expected = format!(
        "{title}\n\
         Finished \u{b7} Sep 15, 2026 at 09:00 \u{b7} scheduled \u{b7} took 14s\n\
         Run {run_id}\n\
         \n\
         Wrote today\u{2019}s message.\n\
         \n\
         Checks \u{b7} 1 of 2 passed\n\
         Passed: tests\n\
         Failed: lint\n\
         \n\
         Message\n\
         Good morning.\n\
         \n\
         All\\u{{200b}} clear.\n\
         \n\
         Files\n\
         /tmp/overcoil-fixture-support/runs/{run_id}/artifacts/chart.png\n\
         \n\
         Output \u{b7} Exit code 0 \u{b7} accepted by this command\n\
         saved\n\
         one warning\n\
         \n\
         Links\n\
         Pull request 100: https://code.example.com/pull/100?q=a#f"
    );
    assert_eq!(copied(&mut app), expected);
}

/// Output that is a file's text is named rather than copied twice, with its exit code; a failure
/// that wrote nothing says so; and empty parts are left out.
#[test]
fn output_is_said_once_and_empty_parts_are_left_out() {
    let ending = |state, exit_code, report, lines| windows::Ending {
        state,
        started_at: "2026-09-15T07:00:00.000Z",
        seconds: 14,
        exit_code,
        report,
        lines,
    };
    let world = windows::world();
    windows::keep_artifact(&world, "m.md", b"All clear.");
    let report = json!({"overcoil_result": 1, "status": "complete", "summary": "",
                        "deliverables": [{"path": "m.md"}]});
    let mut app = command(
        &ending(
            RunState::Succeeded,
            0,
            Some(report),
            &[("stdout", "All clear.")],
        ),
        &world,
    );
    let text = copied(&mut app);
    assert!(
        text.ends_with(
            "\n\nm.md\nAll clear.\n\nOutput \u{b7} Exit code 0 \u{b7} accepted by this command\nThe same as m.md above."
        ),
        "{text}"
    );

    let world = windows::world();
    let mut app = command(&ending(RunState::Failed, 1, None, &[]), &world);
    let text = copied(&mut app);
    assert!(
        text.ends_with(
            "\n\nOutput \u{b7} Exit code 1 \u{b7} this command accepts 0\nIt printed nothing."
        ),
        "{text}"
    );

    let world = windows::world();
    let mut app = command(&ending(RunState::Succeeded, 0, None, &[]), &world);
    assert_eq!(copied(&mut app).lines().count(), 3, "the facts alone");
}

/// The files of a run given a saved secret are named by their paths and never read, a command's
/// own as a flow's step's, step by step.
#[test]
fn a_run_given_a_secret_copies_no_files_text() {
    let give = |world: &Rc<RefCell<World>>, run_id: &str| {
        let mut held = world.borrow_mut();
        let variables = held
            .runs
            .get_mut(run_id)
            .unwrap()
            .environment
            .as_mut()
            .unwrap();
        let mut secret = variables[0].clone();
        secret.source = EnvSource::Secret;
        secret.slot = Some("slack_token".to_owned());
        variables.push(secret);
    };
    let world = flow::morning(flow::half_way());
    flow::ends(&world, RunState::Succeeded, flow::done());
    give(&world, flow::LIST);
    let (mut app, _) = flow::opened(&world);
    let text = copied(&mut app);
    assert!(!text.contains("CACHES KEPT"), "{text}");
    let path = format!("runs/{}/artifacts/report.md", flow::LIST);
    assert!(
        text.contains(&format!("\n\nFiles\n/tmp/overcoil-fixture-support/{path}")),
        "{text}"
    );
    assert!(world.borrow().artifact_reads.is_empty());

    let world = windows::world();
    windows::keep_artifact(&world, "message.md", b"xoxb-1");
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    give(&world, &run_id);
    let ending = windows::Ending {
        state: RunState::Succeeded,
        started_at: "2026-09-15T07:00:00.000Z",
        seconds: 14,
        exit_code: 0,
        report: Some(
            json!({"overcoil_result": 1, "status": "complete", "summary": "Sent.",
                            "deliverables": [{"path": "message.md", "label": "Message"}]}),
        ),
        lines: &[("stdout", "sent with [redacted]")],
    };
    let mut app = command(&ending, &world);
    let text = copied(&mut app);
    assert!(
        !text.contains("xoxb-1") && text.contains("artifacts/message.md"),
        "{text}"
    );
    assert!(
        text.contains("sent with [redacted]"),
        "output is the runtime's, redacted: {text}"
    );
    assert!(world.borrow().artifact_reads.is_empty());
}

/// Past the bound the output's first lines go, and the text says how many: the summary, the exit
/// code and the links stay.
#[test]
fn the_bound_cuts_output_and_says_so() {
    let line = "x".repeat(99);
    let lines: Vec<(&str, &str)> = vec![("stdout", line.as_str()); 4000];
    let world = windows::world();
    let mut app = command(
        &windows::Ending {
            state: RunState::Failed,
            started_at: "2026-09-15T07:00:00.000Z",
            seconds: 14,
            exit_code: 1,
            report: Some(json!({
                "overcoil_result": 2, "status": "failed", "summary": "It broke.", "checks": [],
                "deliverables": [], "findings": null,
                "links": [{"label": "Log", "url": "https://ci.example.com/9"}],
            })),
            lines: &lines,
        },
        &world,
    );
    let text = copied(&mut app);
    assert!(
        text.len() <= 262_144 && text.len() > 262_144 - 300,
        "{}",
        text.len()
    );
    let kept = text.lines().filter(|said| *said == line).count();
    let cut = format!(
        "Output \u{b7} Exit code 1 \u{b7} this command accepts 0\n[{} earlier lines left out]\n{line}\n",
        4000 - kept
    );
    assert!(text.contains(&cut));
    assert!(text.contains("\n\nIt broke.\n\n"));
    assert!(text.ends_with("\n\nLinks\nLog: https://ci.example.com/9"));
}

/// What Fix with hands an agent is its own: the prompt is the same fixed words, with nothing of
/// what Copy details carries.
#[test]
fn fix_with_hands_over_what_it_did() {
    let (_, mut app) = crate::fix_press::helpers::failed();
    let details = copied(&mut app);
    app.dispatch(Action::from(WindowAction::CopyFixPrompt))
        .unwrap();
    let prompt = app
        .state()
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::CopyText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .unwrap();
    let title = app.state().result_window.clone().unwrap().title;
    let package = support::fix_file(crate::fix_press::helpers::PACKAGE);
    let start = format!(
        "The Overcoil command \u{201c}{title}\u{201d} failed. Read its repair package at {package} and propose a fix to the command file /"
    );
    assert!(prompt.starts_with(&start), "{prompt}");
    assert_eq!(prompt.lines().count(), 1);
    assert!(!details.contains(&package));
    assert!(!prompt.contains(strings::RESULT_OUTPUT));
}
