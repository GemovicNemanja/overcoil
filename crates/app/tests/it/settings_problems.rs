//! The settings file's lines that aren't applied (`spec/design/core-screens.md`, the settings
//! file's problems; `spec/policy/fix-handoff.md`, the settings file's problems) against the fake
//! runtime: one Needs you row on the warning tile while `runtime.status` reports a problem, its
//! page with a row and a sentence for each problem, Done that decides nothing, Open file, and
//! Fix with, which hands the agent the file's path and each problem's member, line, reason and
//! sentence and says that only the person grants what only the app can.

use crate::fix_press::helpers::{copied, every_target, target};
use crate::support;
use crate::windows::helpers::{act, words_of, world};

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{
    Action, AgentHost, DecisionBody, DecisionPage, Effect, FixFallback, FixOutcome,
    SettingsFixHandoff, SettingsProblemsPageView, StatusPart, TerminalApp, TimeStyle, WaitingIcon,
    WindowAction, strings,
};
use overcoil_protocol::decisions::SettingChange;
use overcoil_protocol::ops::{
    AgentName, AgentOpenIn, SettingsProblem, SettingsProblemReason, SettingsRead,
};
use support::{Core, World};

const READ_AT: &str = "2026-09-15T07:41:00.000Z";
const FILE: &str = "/Users/example/Overcoil/overcoil.yaml";

#[cfg(test)]
mod helpers {
    use super::*;

    pub(super) fn problem(
        member: Option<&str>,
        line: Option<u64>,
        reason: SettingsProblemReason,
        other: Option<&str>,
    ) -> SettingsProblem {
        SettingsProblem {
            member: member.map(str::to_owned),
            line,
            reason,
            nearest: None,
            other: other.map(str::to_owned),
        }
    }

    /// The canvas's two lines: Codex and Claude Code each asked runs without approval.
    pub(super) fn canvas_problems() -> Vec<SettingsProblem> {
        vec![
            problem(
                Some("clients.codex.capabilities"),
                Some(745),
                SettingsProblemReason::NeedsTheApp,
                Some("runs.without_approval"),
            ),
            problem(
                Some("clients.claude-code.capabilities"),
                Some(762),
                SettingsProblemReason::NeedsTheApp,
                Some("runs.without_approval"),
            ),
        ]
    }

    /// A core at the sample home whose runtime reports `problems` from a read at [`READ_AT`], with
    /// the settings file naming Claude Code in its terminal and every target found.
    pub(super) fn reporting(problems: Vec<SettingsProblem>) -> (Rc<RefCell<World>>, Core) {
        let world = world();
        {
            let mut held = world.borrow_mut();
            held.runtime.settings.problems = problems;
            held.runtime.settings.read = Some(SettingsRead {
                number: 4,
                at: READ_AT.to_owned(),
            });
            held.runtime.settings.agent.agent = Some(AgentName::ClaudeCode);
            held.runtime.settings.agent.open_in = AgentOpenIn::Terminal;
        }
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::FixTargetsFound {
            targets: every_target(),
            terminal: Some(TerminalApp::Iterm),
        })
        .unwrap();
        (world, app)
    }

    pub(super) fn page(app: &Core) -> SettingsProblemsPageView {
        let window = app.state().decision_window.clone().expect("the window");
        assert_eq!(window.page.key, DecisionPage::SettingsProblems);
        let DecisionBody::SettingsProblems { problems } = window.page.body else {
            panic!("the settings problems page");
        };
        problems
    }

    pub(super) fn handoffs(app: &Core) -> Vec<SettingsFixHandoff> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::HandOffSettingsFix { handoff } => Some(handoff.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn open_page(app: &mut Core) {
        app.dispatch(Action::OpenDecisions {
            page: Some(DecisionPage::SettingsProblems),
        })
        .unwrap();
    }
}

use helpers::{canvas_problems, handoffs, open_page, page, problem, reporting};

/// The problems wait in Needs you as one row on the warning tile with the settings glyph, its
/// title counting the lines and its words the first one's short form; the row opens the page,
/// whose line names the file and when it was read, whose heading counts the lines again and
/// whose rows say where each line is and why it isn't applied, as the canvas draws them. Done
/// decides nothing and closes the window, leaving the row, which goes once a read reports no
/// problem. The menu keeps no foot row for them.
#[test]
fn the_problems_wait_in_needs_you_and_open_their_page() {
    let (world, mut app) = reporting(canvas_problems());
    let menu = app.state().menu.clone().expect("a menu");
    let row = menu
        .needs_you
        .iter()
        .find(|row| row.page == DecisionPage::SettingsProblems)
        .expect("the settings row")
        .clone();
    assert_eq!(row.icon, WaitingIcon::Settings);
    assert_eq!(row.title, "2 settings lines aren\u{2019}t applied");
    assert_eq!(row.words, "Only the app can allow runs without asking");
    assert_eq!(
        row.open,
        Action::OpenDecisions {
            page: Some(DecisionPage::SettingsProblems)
        }
    );
    support::record_screen("engine-menu-settings-problem", &app);

    app.dispatch(row.open).unwrap();
    support::record_screen("engine-settings-problem", &app);
    let window = app.state().decision_window.clone().expect("the window");
    let shown = window.page;
    assert_eq!(shown.title, "2 settings lines aren\u{2019}t applied");
    assert_eq!(
        words_of(&shown.asked),
        "~/Overcoil/overcoil.yaml \u{b7} read <time>"
    );
    assert!(shown.asked.iter().any(|part| matches!(
        part,
        StatusPart::Time { at, style: TimeStyle::DayAndClock, .. } if at.0 == READ_AT
    )));
    assert_eq!(shown.dismiss.label, "Done");
    assert_eq!(shown.decide, None);
    let problems = page(&app);
    assert_eq!(
        problems.line,
        "Overcoil skips these lines and keeps what\u{2019}s in force until they change."
    );
    let rows: Vec<(String, Option<String>, String)> = problems
        .rows
        .iter()
        .map(|row| (row.member.clone(), row.line.clone(), row.reason.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "clients.codex.capabilities".to_owned(),
                Some("Line 745".to_owned()),
                "Only the app can let Codex run commands without asking. Allow it in Connections, or take runs.without_approval out of this line.".to_owned(),
            ),
            (
                "clients.claude-code.capabilities".to_owned(),
                Some("Line 762".to_owned()),
                "Only the app can let Claude Code run commands without asking. Allow it in Connections, or take runs.without_approval out of this line.".to_owned(),
            ),
        ]
    );
    assert_eq!(
        problems.note,
        "Your agent gets these lines and why each was skipped. It can correct the file; anything that widens what Overcoil allows still waits for your Touch ID."
    );
    assert_eq!(problems.open_file.label, "Open file");
    assert_eq!(
        problems.open_file.action,
        act(WindowAction::OpenSettingsFile)
    );
    assert!(!problems.open_file.off);
    assert_eq!(problems.fix_with.main_label, "Fix with Claude Code");

    // Open file opens the file in the person's editor.
    app.dispatch(problems.open_file.action.clone()).unwrap();
    assert!(
        app.state().effects.contains(&Effect::OpenPath {
            path: FILE.to_owned()
        }),
        "{:?}",
        app.state().effects
    );

    // Done decides nothing and closes the window; the row stays.
    app.dispatch(Action::DismissDecision).unwrap();
    assert_eq!(app.state().decision_window, None);
    assert!(world.borrow().decisions.is_empty());
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().settings_sets.is_empty());
    let waiting = |app: &Core| {
        app.state()
            .menu
            .clone()
            .expect("a menu")
            .needs_you
            .iter()
            .any(|row| row.page == DecisionPage::SettingsProblems)
    };
    assert!(waiting(&app));

    // A read with no problem takes the row away.
    world.borrow_mut().runtime.settings.problems.clear();
    app.dispatch(Action::Refresh).unwrap();
    assert!(!waiting(&app));
}

/// One problem says "1 settings line isn’t applied"; a problem of the whole file says the file
/// isn't applied and lists it under the file's name with no line when none is at fault, and the
/// summary and note speak of the file.
#[test]
fn one_line_and_the_whole_file_are_counted_as_they_are() {
    let (_, mut app) = reporting(vec![problem(
        Some("runs.at_the_same_time"),
        Some(10),
        SettingsProblemReason::InvalidValue,
        None,
    )]);
    open_page(&mut app);
    let window = app.state().decision_window.clone().unwrap();
    assert_eq!(window.page.title, "1 settings line isn\u{2019}t applied");

    let (_, mut app) = reporting(vec![problem(
        None,
        None,
        SettingsProblemReason::TooLarge,
        None,
    )]);
    let menu = app.state().menu.clone().unwrap();
    let row = menu
        .needs_you
        .iter()
        .find(|row| row.page == DecisionPage::SettingsProblems)
        .unwrap();
    assert_eq!(row.title, "The settings file isn\u{2019}t applied");
    assert_eq!(row.words, "The file is larger than 256 KiB");
    open_page(&mut app);
    let problems = page(&app);
    assert_eq!(problems.rows.len(), 1);
    assert_eq!(problems.rows[0].member, "overcoil.yaml");
    assert_eq!(problems.rows[0].line, None);
    assert_eq!(
        problems.line,
        "Overcoil keeps what\u{2019}s in force until the file changes."
    );
    assert!(
        problems
            .note
            .starts_with("Your agent gets the file\u{2019}s path")
    );
}

/// Every reason has a sentence for the page and a short form for the row, in the app's
/// apostrophe and with no ellipsis; and a line only the app can put right says which change it
/// asks for: a folder's path, connecting a client, runs without asking, another capability, or
/// a client not connected, naming the client by the name it goes by and Connections only for
/// a client that window lists.
#[test]
fn every_reason_says_why_its_line_is_not_applied() {
    for reason in SettingsProblemReason::ALL.iter().copied() {
        let (_, mut app) = reporting(vec![problem(Some("runs.example"), Some(3), reason, None)]);
        let row = app
            .state()
            .menu
            .clone()
            .unwrap()
            .needs_you
            .into_iter()
            .find(|row| row.page == DecisionPage::SettingsProblems)
            .unwrap();
        open_page(&mut app);
        let sentence = page(&app).rows[0].reason.clone();
        for text in [&row.words, &sentence] {
            assert!(!text.is_empty(), "{reason:?}");
            assert!(!text.contains('\u{2026}'), "{reason:?}: {text}");
            assert!(
                overcoil_fixtures::words::straight_apostrophe(text).is_none(),
                "{reason:?}: {text}"
            );
        }
        assert!(sentence.ends_with('.'), "{reason:?}: {sentence}");
        assert!(!row.words.ends_with('.'), "{reason:?}: {}", row.words);
    }

    let said = |member: &str, other: Option<&str>| {
        let (_, mut app) = reporting(vec![problem(
            Some(member),
            Some(1),
            SettingsProblemReason::NeedsTheApp,
            other,
        )]);
        open_page(&mut app);
        page(&app).rows[0].reason.clone()
    };
    assert_eq!(
        said("folders.Work.path", None),
        "Only the app can move a registered folder. Put its path back, or remove the folder and add the new one in Commands."
    );
    assert_eq!(
        said("clients.codex.connected", None),
        "Only the app can connect Codex. Connect it in Connections, or set this line back to false."
    );
    assert_eq!(
        said("clients.my-script.connected", None),
        "Only the app can connect my-script. Set this line back to false."
    );
    assert_eq!(
        said(
            "clients.my-script.capabilities",
            Some("runs.without_approval")
        ),
        "Only the app can let my-script run commands without asking. Take runs.without_approval out of this line."
    );
    assert_eq!(
        said("clients.codex.capabilities", Some("catalogue.read")),
        "Only the app can change whether Codex has catalogue.read, so this line isn\u{2019}t applied. Take that change out of it."
    );
    assert_eq!(
        said("clients.codex.capabilities", None),
        "Codex isn\u{2019}t connected, so this line can\u{2019}t change what it may do. Take the line out."
    );

    let (_, mut app) = reporting(vec![SettingsProblem {
        nearest: Some("runs.at_the_same_time".to_owned()),
        ..problem(
            Some("runs.at_the_same_tme"),
            Some(2),
            SettingsProblemReason::UnknownMember,
            None,
        )
    }]);
    open_page(&mut app);
    assert!(
        page(&app).rows[0]
            .reason
            .ends_with("The nearest one is runs.at_the_same_time."),
        "{}",
        page(&app).rows[0].reason
    );
}

/// Fix with hands the platform the settings file's folder and path and each problem's member,
/// line, reason code and sentence, and the prompt says that only the person grants a
/// needs_the_app line, in the Connections window, and that the agent may only offer to take it
/// out; it names no value of the file. What the platform started becomes the page's words, a
/// fallback copies the prompt, "Copy fix prompt" copies it too, and a target picked from the
/// menu becomes the default.
#[test]
fn fix_with_hands_the_agent_the_lines_and_why() {
    let (world, mut app) = reporting(canvas_problems());
    open_page(&mut app);
    let fix = page(&app).fix_with;
    assert_eq!(
        fix.main_action,
        Some(Action::FixSettingsWith { target: None })
    );
    assert_eq!(fix.copy_prompt_action, Action::CopySettingsFixPrompt);
    assert!(
        fix.terminals
            .iter()
            .chain(&fix.apps)
            .all(|row| matches!(row.action, Action::FixSettingsWith { target: Some(_) }))
    );
    assert_eq!(fix.done, None);

    app.dispatch(fix.main_action.clone().unwrap()).unwrap();
    let handed = handoffs(&app);
    assert_eq!(handed.len(), 1);
    let handoff = &handed[0];
    assert_eq!(
        handoff.target,
        target(AgentHost::ClaudeCode, overcoil_app::core::OpenIn::Terminal)
    );
    assert_eq!(handoff.folder, "/Users/example/Overcoil");
    assert_eq!(handoff.file, FILE);
    let lines: Vec<(Option<String>, Option<u64>, String)> = handoff
        .lines
        .iter()
        .map(|line| (line.member.clone(), line.line, line.reason.clone()))
        .collect();
    assert_eq!(
        lines,
        [
            (
                Some("clients.codex.capabilities".to_owned()),
                Some(745),
                "needs_the_app".to_owned()
            ),
            (
                Some("clients.claude-code.capabilities".to_owned()),
                Some(762),
                "needs_the_app".to_owned()
            ),
        ]
    );
    assert!(page(&app).fix_with.handing);
    let prompt = strings::settings_fix_prompt(&handoff.file, &handoff.lines);
    assert_eq!(
        prompt,
        "Overcoil didn\u{2019}t apply 2 lines of its settings file /Users/example/Overcoil/overcoil.yaml. \
         Line 745, clients.codex.capabilities (needs_the_app): Only the app can let Codex run commands without asking. Allow it in Connections, or take runs.without_approval out of this line. \
         Line 762, clients.claude-code.capabilities (needs_the_app): Only the app can let Claude Code run commands without asking. Allow it in Connections, or take runs.without_approval out of this line. \
         Correct the file so Overcoil can apply it, and keep every other line and comment as it is. \
         A needs_the_app line asks for what only the person can grant, in Overcoil\u{2019}s Connections window. Never try to grant it any other way: you may only offer to take that line out."
    );

    app.dispatch(Action::SettingsFixHandedOff {
        outcome: FixOutcome::Started {
            terminal: TerminalApp::Iterm,
        },
    })
    .unwrap();
    let fix = page(&app).fix_with;
    assert!(!fix.handing);
    assert_eq!(fix.done.as_deref(), Some("Asked Claude Code in iTerm"));

    // A fallback puts the prompt on the pasteboard and says why.
    app.dispatch(fix.main_action.clone().unwrap()).unwrap();
    app.dispatch(Action::SettingsFixHandedOff {
        outcome: FixOutcome::Fallback {
            reason: FixFallback::LinkTooLong,
        },
    })
    .unwrap();
    assert_eq!(copied(&app), std::slice::from_ref(&prompt));

    // "Copy fix prompt" copies it too, and its row says "Copied" with a check, which a fallback's
    // copy, made by no row, never does.
    assert!(!page(&app).fix_with.copy_prompt_copied);
    app.dispatch(Action::CopySettingsFixPrompt).unwrap();
    assert!(!page(&app).fix_with.copy_prompt_copied);
    let request = crate::copied::helpers::request(&app);
    app.dispatch(Action::CopyFinished {
        request,
        written: false,
    })
    .unwrap();
    assert!(page(&app).fix_with.done.is_none());
    assert!(!page(&app).fix_with.copy_prompt_copied);
    app.dispatch(Action::CopySettingsFixPrompt).unwrap();
    assert_eq!(copied(&app), [prompt]);
    crate::copied::helpers::accepted(&mut app);
    let fix = page(&app).fix_with;
    assert_eq!(fix.done.as_deref(), Some(strings::FIX_WITH_COPIED));
    assert_eq!(fix.copy_prompt, strings::COPIED);
    assert!(fix.copy_prompt_copied);

    // A target picked from the menu is handed the lines and becomes the default.
    let codex = target(AgentHost::Codex, overcoil_app::core::OpenIn::App);
    app.dispatch(Action::FixSettingsWith {
        target: Some(codex),
    })
    .unwrap();
    assert_eq!(handoffs(&app)[0].target, codex);
    assert!(
        world
            .borrow()
            .settings_sets
            .contains(&SettingChange::AgentUse(AgentName::Codex)),
        "{:?}",
        world.borrow().settings_sets
    );
    // The run's own Fix with is untouched by the settings press.
    assert!(app.state().result_window.is_none());
}

/// A folder's line only the app can put right sends the agent to the Commands window, and a
/// problem of the whole file is handed over with no member.
#[test]
fn the_prompt_names_the_window_that_grants_what_only_the_app_can() {
    let folder = vec![overcoil_app::core::SettingsFixLine {
        member: Some("folders.Work.path".to_owned()),
        line: Some(3),
        reason: "needs_the_app".to_owned(),
        sentence: "Only the app can move a registered folder.".to_owned(),
    }];
    let prompt = strings::settings_fix_prompt(FILE, &folder);
    assert!(
        prompt.contains("Line 3, folders.Work.path (needs_the_app)"),
        "{prompt}"
    );
    assert!(
        prompt.contains("in Overcoil\u{2019}s Commands window"),
        "{prompt}"
    );
    assert!(
        prompt.contains("you may only offer to take that line out"),
        "{prompt}"
    );

    let whole = vec![overcoil_app::core::SettingsFixLine {
        member: None,
        line: None,
        reason: "too_large".to_owned(),
        sentence: "The file is larger than 256 KiB, so Overcoil doesn\u{2019}t read it.".to_owned(),
    }];
    let prompt = strings::settings_fix_prompt(FILE, &whole);
    assert!(
        prompt.starts_with("Overcoil didn\u{2019}t apply its settings file"),
        "{prompt}"
    );
    assert!(prompt.contains("The whole file (too_large)"), "{prompt}");
    assert!(!prompt.contains("needs_the_app"), "{prompt}");
}

/// Each problem says what the design's table says, its short form in the row and its sentence on
/// the page, for every reason the protocol names; a placeholder of the table stands for the
/// sample's client, capability, nearest key, other key or entry.
#[test]
fn every_problem_reads_in_the_designs_words() {
    let text = overcoil_fixtures::spec_text("design/core-screens.md").unwrap();
    let section = text
        .split("\n## The settings file's problems\n")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .unwrap();
    let mut named = std::collections::BTreeSet::new();
    for row in section.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let code = cells[1].split('`').nth(1).unwrap();
        let reason = *SettingsProblemReason::ALL
            .iter()
            .find(|reason| reason.as_str() == code)
            .unwrap_or_else(|| panic!("{code} is a reason"));
        named.insert(code);
        let kind = cells[1].split_once(", ").map_or("", |(_, kind)| kind);
        let (member, other) = match (reason, kind) {
            (
                SettingsProblemReason::Unreadable
                | SettingsProblemReason::TooLarge
                | SettingsProblemReason::NotYaml,
                _,
            )
            | (_, "the whole file") => (None, None),
            (_, "a member") => (Some("runs"), None),
            (_, "a folder's `path`") => (Some("folders.Work.path"), None),
            (_, "a client's `connected`") => (Some("clients.codex.connected"), None),
            (_, "`runs.without_approval` in a client's `capabilities`") => (
                Some("clients.codex.capabilities"),
                Some("runs.without_approval"),
            ),
            (_, "another capability") => {
                (Some("clients.codex.capabilities"), Some("catalogue.read"))
            }
            (_, "a client not connected") => (Some("clients.codex.capabilities"), None),
            (SettingsProblemReason::UnknownEntry, _) => (Some("commands.example.agent.use"), None),
            (SettingsProblemReason::BreaksRule, _) => (
                Some("presence.dialog_seconds"),
                Some("presence.challenge_seconds"),
            ),
            _ => (Some("runs.example"), None),
        };
        let (_, mut app) = reporting(vec![SettingsProblem {
            nearest: (reason == SettingsProblemReason::UnknownMember)
                .then(|| "runs.at_the_same_time".to_owned()),
            ..problem(member, Some(4), reason, other)
        }]);
        let placed = |cell: &str| {
            cell.split(" (")
                .next()
                .unwrap()
                .replace("<client>", "Codex")
                .replace("<capability>", "catalogue.read")
                .replace("<nearest>", "runs.at_the_same_time")
                .replace("<other>", "presence.challenge_seconds")
                .replace("<command, folder, client or schedule>", "command")
        };
        let words = app
            .state()
            .menu
            .clone()
            .unwrap()
            .needs_you
            .into_iter()
            .find(|row| row.page == DecisionPage::SettingsProblems)
            .unwrap()
            .words;
        assert_eq!(words, placed(cells[2]), "{code}, {kind}");
        open_page(&mut app);
        assert_eq!(
            page(&app).rows[0].reason,
            placed(cells[3]),
            "{code}, {kind}"
        );
    }
    let every: std::collections::BTreeSet<&str> = SettingsProblemReason::ALL
        .iter()
        .map(|reason| reason.as_str())
        .collect();
    assert_eq!(named, every);
}
