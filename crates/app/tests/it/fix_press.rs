//! A Fix with press on a failed run's result (`spec/design/core-screens.md`, Fix with;
//! `spec/policy/fix-handoff.md`) against the fake runtime and approval channel: the box lists
//! only the targets the platform found, the default marked; a press builds the package with the
//! note, has the runtime write its file and hands the platform exactly the target, the command's
//! folder, title and file and that file's path; what the platform started becomes the box's
//! words in the past tense, and Warp's command or, on a fallback, the fix prompt goes on the
//! pasteboard; a pick makes its target the default; "Copy fix prompt" copies the prompt naming
//! the written file; a refusal hands nothing over; every menu asks the platform again; and the
//! failed run's problem in the problem log, when it has one, is handed over by its ID.

use crate::support;
use crate::windows::helpers::{act, refreshed, world};

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{
    Action, AgentHost, Effect, FixFallback, FixHandoff, FixOutcome, FixTarget, FixWithView, OpenIn,
    TerminalApp, WindowAction, strings,
};
use overcoil_protocol::decisions::SettingChange;
use overcoil_protocol::ops::{
    AgentName, AgentOpenIn, AgentTerminal, OperationName, Problem, ProblemKind, RunState,
};
use support::{Core, World, fix_file};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const PACKAGE: &str = "rpk_01j8x6a0b2c4d6e8f0g2h4j6k8";

    pub fn target(host: AgentHost, open_in: OpenIn) -> FixTarget {
        FixTarget { host, open_in }
    }

    pub fn every_target() -> Vec<FixTarget> {
        vec![
            target(AgentHost::ClaudeCode, OpenIn::Terminal),
            target(AgentHost::Codex, OpenIn::Terminal),
            target(AgentHost::ClaudeCode, OpenIn::App),
            target(AgentHost::Codex, OpenIn::App),
        ]
    }

    /// The example run failed, the settings file naming Claude Code in its terminal, with the
    /// result open and every target found with iTerm the default terminal.
    pub fn failed() -> (Rc<RefCell<World>>, Core) {
        let world = world();
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        {
            let mut held = world.borrow_mut();
            held.runs.get_mut(&run_id).unwrap().state = RunState::Failed;
            held.runtime.settings.agent.agent = Some(AgentName::ClaudeCode);
            held.runtime.settings.agent.open_in = AgentOpenIn::Terminal;
        }
        let mut app = refreshed(&world);
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        assert!(
            app.state()
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::FindFixTargets)),
            "a failed run's window asks what is on this Mac"
        );
        app.dispatch(Action::FixTargetsFound {
            targets: every_target(),
            terminal: Some(TerminalApp::Iterm),
        })
        .unwrap();
        (world, app)
    }

    pub fn fix_view(app: &Core) -> FixWithView {
        app.state().result_window.clone().unwrap().fix_with.unwrap()
    }

    pub fn handoffs(app: &Core) -> Vec<FixHandoff> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::HandOffFix { handoff } => Some(handoff.clone()),
                _ => None,
            })
            .collect()
    }

    /// A `run_failed` problem of the open run's command about `run_id`, recorded at `at`.
    pub fn problem(world: &Rc<RefCell<World>>, id: &str, run_id: &str, at: &str) -> Problem {
        let held = world.borrow();
        let run = held.runs.values().next().unwrap();
        Problem {
            problem_id: id.to_owned(),
            kind: ProblemKind::RunFailed,
            recorded_at: at.to_owned(),
            command: Some(run.command.clone()),
            run_id: Some(run_id.to_owned()),
            flow_step: None,
            occurrence: None,
            decision: None,
            code: None,
            reason: Some("failed".to_owned()),
            message: "Run failed with exit code 1.".to_owned(),
            field: None,
            details: None,
            next_step: None,
            failure: None,
            resolved_at: None,
            resolved_by: None,
        }
    }

    pub fn copied(app: &Core) -> Vec<String> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::CopyText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
}

use helpers::*;

#[test]
fn the_box_lists_what_was_found_with_the_default_marked() {
    let (_, app) = failed();
    let fix = fix_view(&app);
    assert_eq!(fix.main_label, strings::fix_with_agent("Claude Code"));
    assert!(!fix.main_opens_menu);
    assert_eq!(
        fix.main_action,
        Some(act(WindowAction::FixWith { target: None }))
    );
    assert_eq!(
        fix.main_help.as_deref(),
        Some("Opens a new iTerm window with Claude Code already working on it")
    );
    let labels = |rows: &[overcoil_app::core::FixWithTargetView]| {
        rows.iter().map(|row| row.label.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        labels(&fix.terminals),
        ["Claude Code in iTerm", "Codex in iTerm"]
    );
    assert_eq!(labels(&fix.apps), ["Claude app", "ChatGPT app"]);
    assert!(fix.terminals[0].default);
    assert!(
        fix.terminals[1..]
            .iter()
            .chain(&fix.apps)
            .all(|row| !row.default)
    );
    assert_eq!(
        fix.apps[1].action,
        act(WindowAction::FixWith {
            target: Some(target(AgentHost::Codex, OpenIn::App))
        })
    );
    assert_eq!(fix.copy_prompt, strings::FIX_WITH_COPY_PROMPT);
    assert!(!fix.copy_prompt_copied);
    assert_eq!(fix.copy_prompt_action, act(WindowAction::CopyFixPrompt));
    assert_eq!(
        fix.ask_each_time_action,
        Action::SetAskEachTime { on: true }
    );
    assert_eq!(fix.menu_opened, Action::RefreshFixTargets);
    assert_eq!(fix.done, None);
    assert!(!fix.handing);
}

#[test]
fn only_targets_found_are_offered_and_a_default_not_found_opens_the_menu() {
    let (_, mut app) = failed();
    // The Claude app alone: no terminal target, and the terminal default isn't found.
    app.dispatch(Action::FixTargetsFound {
        targets: vec![target(AgentHost::ClaudeCode, OpenIn::App)],
        terminal: None,
    })
    .unwrap();
    let fix = fix_view(&app);
    assert!(fix.terminals.is_empty());
    assert_eq!(fix.apps.len(), 1);
    assert!(fix.main_opens_menu);
    assert_eq!(fix.main_label, strings::FIX_WITH_ASK);
    assert_eq!(fix.main_action, None);
    assert!(fix.apps.iter().all(|row| !row.default));
    // Nothing found: the menu offers only the copy.
    app.dispatch(Action::FixTargetsFound {
        targets: Vec::new(),
        terminal: None,
    })
    .unwrap();
    let fix = fix_view(&app);
    assert!(fix.terminals.is_empty() && fix.apps.is_empty());
    // A terminal the settings file names is the one the targets name.
    let (world, mut app) = failed();
    world.borrow_mut().runtime.settings.agent.terminal = AgentTerminal::Kitty;
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(fix_view(&app).terminals[0].label, "Claude Code in kitty");
}

/// The engine invariant's core half (`ARCHITECTURE.md` §10.2): the press hands the platform the target,
/// the folder, the title, the command file and the package file the runtime wrote, and nothing
/// of the run: not its output, its inputs or its result.
#[test]
fn a_press_builds_and_writes_the_package_and_hands_over_only_its_file() {
    let (world, mut app) = failed();
    app.dispatch(act(WindowAction::EditFixNote {
        text: "the header changed".to_owned(),
    }))
    .unwrap();
    app.dispatch(fix_view(&app).main_action.unwrap()).unwrap();

    let builds = world.borrow().calls_of(OperationName::RepairBuild);
    assert_eq!(builds.len(), 1);
    assert_eq!(builds[0].params["note"], "the header changed");
    assert!(
        builds[0].request_id.is_some(),
        "repair.build carries a request ID"
    );
    assert_eq!(world.borrow().repair_files, [PACKAGE]);

    let handed = handoffs(&app);
    assert_eq!(handed.len(), 1);
    let handoff = &handed[0];
    assert_eq!(
        handoff.target,
        target(AgentHost::ClaudeCode, OpenIn::Terminal)
    );
    assert_eq!(handoff.package, fix_file(PACKAGE));
    assert!(handoff.file.ends_with(".md"), "{}", handoff.file);
    assert!(handoff.file.starts_with(&format!("{}/", handoff.folder)));
    assert!(!handoff.title.is_empty());
    assert_eq!(
        handoff.terminal, None,
        "the default terminal is the platform's to find"
    );
    // Exactly these members cross, so nothing of the run can.
    let json = serde_json::to_value(handoff).unwrap();
    let mut members: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(members, ["file", "folder", "package", "target", "title"]);
    let prompt = strings::fix_prompt(&handoff.package, &handoff.title, &handoff.file, None);
    assert!(prompt.contains(&fix_file(PACKAGE)));
    assert!(
        !prompt.contains("the header changed"),
        "the note travels in the package"
    );

    // While it is handed over, another press does nothing.
    assert!(fix_view(&app).handing);
    app.dispatch(act(WindowAction::FixWith { target: None }))
        .unwrap();
    app.dispatch(act(WindowAction::CopyFixPrompt)).unwrap();
    assert_eq!(world.borrow().calls_of(OperationName::RepairBuild).len(), 1);

    app.dispatch(act(WindowAction::FixHandedOff {
        outcome: FixOutcome::Started {
            terminal: TerminalApp::Iterm,
        },
    }))
    .unwrap();
    let fix = fix_view(&app);
    assert_eq!(fix.done.as_deref(), Some("Asked Claude Code in iTerm"));
    assert!(!fix.handing);
    assert!(copied(&app).is_empty());
}

#[test]
fn what_the_platform_started_becomes_the_boxs_words() {
    let opened = |target: FixTarget, outcome: FixOutcome| {
        let (_, mut app) = failed();
        app.dispatch(act(WindowAction::FixWith {
            target: Some(target),
        }))
        .unwrap();
        let prompt = {
            let handoff = &handoffs(&app)[0];
            strings::fix_prompt(&handoff.package, &handoff.title, &handoff.file, None)
        };
        app.dispatch(act(WindowAction::FixHandedOff { outcome }))
            .unwrap();
        (fix_view(&app).done.unwrap(), copied(&app), prompt)
    };
    let (done, copies, _) = opened(
        target(AgentHost::ClaudeCode, OpenIn::App),
        FixOutcome::Opened,
    );
    assert_eq!(
        done,
        "Opened in Claude. Review the request and press Send there."
    );
    assert!(copies.is_empty());
    let (done, _, _) = opened(target(AgentHost::Codex, OpenIn::App), FixOutcome::Opened);
    assert_eq!(
        done,
        "Opened in Codex. Review the request and press Send there."
    );

    // Warp: its command goes on the pasteboard to paste.
    let (done, copies, _) = opened(
        target(AgentHost::Codex, OpenIn::Terminal),
        FixOutcome::Paste {
            command: "cd -- '/x' && exec '/bin/codex'".to_owned(),
        },
    );
    assert_eq!(done, "Copied. Paste it in Warp.");
    assert_eq!(copies, ["cd -- '/x' && exec '/bin/codex'"]);

    // A fallback says why, and copies the prompt.
    for (target, reason, words) in [
        (
            target(AgentHost::Codex, OpenIn::App),
            FixFallback::LinkTooLong,
            "The command\u{2019}s folder path is too long for Codex\u{2019}s link. Copied. Paste it in Codex.",
        ),
        (
            target(AgentHost::ClaudeCode, OpenIn::Terminal),
            FixFallback::NotFound,
            "Claude Code in iTerm isn\u{2019}t on this Mac any more. Copied. Paste it in iTerm.",
        ),
        (
            target(AgentHost::ClaudeCode, OpenIn::App),
            FixFallback::NotOpened,
            "Claude didn\u{2019}t open. Copied. Paste it in Claude.",
        ),
        (
            target(AgentHost::Codex, OpenIn::Terminal),
            FixFallback::ControlCharacter,
            "A path holds a character a terminal or a link can\u{2019}t take. Copied. Paste it in iTerm.",
        ),
    ] {
        let (done, copies, prompt) = opened(target, FixOutcome::Fallback { reason });
        assert_eq!(done, words);
        assert_eq!(copies, [prompt]);
    }
}

#[test]
fn a_pick_makes_its_target_the_default_and_hands_the_run_to_it() {
    let (world, mut app) = failed();
    let codex_app = fix_view(&app).apps[1].clone();
    app.dispatch(codex_app.action).unwrap();
    assert_eq!(
        world.borrow().settings_sets,
        [
            SettingChange::AgentUse(AgentName::Codex),
            SettingChange::AgentOpenIn(AgentOpenIn::App)
        ]
    );
    assert_eq!(handoffs(&app)[0].target, codex_app.target);
    let fix = fix_view(&app);
    assert_eq!(fix.main_label, strings::fix_with_agent("Codex"));
    assert!(fix.apps[1].default);

    // "Ask me each time" writes its line, and the main part then opens the menu.
    app.dispatch(fix.ask_each_time_action).unwrap();
    assert_eq!(
        world.borrow().settings_sets.last(),
        Some(&SettingChange::AskEachTime(true))
    );
    let fix = helpers::fix_view(&app);
    assert!(fix.main_opens_menu && fix.ask_each_time);
    assert_eq!(
        fix.ask_each_time_action,
        Action::SetAskEachTime { on: false }
    );
}

#[test]
fn copy_feedback_waits_for_the_pasteboard_and_never_follows_a_closed_result() {
    for close in [false, true] {
        let (_, mut app) = failed();
        app.dispatch(fix_view(&app).copy_prompt_action).unwrap();
        let request = crate::copied::helpers::request(&app);
        assert!(fix_view(&app).done.is_none());
        assert!(!fix_view(&app).copy_prompt_copied);
        if close {
            app.dispatch(act(WindowAction::CloseResult)).unwrap();
        }
        app.dispatch(Action::CopyFinished {
            request,
            written: close,
        })
        .unwrap();
        assert!(app.state().effects.is_empty());
        if close {
            assert!(app.state().result_window.is_none());
        } else {
            assert!(fix_view(&app).done.is_none());
            assert!(!fix_view(&app).copy_prompt_copied);
        }
    }
}

#[test]
fn copy_fix_prompt_copies_the_prompt_naming_the_written_file() {
    let (world, mut app) = failed();
    app.dispatch(fix_view(&app).copy_prompt_action).unwrap();
    assert_eq!(world.borrow().repair_files, [PACKAGE]);
    assert!(handoffs(&app).is_empty(), "copying starts nothing");
    let copies = copied(&app);
    assert_eq!(copies.len(), 1);
    assert!(copies[0].contains(&fix_file(PACKAGE)), "{}", copies[0]);
    crate::copied::helpers::accepted(&mut app);
    let fix = fix_view(&app);
    assert_eq!(fix.done.as_deref(), Some(strings::FIX_WITH_COPIED));
    // The menu's row says "Copied" with a check in place of its copy glyph.
    assert_eq!(fix.copy_prompt, strings::COPIED);
    assert!(fix.copy_prompt_copied);
}

#[test]
fn a_refusal_hands_nothing_over_and_shows_the_runtimes_words() {
    let (world, mut app) = failed();
    world.borrow_mut().channel_refusal = Some(support::refusal(
        "payload_expired",
        "Retention removed this repair package.",
    ));
    app.dispatch(act(WindowAction::FixWith { target: None }))
        .unwrap();
    assert!(handoffs(&app).is_empty());
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(
        window.refusal.as_deref(),
        Some("Retention removed this repair package.")
    );
    assert!(!window.fix_with.unwrap().handing);
    // An outcome that arrives with nothing handed over changes nothing.
    app.dispatch(act(WindowAction::FixHandedOff {
        outcome: FixOutcome::Opened,
    }))
    .unwrap();
    assert_eq!(fix_view(&app).done, None);
}

#[test]
fn every_agent_menu_asks_the_platform_again() {
    let (_, mut app) = failed();
    app.dispatch(fix_view(&app).menu_opened).unwrap();
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::FindFixTargets))
    );
}

/// The canvas's "Fix With Menu" and the split button of "Result Failure", recorded for
/// `make snapshots`: Claude Code in iTerm the default, every target found; and the same with
/// "Ask me each time" on, whose main part opens the menu.
#[test]
fn the_split_button_and_its_menu_are_recorded_as_the_canvas_draws_them() {
    let (world, app) = failed();
    let fix = fix_view(&app);
    assert_eq!(fix.terminals.len() + fix.apps.len(), 4);
    support::record_screen("fix-with", &app);

    world
        .borrow_mut()
        .runtime
        .settings
        .fix_failed_runs
        .ask_each_time = true;
    let mut app = app;
    app.dispatch(Action::Refresh).unwrap();
    let fix = fix_view(&app);
    assert!(fix.main_opens_menu && fix.ask_each_time);
    support::record_screen("fix-with-ask", &app);

    // The moment after "Copy fix prompt": its row reads "Copied" with a check.
    app.dispatch(fix.copy_prompt_action).unwrap();
    crate::copied::helpers::accepted(&mut app);
    assert!(fix_view(&app).copy_prompt_copied);
    support::record_screen("fix-with-copied", &app);
}

/// The run's problem, found on a later page behind newer failures of the same command, is handed
/// over by its ID, and the prompt names it and the command line that reads it; nothing else of
/// the run crosses.
#[test]
fn a_press_hands_over_the_runs_problem_by_its_id() {
    const OURS: &str = "prb_01j8x6a0b2c4d6e8f0g2h4j6k8";
    let (world, mut app) = failed();
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let requested = world.borrow().runs[&run_id].requested_at.clone();
    let later = "2099-01-01T00:00:00.000Z";
    world.borrow_mut().problems = Some(vec![
        problem(
            &world,
            "prb_01j8x6a0b2c4d6e8f0g2h4j6m1",
            "run_01j8x6a0b2c4d6e8f0g2h4j6m1",
            later,
        ),
        problem(
            &world,
            "prb_01j8x6a0b2c4d6e8f0g2h4j6m2",
            "run_01j8x6a0b2c4d6e8f0g2h4j6m2",
            later,
        ),
        problem(&world, OURS, &run_id, &requested),
    ]);
    app.dispatch(fix_view(&app).main_action.unwrap()).unwrap();

    let lookups = world.borrow().calls_of(OperationName::ProblemList);
    assert_eq!(
        lookups.len(),
        2,
        "the second page holds the run\u{2019}s problem"
    );
    let command = world.borrow().runs[&run_id].command.id.clone();
    assert_eq!(
        lookups[0].params["kinds"],
        serde_json::json!(["run_failed"])
    );
    assert_eq!(lookups[0].params["command"], command.as_str());
    assert_eq!(lookups[0].params["state"], "all");
    assert!(lookups[0].request_id.is_none());

    let handoff = &handoffs(&app)[0];
    assert_eq!(handoff.problem.as_deref(), Some(OURS));
    let json = serde_json::to_value(handoff).unwrap();
    let mut members: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(
        members,
        ["file", "folder", "package", "problem", "target", "title"]
    );
    let prompt = strings::fix_prompt(&handoff.package, &handoff.title, &handoff.file, Some(OURS));
    assert!(
        prompt.contains(&format!("`overcoil problems show {OURS}`")),
        "{prompt}"
    );
    assert!(prompt.contains(&fix_file(PACKAGE)), "{prompt}");

    // Copy fix prompt names the same problem.
    let (world, mut app) = failed();
    world.borrow_mut().problems = Some(vec![problem(&world, OURS, &run_id, &requested)]);
    app.dispatch(act(WindowAction::CopyFixPrompt)).unwrap();
    let copied = copied(&app);
    assert_eq!(copied.len(), 1);
    assert!(
        copied[0].contains(&format!("overcoil problems show {OURS}")),
        "{}",
        copied[0]
    );
}

/// Without a problem of its own the press hands over what it did before: no `problem` member and
/// the prompt without one. The lookup stops at problems recorded before the run was requested,
/// and a lookup the runtime refuses, or a run that ended without failing, leaves the press as it
/// was.
#[test]
fn a_press_without_the_runs_problem_hands_over_the_prompt_alone() {
    let (world, mut app) = failed();
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let earlier = "2000-01-01T00:00:00.000Z";
    world.borrow_mut().problems = Some(vec![
        problem(
            &world,
            "prb_01j8x6a0b2c4d6e8f0g2h4j6m1",
            "run_01j8x6a0b2c4d6e8f0g2h4j6m1",
            earlier,
        ),
        problem(
            &world,
            "prb_01j8x6a0b2c4d6e8f0g2h4j6m2",
            "run_01j8x6a0b2c4d6e8f0g2h4j6m2",
            earlier,
        ),
        problem(&world, "prb_01j8x6a0b2c4d6e8f0g2h4j6m3", &run_id, earlier),
    ]);
    app.dispatch(fix_view(&app).main_action.unwrap()).unwrap();
    assert_eq!(
        world.borrow().calls_of(OperationName::ProblemList).len(),
        1,
        "problems recorded before the run was requested can\u{2019}t be its own"
    );
    let handoff = &handoffs(&app)[0];
    assert_eq!(handoff.problem, None);
    let json = serde_json::to_value(handoff).unwrap();
    assert!(json.get("problem").is_none(), "{json}");
    let prompt = strings::fix_prompt(&handoff.package, &handoff.title, &handoff.file, None);
    assert!(!prompt.contains("problem"), "{prompt}");

    // A refused lookup hands the package over all the same.
    let (world, mut app) = failed();
    world.borrow_mut().refusals.insert(
        "problem.list".to_owned(),
        support::refusal("command_not_found", "No command with that ID."),
    );
    app.dispatch(fix_view(&app).main_action.unwrap()).unwrap();
    let handed = handoffs(&app);
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0].problem, None);

    // A problem ID of another form never reaches the prompt.
    let (world, mut app) = failed();
    world.borrow_mut().problems = Some(vec![problem(&world, "prb_X; rm -rf ~", &run_id, earlier)]);
    app.dispatch(fix_view(&app).main_action.unwrap()).unwrap();
    assert_eq!(handoffs(&app)[0].problem, None);

    // A run whose process finished records no problem, so none is looked up.
    let (world, mut app) = failed();
    world.borrow_mut().runs.get_mut(&run_id).unwrap().state = RunState::Succeeded;
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::CopyFixPrompt)).unwrap();
    assert_eq!(copied(&app).len(), 1);
    assert!(
        world
            .borrow()
            .calls_of(OperationName::ProblemList)
            .is_empty()
    );
}
