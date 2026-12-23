//! The menu, a run's result window and the Secrets, Commands and Connections windows
//! (`spec/design/core-screens.md`) against the fake runtime and approval channel: the menu
//! counts what each window holds and lists what waits, runs and ended, a run of a command since
//! removed under the title it was requested under; a result shows what
//! Overcoil saw beside what the routine reports only when they differ, and Fix with for a run
//! that failed; saving a secret, deleting one, Enable, Restore, the folder Add folder chooses
//! and a switch turned on over an approval that covers the file take Touch ID, and Disable,
//! Archive, Disconnect and Withdraw take effect at once; a command file added while the app runs
//! is listed and waits without a relaunch.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, AppWindow, AppearanceChoice, ApprovalStage, Decision, Effect,
    LifecycleDecision, PresenceResult, SecretInput, StatusPart, StreamDeckFound, TimeStyle, Tone,
    WindowAction, strings,
};
use overcoil_format::Button;
use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::{RunningFlows, SettingChange};
use overcoil_protocol::ops::{
    Appearance, CapabilityGrantEntry, ClientEntry, ClientKind, EnrollmentState, RequesterKind,
    ReviewState, RunPolicy, RunState, SecretEntry, SecretReferenceEntry,
};
use overcoil_protocol::presence::PresenceMethod;
use support::flow_runs::flow_run;
use support::{Core, World, core, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub const CODEX: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6c1";
    pub const RAYCAST: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6c3";
    pub const FLOW_RUN: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6p0";

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
        }
    }

    pub fn act(act: WindowAction) -> Action {
        Action::from(act)
    }

    /// The Connections window's row named `name`.
    pub fn connection(app: &Core, name: &str) -> overcoil_app::core::ConnectionRowView {
        app.state()
            .connections_window
            .clone()
            .expect("the Connections window is open")
            .rows
            .into_iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("the {name} row"))
    }

    pub fn client(name: &str, kind: ClientKind, principal_id: &str) -> ClientEntry {
        ClientEntry {
            principal_id: principal_id.to_owned(),
            name: name.to_owned(),
            kind,
            display_name: name.to_owned(),
            state: EnrollmentState::Enrolled,
            capabilities: capabilities::proposed(kind).unwrap_or_default(),
            capability_grants: Vec::new(),
            writable_roots: Vec::new(),
            created_at: "2026-09-03T08:31:00.000Z".to_owned(),
            last_seen_at: None,
            claimed_info: serde_json::Map::new(),
        }
    }

    pub fn secret(slot: &str, command_id: Option<&str>) -> SecretEntry {
        SecretEntry {
            slot: slot.to_owned(),
            created_at: "2026-11-18T09:00:00.000Z".to_owned(),
            value_set_at: "2026-11-18T09:00:00.000Z".to_owned(),
            grants: Vec::new(),
            referenced_by: command_id
                .map(|id| SecretReferenceEntry {
                    command_id: id.to_owned(),
                    variable: "TOKEN".to_owned(),
                })
                .into_iter()
                .collect(),
        }
    }

    /// How the example run ended, for its result: when it started, how long it ran, its exit
    /// code, the report the routine wrote, if any, and the lines it wrote, each on its stream.
    pub struct Ending<'a> {
        pub state: RunState,
        pub started_at: &'a str,
        pub seconds: i64,
        pub exit_code: i64,
        pub report: Option<serde_json::Value>,
        pub lines: &'a [(&'a str, &'a str)],
    }

    /// Ends the example run as `ending` says: its record, its output, its result and its row in
    /// Recent agree.
    pub fn end_run(world: &Rc<RefCell<World>>, ending: &Ending<'_>) {
        use overcoil_protocol::envelope::Chunk;
        use overcoil_protocol::ops::{ResultGetResult, Run, TaskOutcome};
        use overcoil_protocol::time::{parse_time, to_time};
        use serde_json::json;
        let started = parse_time(ending.started_at).unwrap();
        let mut held = world.borrow_mut();
        let run_id = held.runs.keys().next().unwrap().clone();
        let task_outcome: TaskOutcome = serde_json::from_value(match &ending.report {
            Some(report) => json!({"status": report["status"], "result_file": "valid"}),
            None => json!({"status": null, "result_file": "missing"}),
        })
        .unwrap();
        let mut run = serde_json::to_value(&held.runs[&run_id]).unwrap();
        run["state"] = json!(ending.state.as_str());
        run["requested_at"] = json!(to_time(started - 1000));
        run["started_at"] = json!(ending.started_at);
        run["ended_at"] = json!(to_time(started + ending.seconds * 1000));
        run["process_outcome"]["exit_code"] = json!(ending.exit_code);
        run["process_outcome"]["duration_ms"] = json!(ending.seconds * 1000);
        run["task_outcome"] = serde_json::to_value(&task_outcome).unwrap();
        let run: Run = serde_json::from_value(run).unwrap();
        let mut offsets = std::collections::BTreeMap::new();
        let chunks: Vec<Chunk> = ending
            .lines
            .iter()
            .enumerate()
            .map(|(index, (stream, text))| {
                let data = format!("{text}\n");
                let offset = offsets.entry(*stream).or_insert(0);
                let chunk = json!({
                    "kind": "data",
                    "stream": stream,
                    "seq": index + 1,
                    "offset": *offset,
                    "length": data.len(),
                    "encoding": "utf8",
                    "data": data,
                    "redacted": false
                });
                *offset += data.len();
                serde_json::from_value(chunk).unwrap()
            })
            .collect();
        held.outputs.insert(run_id.clone(), chunks);
        held.results.insert(
            run_id.clone(),
            ResultGetResult {
                run_id: run_id.clone(),
                state: ending.state,
                process_outcome: run.process_outcome.clone(),
                task_outcome: Some(task_outcome.clone()),
                result: ending
                    .report
                    .as_ref()
                    .and_then(|report| report.as_object().cloned()),
                result_diagnostics: Vec::new(),
                flow_result: None,
            },
        );
        held.runs.insert(run_id.clone(), run);
        for entry in &mut held.history {
            if entry.run_id.as_deref() == Some(run_id.as_str()) {
                entry.state = ending.state.as_str().to_owned();
                entry.at = ending.started_at.to_owned();
                entry.task_outcome = Some(task_outcome.clone());
            }
        }
    }

    /// The example world with two saved secrets, Codex and Raycast connected, and the
    /// example run in Recent as its schedule's.
    pub fn world() -> Rc<RefCell<World>> {
        let world = shared();
        {
            let mut held = world.borrow_mut();
            let command = held.commands[0].core.id.clone().unwrap();
            held.secrets = vec![
                secret("slack_token", Some(&command)),
                secret("github_token", None),
            ];
            held.clients = Some(vec![
                client("codex", ClientKind::Mcp, CODEX),
                client("raycast", ClientKind::Raycast, RAYCAST),
                client("app", ClientKind::App, "prn_01j8x3p0a2b4c6d8e0f2g4h6c9"),
            ]);
            let run_id = held.runs.keys().next().unwrap().clone();
            let state = held.runs[&run_id].state;
            let mut entry = held.run_entry(&run_id, state, "A run.");
            entry.schedule_id = Some("sch_01j8x5a0b2c4d6e8f0g2h4j6k8".to_owned());
            let run = held.runs.get_mut(&run_id).unwrap();
            run.requested_by.kind = RequesterKind::Schedule;
            held.history = vec![entry];
        }
        world
    }

    pub fn refreshed(world: &Rc<RefCell<World>>) -> Core {
        let mut app = core(world);
        app.dispatch(Action::Refresh).unwrap();
        app
    }

    pub fn words_of(line: &[StatusPart]) -> String {
        line.iter()
            .map(|part| match part {
                StatusPart::Words { text, .. } | StatusPart::Code { text } => text.clone(),
                StatusPart::Time { .. } => "<time>".to_owned(),
            })
            .collect()
    }

    /// The example command, approved and running on its own.
    pub fn approved_automatic(world: &Rc<RefCell<World>>) {
        let mut world = world.borrow_mut();
        world.set_review_state(ReviewState::Approved);
        let (entry, _) = world.command_mut();
        entry.core.effective_policy = Some(RunPolicy::AllowScoped);
        entry.core.needs_approval = Some(true);
    }

    pub fn decisions(world: &Rc<RefCell<World>>) -> Vec<(Decision, bool)> {
        world
            .borrow()
            .decisions
            .iter()
            .map(|(decision, presence)| (decision.clone(), presence.is_some()))
            .collect()
    }
}

use helpers::*;

/// The menu counts the commands, archived ones left out, the saved secrets and the connected
/// clients, the app itself left out; Recent lists the run that ended with its row word and who
/// started it.
#[test]
fn the_menu_counts_what_each_window_holds_and_lists_recent_runs() {
    let world = world();
    let app = refreshed(&world);
    let menu = app.state().menu.clone().expect("the menu was read");
    assert_eq!(menu.title, strings::ENGINE_MENU_TITLE);
    // The head's wordmark is the title in its two faces, nothing added or left out.
    assert_eq!(
        (menu.wordmark.strong.as_str(), menu.wordmark.rest.as_str()),
        ("Over", "coil")
    );
    assert_eq!(
        format!("{}{}", menu.wordmark.strong, menu.wordmark.rest),
        menu.title
    );
    // A runtime that answers puts no chip in the head, so nothing there reads as a run under way.
    assert_eq!(menu.chip, None);
    assert_eq!(menu.commands.label, strings::ENGINE_MENU_COMMANDS);
    assert_eq!(menu.commands.detail.as_deref(), Some("1"));
    // The rows open windows, so none carries an ellipsis, and Secrets counts as a bare number.
    assert_eq!(menu.secrets.label, "Secrets");
    assert_eq!(menu.secrets.detail.as_deref(), Some("2"));
    assert_eq!(menu.connections.label, "Connections");
    assert_eq!(menu.connections.detail.as_deref(), Some("2"));
    assert_eq!(menu.commands.action, act(WindowAction::OpenCommandsWindow));
    assert_eq!(
        menu.recent_label.as_deref(),
        Some(strings::ENGINE_MENU_RECENT)
    );
    let row = &menu.recent[0];
    assert_eq!(row.word, strings::OUTCOME_FINISHED);
    assert_eq!(row.tone, Tone::Success);
    // When it ended and the routine's summary, if any, then who started it: its schedule.
    let line = words_of(&row.line);
    assert!(line.starts_with("<time>"), "{line}");
    // When it ended reads in the Recent form, its time today and its short weekday ("Fri") or
    // date before, never as the day and time a result's head writes.
    assert!(
        matches!(
            row.line.first(),
            Some(StatusPart::Time {
                style: TimeStyle::ClockOrShortDay,
                ..
            })
        ),
        "{:?}",
        row.line.first()
    );
    assert!(
        line.ends_with(&format!(
            "{}{}",
            strings::SOURCE_SEPARATOR,
            strings::WHO_LINE_SCHEDULED
        )),
        "{line}"
    );
    assert_eq!(
        row.open,
        act(WindowAction::OpenResult {
            run_id: row.run_id.clone()
        })
    );
    // Settings and Quit carry their shortcuts, and no other row has one.
    assert_eq!(menu.open_settings.label, "Settings");
    assert_eq!(menu.open_settings.shortcut.as_deref(), Some("\u{2318},"));
    assert_eq!(menu.open_settings.detail, None);
    assert_eq!(
        menu.open_settings.action,
        act(WindowAction::OpenSettingsFile)
    );
    assert_eq!(menu.quit.shortcut.as_deref(), Some("\u{2318}Q"));
    assert_eq!(menu.quit.detail, None);
    for row in [
        &menu.commands,
        &menu.secrets,
        &menu.connections,
        &menu.schedules,
    ] {
        assert_eq!(row.shortcut, None, "{}", row.label);
    }
}

/// A run that failed says so by its red cross alone: its Recent line is when it ended and who
/// started it, with no word for how it ended. A run that didn't start shares that cross, so its
/// line keeps "didn't start" and why.
#[test]
fn a_failed_run_says_so_by_its_mark_and_a_refused_one_by_its_line() {
    for state in [
        RunState::Failed,
        RunState::TimedOut,
        RunState::InterruptedUnknown,
    ] {
        let world = world();
        {
            let mut held = world.borrow_mut();
            let run_id = held.runs.keys().next().unwrap().clone();
            held.runs.get_mut(&run_id).unwrap().state = state;
            held.history = vec![held.run_entry(&run_id, state, "A run.")];
        }
        let app = refreshed(&world);
        let row = app.state().menu.clone().unwrap().recent[0].clone();
        assert_eq!(row.tone, Tone::Failure, "{state:?}");
        let line = words_of(&row.line);
        assert_eq!(
            line,
            format!(
                "<time>{}{}",
                strings::SOURCE_SEPARATOR,
                strings::WHO_LINE_SCHEDULED,
            ),
            "{state:?}"
        );
        assert!(!line.contains("failed"), "{state:?}: {line}");
    }

    let world = world();
    refuse(
        &world,
        "not_approved",
        Some("never_approved"),
        asked_by(ClientKind::Raycast, "raycast", RAYCAST),
    );
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).ok();
    let row = app.state().menu.clone().unwrap().recent[0].clone();
    assert_eq!(row.tone, Tone::Failure, "the failed run's cross");
    assert_eq!(
        words_of(&row.line),
        format!(
            "<time>{sep}{}{sep}{}{sep}{}",
            strings::RECENT_DIDNT_START,
            strings::REFUSED_NEEDS_APPROVAL,
            strings::WHO_LINE_RAYCAST,
            sep = strings::SOURCE_SEPARATOR,
        )
    );
}

#[cfg(test)]
pub(crate) mod refusals {
    use super::*;

    /// Ends the example run refused at a gate with `code` and `reason`, as `requested_by` asked for
    /// it: the record keeps the runtime's refusal, and its row in Recent the code.
    pub fn refuse(
        world: &std::rc::Rc<std::cell::RefCell<World>>,
        code: &str,
        reason: Option<&str>,
        requested_by: overcoil_protocol::ops::RequestedBy,
    ) -> String {
        use serde_json::json;
        let mut held = world.borrow_mut();
        let run_id = held.runs.keys().next().unwrap().clone();
        let details = match reason {
            Some(reason) => json!({"reason": reason, "run_id": run_id}),
            None => json!({"run_id": run_id}),
        };
        let rejection = serde_json::from_value(json!({
            "code": code,
            "message": format!("Refused with {code}, the runtime\u{2019}s words."),
            "field": null,
            "spans": [],
            "diagnostics": [],
            "retryable": false,
            "next_step": null,
            "details": details
        }))
        .unwrap();
        let run = held.runs.get_mut(&run_id).unwrap();
        run.state = RunState::Rejected;
        run.started_at = None;
        run.process_outcome = None;
        run.task_outcome = None;
        run.rejection = Some(rejection);
        run.requested_by = requested_by;
        let mut entry = held.run_entry(&run_id, RunState::Rejected, "A run.");
        entry.rejection_code = Some(code.to_owned());
        held.history = vec![entry];
        run_id
    }

    pub fn asked_by(
        kind: ClientKind,
        name: &str,
        principal_id: &str,
    ) -> overcoil_protocol::ops::RequestedBy {
        overcoil_protocol::ops::RequestedBy {
            kind: RequesterKind::Principal,
            principal_id: Some(principal_id.to_owned()),
            principal_name: Some(name.to_owned()),
            principal_kind: Some(kind),
            schedule_id: None,
            verification_id: None,
        }
    }
}

use refusals::{asked_by, refuse};

/// A run refused before it started shows in Recent with a cross, says it didn't start and why in
/// a few words, then who asked for it; its result says why in the runtime's words in place of
/// any output, and offers Review, at the version's page in Needs you, in place of Run again,
/// which couldn't start it until the person approves.
#[test]
fn a_run_that_didnt_start_says_why_and_offers_review_while_its_version_waits() {
    use overcoil_app::core::DecisionPage;
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, _) = held.command_mut();
        entry.core.needs_approval = Some(true);
    }
    let run_id = refuse(
        &world,
        "not_approved",
        Some("never_approved"),
        asked_by(ClientKind::Raycast, "raycast", RAYCAST),
    );
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).ok();
    let row = app.state().menu.clone().unwrap().recent[0].clone();
    assert_eq!(row.word, strings::OUTCOME_DIDNT_START);
    assert_eq!(row.tone, Tone::Failure, "a cross, as a run that failed");
    assert_eq!(
        words_of(&row.line),
        format!(
            "<time>{sep}{}{sep}{}{sep}{}",
            strings::RECENT_DIDNT_START,
            strings::REFUSED_NEEDS_APPROVAL,
            strings::WHO_LINE_RAYCAST,
            sep = strings::SOURCE_SEPARATOR,
        )
    );

    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.chip, strings::OUTCOME_DIDNT_START);
    assert_eq!(window.chip_tone, Tone::Failure);
    assert!(words_of(&window.line).contains(strings::WHO_LINE_RAYCAST));
    assert_eq!(
        window.output, None,
        "no output box for a run that never started"
    );
    assert_eq!(
        window.didnt_start.as_deref(),
        Some("Refused with not_approved, the runtime\u{2019}s words.")
    );
    assert_eq!(window.run_again, None);
    assert!(window.fix_with.is_none());
    let review = window
        .review
        .clone()
        .expect("Review, while the version waits");
    assert_eq!(review.label, strings::REVIEW);
    let command_id = world.borrow().commands[0].core.id.clone().unwrap();
    assert_eq!(
        review.action,
        Action::OpenDecisions {
            page: Some(DecisionPage::Command { command_id }),
        }
    );
    // Copy details carries why, as the window says it.
    app.dispatch(window.copy_details.action).unwrap();
    assert!(app.state().effects.iter().any(|effect| matches!(
        effect,
        Effect::CopyText { text, .. } if text.contains("Refused with not_approved")
    )));
    support::record_screen("engine-result-didnt-start", &app);
}

/// Who started a run follows its line in Recent for each requester the design names, and a run
/// whose refusal another run could get past offers Run again and no Review: a declined
/// confirmation, and an agent the person hasn't allowed, whose refusal the person's own run never
/// meets. A command turned off offers neither.
#[test]
fn recent_says_who_started_a_run_and_run_again_shows_where_it_could_start() {
    let cases = [
        (
            "confirmation_declined",
            None,
            asked_by(ClientKind::StreamDeck, "stream-deck", RAYCAST),
            strings::REFUSED_DECLINED,
            strings::WHO_LINE_STREAM_DECK.to_owned(),
            true,
        ),
        (
            "not_approved",
            Some("client_not_allowed"),
            asked_by(ClientKind::Mcp, "codex", CODEX),
            strings::REFUSED_AGENT_NOT_ALLOWED,
            overcoil_app::core::labels::client_label("codex"),
            true,
        ),
        (
            "command_disabled",
            None,
            asked_by(ClientKind::Cli, "cli", RAYCAST),
            strings::REFUSED_TURNED_OFF,
            strings::CLIENT_CLI_ASKER.to_owned(),
            false,
        ),
    ];
    for (code, reason, requested_by, why, who, again) in cases {
        let world = world();
        approved_automatic(&world);
        let run_id = refuse(&world, code, reason, requested_by);
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        let row = app.state().menu.clone().unwrap().recent[0].clone();
        assert_eq!(row.tone, Tone::Failure, "{code}");
        assert_eq!(
            words_of(&row.line),
            format!(
                "<time>{sep}{}{sep}{why}{sep}{who}",
                strings::RECENT_DIDNT_START,
                sep = strings::SOURCE_SEPARATOR,
            ),
            "{code}"
        );
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        let window = app.state().result_window.clone().unwrap();
        assert_eq!(window.run_again.is_some(), again, "{code}");
        assert_eq!(window.review, None, "{code}");
        assert!(window.didnt_start.is_some(), "{code}");
    }
}

/// A Recent row and a run's result window name the command by the catalogue's title while it is
/// in the catalogue; once it has left, by the title the run was requested under, and by the name
/// the run recorded when it recorded no title, never by the command's ID.
#[test]
fn a_run_keeps_its_title_after_its_command_leaves_the_catalogue() {
    const RAN_UNDER: &str = "Print a message, as it ran";
    let world = world();
    let (run_id, id, title, name) = {
        let mut held = world.borrow_mut();
        let run_id = held.runs.keys().next().unwrap().clone();
        let run = held.runs.get_mut(&run_id).unwrap();
        run.command.title = Some(RAN_UNDER.to_owned());
        let run = held.runs[&run_id].clone();
        let entry = &held.commands[0];
        assert_eq!(entry.core.id.as_ref(), Some(&run.command.id));
        let title = entry.authored.as_ref().unwrap().title.clone();
        for other in [RAN_UNDER, run.command.name.as_str()] {
            assert_ne!(title, other, "the titles and the name tell the cases apart");
        }
        (
            run_id,
            run.command.id.clone(),
            title,
            run.command.name.clone(),
        )
    };
    let shown = || {
        let mut app = refreshed(&world);
        let row = app.state().menu.clone().unwrap().recent[0].title.clone();
        app.dispatch(act(WindowAction::OpenResult {
            run_id: run_id.clone(),
        }))
        .unwrap();
        (row, app.state().result_window.clone().unwrap().title)
    };
    assert_eq!(shown(), (title.clone(), title));

    world.borrow_mut().commands.clear();
    assert_eq!(shown(), (RAN_UNDER.to_owned(), RAN_UNDER.to_owned()));

    world
        .borrow_mut()
        .runs
        .get_mut(&run_id)
        .unwrap()
        .command
        .title = None;
    let (row, window) = shown();
    assert_eq!(
        (row.as_str(), window.as_str()),
        (name.as_str(), name.as_str())
    );
    assert_ne!(row, id);
}

/// The icon flows while a run is past its boundary and carries the badge while anything waits,
/// both at once, and says how many in words a screen reader hears; the Appearance switch's options each write their own value, and
/// the windows draw in the one the settings file names.
#[test]
fn the_icon_flows_while_anything_runs_and_the_appearance_switch_writes_its_option() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        let run_id = held.runs.keys().next().unwrap().clone();
        held.runs.get_mut(&run_id).unwrap().state = RunState::Running;
        held.history = vec![held.run_entry(&run_id, RunState::Running, "A run.")];
        held.runtime.settings.appearance = Appearance::Dark;
    }
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, show) = held.command_mut();
        entry.core.needs_approval = Some(true);
        entry.core.approval = None;
        show.core.needs_approval = Some(true);
        show.core.approval = None;
    }
    let mut app = refreshed(&world);
    let menu = app.state().menu.clone().expect("the menu was read");
    assert!(menu.icon.running);
    assert!(menu.icon.needs_you);
    assert_eq!(menu.icon.label, strings::status_item_label(1, 1, 0));
    assert_eq!(app.state().appearance, Some(AppearanceChoice::Dark));
    let selected: Vec<_> = menu
        .appearance
        .options
        .iter()
        .filter(|option| option.selected)
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(selected, [strings::ENGINE_MENU_APPEARANCE_DARK]);
    let light = menu.appearance.options[1].action.clone();
    assert_eq!(
        light,
        Action::SetAppearance {
            appearance: AppearanceChoice::Light
        }
    );
    app.dispatch(light).unwrap();
    assert_eq!(
        world.borrow().settings_sets.last(),
        Some(&SettingChange::Appearance(Appearance::Light))
    );
}

/// The settings file's `menu_bar.show` turns the icon and its menu off; a runtime that never
/// answered still leaves the menu, which says it isn't responding and what to do.
#[test]
fn the_menu_follows_menu_bar_show_and_says_when_the_runtime_is_away() {
    let world = world();
    world.borrow_mut().runtime.settings.menu_bar.show = false;
    let app = refreshed(&world);
    assert!(app.state().menu.is_none());

    let world = world_unreachable();
    let mut app = core(&world);
    let _ = app.dispatch(Action::Refresh);
    let menu = app.state().menu.clone().expect("the menu says why");
    let chip = menu
        .chip
        .clone()
        .expect("a runtime that never answered has its chip");
    assert_eq!(chip.word, strings::ENGINE_MENU_NOT_RESPONDING);
    assert_eq!(chip.tone, Tone::Failure);
    assert_eq!(chip.help, strings::ITEM_RUNTIME_UNREACHABLE_DETAIL);
    assert!(menu.needs_you.is_empty() && menu.recent.is_empty());
    assert!(!menu.icon.needs_you);
    assert!(!menu.icon.running);
}

fn world_unreachable() -> std::rc::Rc<std::cell::RefCell<World>> {
    let world = shared();
    world.borrow_mut().transport_down = true;
    world
}

/// A connected Stream Deck client has its row, told apart by its kind; opening the window asks
/// the shell what Stream Deck holds, and while it holds no plugin or another version the row says
/// so with the button that opens the bundle's installer (`spec/design/core-screens.md`, the
/// Connections window).
#[test]
fn the_stream_deck_row_offers_the_plugin_when_stream_deck_lacks_the_bundles() {
    let world = world();
    world
        .borrow_mut()
        .clients
        .get_or_insert_with(Vec::new)
        .push(client(
            "stream-deck",
            ClientKind::StreamDeck,
            "prn_01j8x3p0a2b4c6d8e0f2g4h6d1",
        ));
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    assert!(app.state().effects.contains(&Effect::CheckStreamDeck));
    let row = |app: &support::Core| {
        app.state()
            .connections_window
            .clone()
            .unwrap()
            .rows
            .into_iter()
            .find(|row| row.name == "Stream Deck")
            .expect("the Stream Deck row")
    };
    let shown = row(&app);
    assert_eq!(shown.line, "Runs commands with a Stream Deck button");
    assert!(
        shown.grants.is_empty(),
        "nothing is said before the shell looks"
    );

    let bundled = overcoil_app::core::bundled_stream_deck_version();
    for (version, line, label) in [
        (
            None,
            "The plugin isn\u{2019}t installed in Stream Deck",
            "Install plugin",
        ),
        (
            Some("0.0.1.0".to_owned()),
            "The plugin in Stream Deck is out of date",
            "Update plugin",
        ),
    ] {
        app.dispatch(Action::StreamDeckChecked {
            found: StreamDeckFound {
                app_installed: true,
                plugin_version: version,
            },
        })
        .unwrap();
        let shown = row(&app);
        assert_eq!(shown.grants.len(), 1);
        assert_eq!(shown.grants[0].label, line);
        assert_eq!(shown.grants[0].button.label, label);
        assert!(!shown.grants[0].button.touch_id);
        app.dispatch(shown.grants[0].button.action.clone()).unwrap();
        assert_eq!(app.state().effects, [Effect::OpenStreamDeckInstaller]);
    }
    app.dispatch(Action::StreamDeckChecked {
        found: StreamDeckFound {
            app_installed: true,
            plugin_version: Some(bundled),
        },
    })
    .unwrap();
    assert!(row(&app).grants.is_empty());
    assert_eq!(
        app.dispatch(Action::InstallStreamDeckPlugin),
        Err(ActionError::StreamDeckInstallNotOffered)
    );
}

/// Disconnecting Stream Deck turns its whole row at once: the badge says Not connected and
/// Connect comes back, as setup's card says, with no other read between.
#[test]
fn a_disconnected_stream_deck_row_says_not_connected_and_offers_connect() {
    const STREAM_DECK: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6d1";
    let world = world();
    world
        .borrow_mut()
        .clients
        .get_or_insert_with(Vec::new)
        .push(client("stream-deck", ClientKind::StreamDeck, STREAM_DECK));
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    app.dispatch(Action::StreamDeckChecked {
        found: StreamDeckFound {
            app_installed: true,
            plugin_version: Some(overcoil_app::core::bundled_stream_deck_version()),
        },
    })
    .unwrap();
    let shown = connection(&app, "Stream Deck");
    assert_eq!(shown.pill, strings::CONNECTIONS_WINDOW_CONNECTED);
    let disconnect = shown.disconnect.expect("a connected row has Disconnect");

    app.dispatch(disconnect.action.unwrap()).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::RevokeClient(revoke), false)] if revoke.principal_id == STREAM_DECK
    ));
    let shown = connection(&app, "Stream Deck");
    assert_eq!(shown.principal_id, None);
    assert!(shown.disconnect.is_none());
    assert_eq!(shown.pill, strings::CLIENT_NOT_CONNECTED);
    assert_eq!(shown.pill_tone, Tone::Neutral);
    let connect = shown.button.expect("Connect comes back");
    assert_eq!(connect.label, strings::CONNECT);
    assert!(!connect.off);
}

/// Disconnect sends at once with no Touch ID while no flow the client started runs; while one
/// runs it asks once, Cancel sends nothing, and the answer goes as `running_flows`.
#[test]
fn disconnecting_asks_once_while_a_flow_the_client_started_runs() {
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    let window = app.state().connections_window.clone().unwrap();
    // Claude Code isn't connected, so its row offers Connect; the connected ones follow it.
    let connected: Vec<_> = window
        .rows
        .iter()
        .filter(|row| row.principal_id.is_some())
        .collect();
    let names: Vec<_> = connected.iter().map(|row| row.name.clone()).collect();
    assert_eq!(names, ["Codex", "Raycast"]);
    assert_eq!(connected[0].line, strings::CONNECTIONS_WINDOW_AGENT_LINE);
    assert_eq!(connected[1].line, strings::CONNECTIONS_WINDOW_RAYCAST_LINE);
    assert_eq!(
        window.note.as_deref(),
        Some(
            "Connecting and allowing ask for Touch ID.\nDisconnecting and withdrawing don\u{2019}t."
        )
    );
    // A connected row has Disconnect as an icon button, and no other button.
    assert_eq!(connected[1].button, None);
    let disconnect = connected[1].disconnect.clone().unwrap();
    assert_eq!(disconnect.icon, overcoil_app::core::RowIcon::Disconnect);
    assert_eq!(disconnect.label, strings::CONNECTIONS_WINDOW_DISCONNECT);
    assert_eq!(disconnect.help, strings::CONNECTIONS_WINDOW_DISCONNECT);
    assert!(!disconnect.touch_id);
    app.dispatch(disconnect.action.unwrap()).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::RevokeClient(revoke), false)]
            if revoke.principal_id == RAYCAST && revoke.running_flows.is_none()
    ));

    // A flow Codex asked for is running.
    {
        let mut held = world.borrow_mut();
        held.decisions.clear();
        let mut flow = flow_run(FLOW_RUN, RunState::Running);
        flow.requested_by.kind = RequesterKind::Principal;
        flow.requested_by.schedule_id = None;
        flow.requested_by.principal_id = Some(CODEX.to_owned());
        let mut entry = held.run_entry(FLOW_RUN, RunState::Running, "A run.");
        entry.principal_id = Some(CODEX.to_owned());
        held.history.insert(0, entry);
        held.step_rows.insert(FLOW_RUN.to_owned(), Vec::new());
        held.runs.insert(FLOW_RUN.to_owned(), flow);
    }
    app.dispatch(act(WindowAction::ConnectionsDisconnect {
        principal_id: CODEX.to_owned(),
    }))
    .unwrap();
    let question = app.state().stop_question.clone().unwrap();
    // The press opened the question, which comes forward with the keyboard over its window,
    // closing the menu first, as a pause the menu asks it for does.
    assert_eq!(
        app.state().effects,
        [
            Effect::CloseMenu,
            Effect::RaiseWindow {
                window: AppWindow::StopQuestion
            }
        ]
    );
    assert_eq!(question.title, strings::STOP_QUESTION_TITLE);
    assert_eq!(
        question.message,
        strings::stop_question_disconnecting("Codex", 1)
    );
    assert_eq!(question.finish.label, strings::STOP_QUESTION_FINISH);
    assert_eq!(question.stop.label, strings::STOP_QUESTION_STOP);
    app.dispatch(question.cancel.action).unwrap();
    assert!(app.state().stop_question.is_none());
    assert!(decisions(&world).is_empty());

    app.dispatch(act(WindowAction::ConnectionsDisconnect {
        principal_id: CODEX.to_owned(),
    }))
    .unwrap();
    let finish = app.state().stop_question.clone().unwrap().finish.action;
    app.dispatch(finish).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::RevokeClient(revoke), false)]
            if revoke.principal_id == CODEX
                && revoke.running_flows == Some(RunningFlows::Finish)
    ));
}

/// A grant made apart shows under its client with Withdraw, which takes it away at once.
#[test]
fn withdraw_takes_the_scheduled_runs_grant_away_without_touch_id() {
    let world = world();
    world.borrow_mut().clients.as_mut().unwrap()[0]
        .capability_grants
        .push(CapabilityGrantEntry {
            capability: overcoil_protocol::ops::Capability::RunsObserveScheduled,
            recorded_at: "2026-11-01T09:00:00.000Z".to_owned(),
        });
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    let grant = connection(&app, "Codex").grants[0].clone();
    assert_eq!(grant.label, strings::CONNECTIONS_WINDOW_SEES_SCHEDULED);
    assert!(!grant.button.touch_id);
    app.dispatch(grant.button.action).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::WithdrawCapability(choice), false)] if choice.principal_id == CODEX
    ));
}

/// An agent host's line says whether it runs commands without approval: Allow, with Touch ID and
/// no page, grants it apart with the person's presence, and once granted Withdraw takes it away at
/// once with no Touch ID (`spec/design/core-screens.md`, the Connections window).
#[test]
fn allow_lets_an_agent_run_without_approval_with_touch_id_and_withdraw_takes_it_away() {
    use overcoil_protocol::ops::Capability;
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    let window = app.state().connections_window.clone().unwrap();
    assert_eq!(
        window.note.as_deref(),
        Some(
            "Connecting and allowing ask for Touch ID.\nDisconnecting and withdrawing don\u{2019}t."
        )
    );
    let allow = connection(&app, "Codex").grants[0].clone();
    assert_eq!(allow.label, strings::CONNECTIONS_WINDOW_RUNS_ONLY_APPROVED);
    assert!(allow.button.touch_id);
    assert!(
        connection(&app, "Raycast").grants.is_empty(),
        "Raycast reads no such grant"
    );
    app.dispatch(allow.button.action).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::GrantCapability(choice))
            if choice.principal_id == CODEX && choice.capability == Capability::RunsWithoutApproval
    ));
    assert!(decisions(&world).is_empty(), "nothing goes before presence");
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::GrantCapability(choice), true)]
            if choice.principal_id == CODEX && choice.capability == Capability::RunsWithoutApproval
    ));

    world.borrow_mut().clients.as_mut().unwrap()[0]
        .capability_grants
        .push(CapabilityGrantEntry {
            capability: Capability::RunsWithoutApproval,
            recorded_at: "2026-11-01T09:00:00.000Z".to_owned(),
        });
    app.dispatch(Action::Refresh).unwrap();
    let withdraw = connection(&app, "Codex").grants[0].clone();
    assert_eq!(
        withdraw.label,
        strings::CONNECTIONS_WINDOW_RUNS_WITHOUT_APPROVAL
    );
    assert!(!withdraw.button.touch_id);
    app.dispatch(withdraw.button.action).unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::WithdrawCapability(choice), false))
            if choice.principal_id == CODEX && choice.capability == Capability::RunsWithoutApproval
    ));
}

/// A command-line client holding access to every run is "Terminal" with "Sees every run", whose
/// Withdraw takes the grant away at once with no Touch ID; without the grant it has no such line.
#[test]
fn withdraw_takes_the_terminals_every_run_access_away_without_touch_id() {
    use overcoil_protocol::ops::{Capability, ClientKind};
    let world = world();
    let terminal = "prn_01j8x3p0a2b4c6d8e0f2g4h6d2";
    {
        let mut held = world.borrow_mut();
        let mut cli = client("cli", ClientKind::Cli, terminal);
        cli.capability_grants.push(CapabilityGrantEntry {
            capability: Capability::RunsObserveAll,
            recorded_at: "2026-11-01T09:00:00.000Z".to_owned(),
        });
        held.clients.as_mut().unwrap().push(cli);
    }
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    let window = app.state().connections_window.clone().unwrap();
    let row = window
        .rows
        .iter()
        .find(|row| row.principal_id.as_deref() == Some(terminal))
        .unwrap()
        .clone();
    assert_eq!(row.name, "Terminal");
    assert_eq!(row.grants.len(), 1);
    let grant = row.grants[0].clone();
    assert_eq!(grant.label, strings::CONNECTIONS_WINDOW_SEES_EVERY_RUN);
    assert!(!grant.button.touch_id);
    app.dispatch(grant.button.action).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::WithdrawCapability(choice), false)]
            if choice.principal_id == terminal && choice.capability == Capability::RunsObserveAll
    ));

    world
        .borrow_mut()
        .clients
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|client| client.principal_id == terminal)
        .unwrap()
        .capability_grants
        .clear();
    app.dispatch(Action::Refresh).unwrap();
    let window = app.state().connections_window.clone().unwrap();
    assert!(
        window
            .rows
            .iter()
            .find(|row| row.principal_id.as_deref() == Some(terminal))
            .unwrap()
            .grants
            .is_empty()
    );
}

/// The Secrets window names each saved secret and the commands that use it, never a value;
/// Replace opens the field, whose Save takes Touch ID, and then the field's value travels only in
/// `set_secret`; Delete asks once, and its question's Delete takes Touch ID. Replace and Delete
/// only open something, so neither carries the Touch ID mark; the buttons that ask do.
#[test]
fn replace_and_delete_take_touch_id() {
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    let window = app.state().secrets_window.clone().unwrap();
    assert_eq!(window.title, strings::SECRETS_WINDOW_TITLE);
    let names: Vec<_> = window.rows.iter().map(|row| row.name.clone()).collect();
    assert_eq!(names, ["github_token", "slack_token"]);
    assert!(words_of(&window.rows[0].line).starts_with(strings::SECRETS_WINDOW_UNUSED));
    assert!(
        words_of(&window.rows[1].line).starts_with("Used by "),
        "{:?}",
        window.rows[1].line
    );
    // Replace and Delete are icon buttons named in full, which only open their field and
    // question and carry no Touch ID.
    let row = &window.rows[1];
    assert!(!row.replace.touch_id && !row.delete.touch_id);
    assert_eq!(row.replace.icon, overcoil_app::core::RowIcon::Replace);
    assert_eq!(row.replace.label, "Replace value");
    assert_eq!(row.replace.help, "Replace value");
    assert_eq!(row.delete.icon, overcoil_app::core::RowIcon::Delete);
    assert_eq!(row.delete.label, strings::SECRETS_WINDOW_DELETE);
    assert_eq!(row.delete.help, strings::SECRETS_WINDOW_DELETE);

    app.dispatch(window.rows[1].replace.action.clone().unwrap())
        .unwrap();
    let field = app
        .state()
        .secrets_window
        .clone()
        .unwrap()
        .replacing
        .unwrap();
    assert_eq!(field.name, "slack_token");
    assert!(field.save.touch_id && !field.cancel.touch_id);
    assert_eq!(
        field.save.touch_id_label.as_deref(),
        Some(strings::ASKS_FOR_TOUCH_ID)
    );
    app.dispatch(field.save.action).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::SecretSet(slot)) if slot.slot == "slack_token"
    ));
    assert_eq!(
        app.state().secrets_window.clone().unwrap().stage,
        ApprovalStage::Authenticating
    );
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendSecretValue))
    );
    app.set_secret(SecretInput::new("new-value".to_owned()))
        .unwrap();
    assert_eq!(world.borrow().secret_assertions.last(), Some(&true));
    assert!(
        app.state()
            .secrets_window
            .clone()
            .unwrap()
            .replacing
            .is_none()
    );
    // The value reaches the keychain and nothing a shell or a log sees, nor anything derived
    // from it, such as its length.
    assert_eq!(world.borrow().keychain["slack_token"], "new-value");
    let seen = support::visible(&app, &world.borrow());
    assert!(!seen.contains("new-value"));
    assert!(!seen.contains(&format!("{} characters", "new-value".len())));
    assert_eq!(
        format!("{:?}", SecretInput::new("new-value".to_owned())),
        "SecretInput(..)"
    );

    app.dispatch(act(WindowAction::SecretsDelete {
        name: "github_token".to_owned(),
    }))
    .unwrap();
    let question = app
        .state()
        .secrets_window
        .clone()
        .unwrap()
        .deleting
        .unwrap();
    assert_eq!(
        question.title,
        strings::secrets_window_delete_title("github_token")
    );
    assert!(question.confirm.touch_id && !question.cancel.touch_id);
    app.dispatch(question.confirm.action).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::SecretRemove(slot), true)) if slot.slot == "github_token"
    ));
}

/// A refused save shows the runtime's words, and the value reaches neither the keychain nor
/// anything a shell or a log sees; with no field open, a value sends nothing.
#[test]
fn a_refused_save_shows_no_value() {
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    assert_eq!(
        app.set_secret(SecretInput::new("typed-value".to_owned())),
        Err(ActionError::NoSecretSheetOpen)
    );
    app.dispatch(act(WindowAction::SecretsReplace {
        name: "slack_token".to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::SecretsSave)).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    world.borrow_mut().channel_refusal =
        Some(support::refusal("invalid_params", "The value is too long."));
    // The window says the runtime's words in place of an error.
    app.set_secret(SecretInput::new("typed-value".to_owned()))
        .unwrap();
    assert!(!world.borrow().keychain.contains_key("slack_token"));
    let seen = support::visible(&app, &world.borrow());
    assert!(!seen.contains("typed-value"));
    assert!(
        seen.contains("The value is too long."),
        "the runtime's words show"
    );
}

/// The add row sits at the top of the list in every state, with an empty name, Save off and the
/// hint saying what a name is; Save stays off until both fields hold something and the name is
/// one a command file can name, and a name it can't name says why; a new name's Save takes
/// Touch ID for that slot, the value travels only in `set_secret`, which creates it though no
/// command uses it yet (`spec/policy/decisions.md`, `decision.secret_set`), and the row empties
/// and stays.
#[test]
fn the_add_row_saves_a_new_name_with_touch_id() {
    use overcoil_app::core::Tone;
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    let window = app.state().secrets_window.clone().unwrap();
    assert_eq!(
        window.note.as_deref(),
        Some("Saving, replacing and deleting a secret ask for Touch ID.")
    );
    let adding = window.add_row;
    assert_eq!(adding.name, "");
    assert_eq!(
        adding.name_placeholder,
        strings::SECRETS_WINDOW_NAME_PLACEHOLDER
    );
    assert_eq!(adding.field_label, strings::SECRET_FIELD_LABEL);
    assert_eq!(adding.hint, strings::SECRETS_WINDOW_NAME_HINT);
    assert_eq!(adding.hint_tone, Tone::Neutral);
    assert!(
        adding.save.touch_id && adding.save.off,
        "nothing to save yet"
    );
    assert_eq!(
        adding.save.action,
        act(WindowAction::SecretsAddSave),
        "the row's Save is its own, apart from Replace's"
    );

    // A value with no name, and a name with no value, leave Save off.
    app.dispatch(act(WindowAction::SecretsEditValue { filled: true }))
        .unwrap();
    assert!(app.state().secrets_window.clone().unwrap().add_row.save.off);
    assert_eq!(
        app.dispatch(act(WindowAction::SecretsAddSave)),
        Err(ActionError::InvalidSecretName(String::new()))
    );
    app.dispatch(act(WindowAction::SecretsEditValue { filled: false }))
        .unwrap();
    app.dispatch(act(WindowAction::SecretsEditName {
        text: "notion_api_key2".to_owned(),
    }))
    .unwrap();
    assert!(app.state().secrets_window.clone().unwrap().add_row.save.off);
    assert_eq!(
        app.dispatch(act(WindowAction::SecretsAddSave)),
        Err(ActionError::SecretIncomplete)
    );
    app.dispatch(act(WindowAction::SecretsEditValue { filled: true }))
        .unwrap();

    // Each name a command file can't name says why, and Save stays off.
    let too_long = "a".repeat(65);
    let refused = [
        ("Slack_token", strings::SECRETS_WINDOW_NAME_FIRST.to_owned()),
        ("_token", strings::SECRETS_WINDOW_NAME_FIRST.to_owned()),
        ("9token", strings::SECRETS_WINDOW_NAME_FIRST.to_owned()),
        (
            "slack-token",
            strings::SECRETS_WINDOW_NAME_CHARACTERS.to_owned(),
        ),
        (
            "slack token",
            strings::SECRETS_WINDOW_NAME_CHARACTERS.to_owned(),
        ),
        (
            "slack\u{e9}",
            strings::SECRETS_WINDOW_NAME_CHARACTERS.to_owned(),
        ),
        (too_long.as_str(), strings::secrets_window_name_too_long(64)),
    ];
    for (name, why) in refused {
        app.dispatch(act(WindowAction::SecretsEditName {
            text: name.to_owned(),
        }))
        .unwrap();
        let adding = app.state().secrets_window.clone().unwrap().add_row;
        assert_eq!(adding.name, name);
        assert_eq!(adding.hint, why, "{name}");
        assert_eq!(adding.hint_tone, Tone::Failure, "{name}");
        assert!(adding.save.off, "{name}");
        assert_eq!(
            app.dispatch(act(WindowAction::SecretsAddSave)),
            Err(ActionError::InvalidSecretName(name.to_owned()))
        );
    }
    assert!(world.borrow().challenges.is_empty(), "no name went out");

    // The longest name a command file can name, and a new name, can be saved.
    for name in ["a".repeat(64), "a".to_owned(), "notion_api_key2".to_owned()] {
        app.dispatch(act(WindowAction::SecretsEditName { text: name.clone() }))
            .unwrap();
        let adding = app.state().secrets_window.clone().unwrap().add_row;
        assert_eq!(adding.hint, strings::SECRETS_WINDOW_NAME_HINT, "{name}");
        assert!(!adding.save.off, "{name}");
    }
    let adding = app.state().secrets_window.clone().unwrap().add_row;
    app.dispatch(adding.save.action).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::SecretSet(slot)) if slot.slot == "notion_api_key2"
    ));
    // The name is what the pressed Save carries, so it can't change while Touch ID asks.
    let token = support::ask(&app);
    assert!(app.state().secrets_window.clone().unwrap().add_row.name_off);
    assert_eq!(
        app.dispatch(act(WindowAction::SecretsEditName {
            text: "other".to_owned(),
        })),
        Err(ActionError::PresenceRequired)
    );
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendSecretValue))
    );
    app.set_secret(SecretInput::new("added-value".to_owned()))
        .unwrap();
    assert_eq!(world.borrow().secret_assertions.last(), Some(&true));
    assert_eq!(world.borrow().keychain["notion_api_key2"], "added-value");
    let window = app.state().secrets_window.clone().unwrap();
    assert_eq!(window.add_row.name, "", "a saved secret empties the row");
    assert_eq!(window.add_row.hint, strings::SECRETS_WINDOW_NAME_HINT);
    assert!(window.add_row.save.off, "its value is gone with it");
    assert!(!window.add_row.name_off);
    assert!(window.rows.iter().any(|row| row.name == "notion_api_key2"));
    let seen = support::visible(&app, &world.borrow());
    assert!(!seen.contains("added-value"));
}

/// A name a secret is saved under already says Save replaces its value, and Save replaces it as
/// Replace would. The add row stays beside Replace's field and Delete's question, which close
/// each other: Cancel and their own saves leave the row's name, the row's Save saves its own name
/// with Replace's field open and leaves the field, and a cancelled Touch ID keeps the row. The
/// window empties the row once it closes.
#[test]
fn the_add_row_stays_beside_replace_and_delete() {
    use overcoil_app::core::Tone;
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    app.dispatch(act(WindowAction::SecretsEditName {
        text: "slack_token".to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::SecretsEditValue { filled: true }))
        .unwrap();
    let adding = app.state().secrets_window.clone().unwrap().add_row;
    assert_eq!(adding.hint, strings::SECRETS_WINDOW_NAME_SAVED);
    assert_eq!(adding.hint_tone, Tone::Caution);
    assert!(!adding.save.off);

    // Replace and Delete close each other and leave the row.
    app.dispatch(act(WindowAction::SecretsReplace {
        name: "github_token".to_owned(),
    }))
    .unwrap();
    let window = app.state().secrets_window.clone().unwrap();
    assert!(window.replacing.is_some());
    assert_eq!(window.add_row.name, "slack_token");
    app.dispatch(act(WindowAction::SecretsDelete {
        name: "github_token".to_owned(),
    }))
    .unwrap();
    let window = app.state().secrets_window.clone().unwrap();
    assert!(window.replacing.is_none() && window.deleting.is_some());
    assert_eq!(window.add_row.name, "slack_token");
    app.dispatch(act(WindowAction::SecretsCancel)).unwrap();
    let window = app.state().secrets_window.clone().unwrap();
    assert!(window.deleting.is_none());
    assert_eq!(window.add_row.name, "slack_token", "Cancel leaves the row");
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().decisions.is_empty());

    // A cancelled Touch ID keeps what the row holds.
    app.dispatch(act(WindowAction::SecretsAddSave)).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    let adding = app.state().secrets_window.clone().unwrap().add_row;
    assert_eq!(adding.name, "slack_token");
    assert!(!adding.save.off);

    // With Replace's field open, the row's Save saves the row's name over the saved value and
    // leaves the field open.
    app.dispatch(act(WindowAction::SecretsReplace {
        name: "github_token".to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::SecretsAddSave)).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::SecretSet(slot)) if slot.slot == "slack_token"
    ));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    app.set_secret(SecretInput::new("replaced-value".to_owned()))
        .unwrap();
    assert_eq!(world.borrow().keychain["slack_token"], "replaced-value");
    let window = app.state().secrets_window.clone().unwrap();
    assert_eq!(window.add_row.name, "");
    assert_eq!(
        window.replacing.map(|field| field.name).as_deref(),
        Some("github_token")
    );

    // Replace's own Save closes its field and leaves what the row holds.
    app.dispatch(act(WindowAction::SecretsEditName {
        text: "half_typed".to_owned(),
    }))
    .unwrap();
    app.dispatch(act(WindowAction::SecretsSave)).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::SecretSet(slot)) if slot.slot == "github_token"
    ));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    app.set_secret(SecretInput::new("other-value".to_owned()))
        .unwrap();
    assert_eq!(world.borrow().keychain["github_token"], "other-value");
    let window = app.state().secrets_window.clone().unwrap();
    assert!(window.replacing.is_none());
    assert_eq!(window.add_row.name, "half_typed");

    // Closing the window empties the row.
    app.dispatch(act(WindowAction::CloseSecretsWindow)).unwrap();
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    let adding = app.state().secrets_window.clone().unwrap().add_row;
    assert_eq!(adding.name, "");
    assert!(adding.save.off);
}

/// With nothing saved, the add row shows at the top of the list, and "No secrets saved yet."
/// under it.
#[test]
fn the_add_row_shows_while_nothing_is_saved() {
    let world = world();
    world.borrow_mut().secrets.clear();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    let window = app.state().secrets_window.clone().unwrap();
    assert!(window.rows.is_empty());
    assert_eq!(window.empty.as_deref(), Some(strings::SECRETS_WINDOW_EMPTY));
    assert_eq!(window.add_row.name, "");
}

/// A command's line follows the table: a version waiting for approval names the version its tap
/// records, an approved command running on its own says so with its first schedule's timing, and
/// a file that needs no approval says so. Disable and Archive go at once; Enable and Restore take
/// Touch ID; an archived command is listed apart with Restore.
#[test]
fn the_commands_window_lines_and_lifecycle() {
    let world = world();
    approved_automatic(&world);
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(
        window.note.as_deref(),
        Some(
            "Turning on Raycast or Deck for an approved command, enabling, restoring and adding a folder ask for Touch ID."
        )
    );
    assert_eq!(window.add_folder.label, strings::COMMANDS_WINDOW_ADD_FOLDER);
    // Add folder opens the folder panel; the folder chosen is what takes Touch ID.
    assert!(!window.add_folder.touch_id);
    assert_eq!(window.add_folder.touch_id_label, None);
    assert_eq!(window.done.touch_id_label, None);
    let row = window.folders[0].rows[0].clone();
    assert!(
        row.line.starts_with(strings::COMMANDS_WINDOW_AUTOMATIC),
        "{}",
        row.line
    );
    assert!(!row.attention);
    assert!(!row.dimmed);
    let disable = row.lifecycle.clone().unwrap();
    assert_eq!(disable.label, strings::COMMANDS_WINDOW_DISABLE);
    assert!(!disable.touch_id);
    app.dispatch(disable.action.unwrap()).unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((
            Decision::Lifecycle(LifecycleDecision::Disable { disabled: true, .. }),
            false
        ))
    ));

    // Disabled by the person: Enable takes Touch ID.
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(
        window.folders[0].rows[0].line,
        strings::COMMANDS_WINDOW_TURNED_OFF
    );
    assert!(
        window.folders[0].rows[0].dimmed,
        "a command turned off reads dimmed"
    );
    let enable = window.folders[0].rows[0].lifecycle.clone().unwrap();
    assert_eq!(enable.label, strings::COMMANDS_WINDOW_ENABLE);
    assert!(enable.touch_id);
    // Its name already says it asks, so no hint repeats it.
    assert_eq!(enable.hint, None);
    app.dispatch(enable.action.unwrap()).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::Lifecycle(LifecycleDecision::Disable {
            disabled: false,
            ..
        }))
    ));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((
            Decision::Lifecycle(LifecycleDecision::Disable {
                disabled: false,
                ..
            }),
            true
        ))
    ));

    // Archive goes at once and lists the command apart, with Restore.
    let archive = app.state().commands_window.clone().unwrap().folders[0].rows[0]
        .archive
        .clone()
        .unwrap();
    assert!(!archive.touch_id);
    app.dispatch(archive.action.unwrap()).unwrap();
    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
    }
    app.dispatch(Action::Refresh).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert!(window.folders[0].rows.is_empty());
    assert_eq!(
        window.archived_label,
        Some(strings::commands_window_archived(1))
    );
    assert_eq!(
        words_of(&window.archived[0].line),
        format!(
            "{}<time>{}",
            strings::COMMANDS_WINDOW_ARCHIVED_ON,
            strings::commands_window_archived_from("personal")
        )
    );
    let restore = window.archived[0].restore.clone();
    assert!(restore.touch_id);
    app.dispatch(restore.action).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::Lifecycle(LifecycleDecision::Restore { .. }), true))
    ));
}

/// A command file that joins a registered folder while the app runs reaches the app without a
/// relaunch. The runtime announces no change of its catalogue, so the timer reads the list again:
/// a file that needs approval is listed in the open Commands window, waits in Needs you and on
/// the menu bar icon, and opens the decision window at its page; a file that needs none is
/// listed by the Commands window's opening alone.
#[test]
fn a_command_added_while_the_app_runs_reaches_the_app() {
    use std::cell::RefCell;
    use std::rc::Rc;

    const ADDED: &str = "3f0b6c2e-9a71-4d58-b2e4-7c1a9d0e5f36";
    const QUIET: &str = "a4c2e8f1-5b37-4c9d-8e06-2d7f1b3a9c54";
    let world = world();
    approved_automatic(&world);
    let add = |world: &Rc<RefCell<World>>, id: &str, name: &str, waits: bool| {
        let mut held = world.borrow_mut();
        let template = held.commands[0].clone();
        let root = template.core.root.clone();
        let mut entry = support::titled(&template, id, name, name, &root);
        entry.core.last_run = None;
        entry.core.approval = None;
        entry.core.effective_policy = None;
        entry.core.needs_approval = Some(waits);
        entry.core.review_state = waits.then_some(ReviewState::Proposed);
        let mut show = held.shows[0].clone();
        show.core = entry.core.clone();
        held.commands.push(entry);
        held.shows.push(show);
    };
    let listed = |app: &Core| -> Vec<String> {
        let mut ids: Vec<String> = app
            .state()
            .commands_window
            .clone()
            .unwrap()
            .folders
            .iter()
            .flat_map(|folder| folder.rows.iter().map(|row| row.command_id.clone()))
            .collect();
        ids.sort();
        ids
    };
    let mut app = refreshed(&world);
    let first = world.borrow().commands[0].core.id.clone().unwrap();
    assert!(app.state().decision_window.is_none());

    // Opening the Commands window reads the list as the runtime holds it now.
    add(&world, QUIET, "walk-quiet", false);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let mut expected = vec![first.clone(), QUIET.to_owned()];
    expected.sort();
    assert_eq!(listed(&app), expected);
    assert!(support::waiting(&app).is_empty());

    // The timer's next read finds the file that waits for approval.
    add(&world, ADDED, "walk-scheduled", true);
    app.dispatch(Action::RefreshPending).unwrap();
    expected.push(ADDED.to_owned());
    expected.sort();
    assert_eq!(listed(&app), expected);
    let waiting = support::waiting(&app);
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].words, strings::ITEM_ADDED_TO_FOLDER);
    let menu = app.state().menu.clone().unwrap();
    assert!(menu.icon.needs_you);
    assert!(menu.needs_you_label.is_some());
    let page = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("the decision window opens at the added command");
    assert_eq!(
        page.key,
        overcoil_app::core::DecisionPage::Command {
            command_id: ADDED.to_owned()
        }
    );
    let row = app
        .state()
        .commands_window
        .clone()
        .unwrap()
        .folders
        .iter()
        .flat_map(|folder| folder.rows.clone())
        .find(|row| row.command_id == ADDED)
        .unwrap();
    assert!(row.attention);
    assert!(row.review.is_some());
}

/// A version waiting for approval names the version its tap records, in the attention color, and
/// a file that needs no approval says it runs without one; a command only its file turns off has
/// no Enable.
#[test]
fn a_waiting_version_and_a_file_without_approval_have_their_own_lines() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::NeedsReview);
        let (entry, _) = held.command_mut();
        entry.core.needs_approval = Some(true);
    }
    let generation = world.borrow().commands[0]
        .core
        .approval
        .as_ref()
        .map_or(0, |approval| approval.generation);
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
    assert_eq!(row.line, strings::commands_window_waiting(generation + 1));
    assert!(row.attention);

    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, _) = held.command_mut();
        entry.core.needs_approval = Some(false);
        entry.core.approval = None;
    }
    app.dispatch(Action::Refresh).unwrap();
    let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
    assert_eq!(row.line, strings::COMMANDS_WINDOW_WITHOUT_APPROVAL);

    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.disabled = true;
        entry.core.disabled_at = None;
    }
    app.dispatch(Action::Refresh).unwrap();
    let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
    assert_eq!(row.line, strings::COMMANDS_WINDOW_TURNED_OFF);
    assert!(row.lifecycle.is_none());
}

/// A switch turned on over an approval that covers the file takes Touch ID and writes the
/// buttons line with the assertion; turned off it takes none; for a command no approval covers,
/// turning one on takes none either, and the new version waits for its tap.
#[test]
fn a_switch_turned_on_over_an_approval_takes_touch_id() {
    let world = world();
    approved_automatic(&world);
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let raycast = app.state().commands_window.clone().unwrap().folders[0].rows[0]
        .raycast
        .clone();
    assert!(!raycast.on);
    assert!(raycast.touch_id);
    app.dispatch(raycast.toggle.unwrap()).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::SetButtons(change)) if change.buttons == [Button::Raycast]
    ));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::SetButtons(change), true)) if change.buttons == [Button::Raycast]
    ));
    let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
    assert!(row.raycast.on);
    assert!(!row.raycast.touch_id);

    // Off takes none.
    app.dispatch(row.raycast.toggle.unwrap()).unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::SetButtons(change), false)) if change.buttons.is_empty()
    ));

    // A command no approval covers writes the line with no Touch ID.
    world
        .borrow_mut()
        .set_review_state(ReviewState::NeedsReview);
    app.dispatch(Action::Refresh).unwrap();
    let deck = app.state().commands_window.clone().unwrap().folders[0].rows[0]
        .deck
        .clone();
    assert!(!deck.touch_id);
    let challenges = world.borrow().challenges.len();
    app.dispatch(deck.toggle.unwrap()).unwrap();
    assert_eq!(world.borrow().challenges.len(), challenges);
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::SetButtons(change), false)) if change.buttons == [Button::StreamDeck]
    ));
}

/// Add folder asks for a folder with the panel, and the folder chosen is registered with Touch
/// ID as setup registers one, named after its last component; setup's folder step is untouched.
#[test]
fn add_folder_registers_the_chosen_folder_with_touch_id() {
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    app.dispatch(act(WindowAction::CommandsAddFolder)).unwrap();
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::ChooseFolder { .. }))
    );
    app.dispatch(Action::OnboardingFolderChosen {
        path: "/Users/person/Work/scripts/".to_owned(),
    })
    .unwrap();
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let registered = world.borrow().registrations.clone();
    let (_, root, example) = registered
        .last()
        .cloned()
        .expect("the folder was registered");
    assert_eq!(root.name, "scripts");
    assert_eq!(root.path, "/Users/person/Work/scripts");
    assert!(!example);
}

/// The Commands window groups the commands by their folder, in `root.list`'s order, each header
/// with the folder's name, its path under `~` and how many commands it holds, a folder with none
/// included; an archived command says which folder it came from.
#[test]
fn the_commands_window_groups_commands_by_folder() {
    use overcoil_protocol::ops::{RootEntry, RootState};
    let world = world();
    {
        let mut held = world.borrow_mut();
        let personal = held.roots[0].name.clone();
        held.roots.push(RootEntry {
            root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6e1".to_owned(),
            name: "empty".to_owned(),
            path: "/Volumes/Shared/empty".to_owned(),
            state: RootState::Available,
            registered_at: "2026-10-02T09:00:00.000Z".to_owned(),
            writable: true,
        });
        let template = held.commands[0].clone();
        let mut second = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000c1",
            "second",
            "Second",
            &personal,
        );
        second.core.review_state = Some(ReviewState::Archived);
        second.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
        held.commands.push(second);
    }
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).ok();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(window.subtitle, strings::COMMANDS_WINDOW_SUBTITLE);
    assert_eq!(window.folders.len(), 2);
    let personal = &window.folders[0];
    assert_eq!(personal.name, "personal");
    assert_eq!(personal.path.as_deref(), Some("~/Overcoil"));
    assert_eq!(personal.count, strings::commands_window_folder_count(1));
    assert_eq!(personal.count, "\u{b7} 1 command");
    assert_eq!(
        personal.rows.len(),
        1,
        "the archived command is listed apart"
    );
    let empty = &window.folders[1];
    assert_eq!(empty.path.as_deref(), Some("/Volumes/Shared/empty"));
    assert_eq!(empty.count, "\u{b7} No commands");
    assert!(empty.rows.is_empty());
    assert_eq!(
        strings::commands_window_folder_count(3),
        "\u{b7} 3 commands"
    );
    assert_eq!(
        words_of(&window.archived[0].line),
        format!(
            "{}<time>{}",
            strings::COMMANDS_WINDOW_ARCHIVED_ON,
            strings::commands_window_archived_from("personal")
        )
    );
}

/// A command whose file is gone from a folder Overcoil can read has no row and counts nowhere:
/// neither in its folder's header, the Remove question nor the menu's Commands. An archived
/// command, also `missing`, stays under Archived; a command in a folder Overcoil can't read keeps
/// its row with its line, and so does one `missing` while its folder isn't `available`; and a file
/// that comes back is listed again as it is.
#[test]
fn a_command_whose_file_is_gone_leaves_the_commands_window() {
    use overcoil_protocol::ops::{CatalogueState, RootEntry, RootState};
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.roots[0].state = RootState::Available;
        let personal = held.roots[0].name.clone();
        held.roots.push(RootEntry {
            root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6e2".to_owned(),
            name: "drive".to_owned(),
            path: "/Volumes/Drive/commands".to_owned(),
            state: RootState::Unavailable,
            registered_at: "2026-10-02T09:00:00.000Z".to_owned(),
            writable: true,
        });
        let template = held.commands[0].clone();
        let mut gone = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d1",
            "gone",
            "Gone",
            &personal,
        );
        gone.core.catalogue_state = CatalogueState::Missing;
        let mut archived = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d2",
            "archived",
            "Archived one",
            &personal,
        );
        archived.core.catalogue_state = CatalogueState::Missing;
        archived.core.review_state = Some(ReviewState::Archived);
        archived.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
        let mut offline = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d3",
            "offline",
            "Offline",
            "drive",
        );
        offline.core.catalogue_state = CatalogueState::Unavailable;
        let mut unread = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d4",
            "unread",
            "Unread",
            "drive",
        );
        unread.core.catalogue_state = CatalogueState::Missing;
        held.commands.extend([gone, archived, offline, unread]);
    }
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).ok();
    // The example command and the two in the folder that can't be read.
    let menu = app.state().menu.clone().expect("the menu was read");
    assert_eq!(menu.commands.detail.as_deref(), Some("3"));
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    let titles = |rows: &[overcoil_app::core::CommandRowView]| -> Vec<String> {
        rows.iter().map(|row| row.title.clone()).collect()
    };
    let personal = &window.folders[0];
    assert_eq!(personal.name, "personal");
    assert!(
        !titles(&personal.rows).contains(&"Gone".to_owned()),
        "{:?}",
        titles(&personal.rows)
    );
    assert_eq!(personal.rows.len(), 1);
    assert_eq!(personal.count, strings::commands_window_folder_count(1));
    assert_eq!(window.archived.len(), 1);
    assert_eq!(window.archived[0].title, "Archived one");
    assert_eq!(
        window.archived_label,
        Some(strings::commands_window_archived(1))
    );
    let drive = &window.folders[1];
    assert_eq!(drive.name, "drive");
    assert_eq!(titles(&drive.rows), ["Offline", "Unread"]);
    assert_eq!(drive.count, strings::commands_window_folder_count(2));
    assert_eq!(drive.rows[0].line, strings::folder_offline("drive"));
    assert_eq!(drive.rows[1].line, strings::WORDS_FILE_MISSING);

    // The Remove question counts the rows its folder lists.
    let remove = personal.remove.clone().unwrap();
    app.dispatch(remove.action).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    let question = window.folders[0].removing.clone().unwrap();
    assert_eq!(
        question.message,
        strings::commands_window_remove_message(
            window.folders[0].path.as_deref().unwrap_or_default(),
            1
        )
    );
    app.dispatch(question.cancel.action).unwrap();

    // The file comes back: the command is listed again as it is, and counted.
    world
        .borrow_mut()
        .commands
        .iter_mut()
        .find(|entry| entry.core.name.as_deref() == Some("gone"))
        .unwrap()
        .core
        .catalogue_state = CatalogueState::Valid;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).ok();
    let window = app.state().commands_window.clone().unwrap();
    assert!(titles(&window.folders[0].rows).contains(&"Gone".to_owned()));
    assert_eq!(
        window.folders[0].count,
        strings::commands_window_folder_count(2)
    );
    let menu = app.state().menu.clone().expect("the menu was read");
    assert_eq!(menu.commands.detail.as_deref(), Some("4"));
}

/// The menu's Commands counts exactly the rows under the Commands window's folders: a file that
/// declares no ID has no row, so it isn't counted.
#[test]
fn the_menus_commands_count_is_the_windows_rows() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        let template = held.commands[0].clone();
        let personal = template.core.root.clone();
        let mut no_id = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000e1",
            "no-id",
            "No ID",
            &personal,
        );
        no_id.core.id = None;
        held.commands.push(no_id);
    }
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).ok();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    let rows: usize = window.folders.iter().map(|folder| folder.rows.len()).sum();
    assert_eq!(rows, 1, "a file with no ID has no row");
    let menu = app.state().menu.clone().expect("the menu was read");
    assert_eq!(menu.commands.detail.as_deref(), Some("1"));
}

/// Remove asks once, under its folder's header, how many commands stop; Cancel sends nothing;
/// Remove sends `decision.remove_root` for that folder with no Touch ID, and the folder and its
/// commands leave the window, the folder's files untouched.
#[test]
fn remove_folder_asks_once_and_removes_without_touch_id() {
    use overcoil_protocol::ops::{RootEntry, RootState};
    const WORK: &str = "root_01j8x2z0a2b4c6d8e0f2g4h6w1";
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.roots.push(RootEntry {
            root_id: WORK.to_owned(),
            name: "Work".to_owned(),
            path: "/Users/example/Code/work-commands".to_owned(),
            state: RootState::Available,
            registered_at: "2026-10-02T09:00:00.000Z".to_owned(),
            writable: true,
        });
        let template = held.commands[0].clone();
        held.commands.push(support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000c2",
            "deploy",
            "Deploy",
            "Work",
        ));
    }
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).ok();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(
        window.note.as_deref(),
        Some(
            "Turning on Raycast or Deck for an approved command, enabling, restoring and adding a folder ask for Touch ID."
        )
    );
    assert!(
        window
            .folders
            .iter()
            .all(|folder| folder.removing.is_none())
    );
    let remove = window.folders[1].remove.clone().unwrap();
    assert_eq!(remove.label, strings::COMMANDS_WINDOW_REMOVE_FOLDER);
    assert!(!remove.touch_id);
    app.dispatch(remove.action.clone()).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert!(window.folders[0].removing.is_none());
    let question = window.folders[1].removing.clone().unwrap();
    assert_eq!(
        question.title,
        strings::commands_window_remove_title("Work")
    );
    assert_eq!(
        question.message,
        "Overcoil stops reading ~/Code/work-commands, and its 1 command stops and leaves this \
         list. The folder and its files stay where they are."
    );
    assert_eq!(question.confirm.label, strings::COMMANDS_WINDOW_REMOVE);
    assert!(!question.confirm.touch_id && question.confirm.touch_id_label.is_none());

    // Cancel sends nothing.
    app.dispatch(question.cancel.action).unwrap();
    assert!(
        app.state().commands_window.clone().unwrap().folders[1]
            .removing
            .is_none()
    );
    assert!(world.borrow().decisions.is_empty());

    // Remove sends the folder's removal at once, with no Touch ID.
    app.dispatch(remove.action).unwrap();
    app.dispatch(act(WindowAction::CommandsConfirmRemoveFolder))
        .unwrap();
    assert!(world.borrow().challenges.is_empty());
    assert!(matches!(
        decisions(&world).last(),
        Some((Decision::RemoveRoot(root), false)) if root.root_id == WORK
    ));
    let window = app.state().commands_window.clone().unwrap();
    let names: Vec<_> = window
        .folders
        .iter()
        .map(|folder| folder.name.as_str())
        .collect();
    assert_eq!(names, ["personal"]);
    assert!(
        window.folders[0]
            .rows
            .iter()
            .all(|row| row.title != "Deploy")
    );

    // A folder `root.list` doesn't list asks nothing, and a question that isn't open sends
    // nothing.
    assert_eq!(
        app.dispatch(act(WindowAction::CommandsRemoveFolder {
            root_id: WORK.to_owned(),
        })),
        Err(ActionError::UnknownRoot(WORK.to_owned()))
    );
    assert_eq!(
        app.dispatch(act(WindowAction::CommandsConfirmRemoveFolder)),
        Err(ActionError::NoWindowDecision)
    );
}

/// Show in Finder on a folder's header opens the folder at the full path `root.list` gives,
/// with no Touch ID and nothing decided, and stays on while a decision waits for Touch ID; the
/// header's shortened path and an archived row's "from" carry that full path for their help. A
/// folder `root.list` doesn't list has no Show in Finder and no full path.
#[test]
fn show_in_finder_opens_the_folder_and_the_full_path_is_its_help() {
    const GONE: &str = "Gone";
    let world = world();
    let (personal, root_id, root_path) = {
        let mut held = world.borrow_mut();
        let root = held.roots[0].clone();
        let template = held.commands[0].clone();
        let mut archived = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d1",
            "old",
            "Old",
            &root.name,
        );
        archived.core.review_state = Some(ReviewState::Archived);
        archived.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
        let stray = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d2",
            "stray",
            "Stray",
            GONE,
        );
        let mut stray_archived = support::titled(
            &template,
            "c1a2b3c4-0000-4000-8000-0000000000d3",
            "stray-old",
            "Stray old",
            GONE,
        );
        stray_archived.core.review_state = Some(ReviewState::Archived);
        stray_archived.core.archived_at = Some("2026-11-03T09:00:00.000Z".to_owned());
        held.commands.extend([archived, stray, stray_archived]);
        (root.name, root.root_id, root.path)
    };
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).ok();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let window = app.state().commands_window.clone().unwrap();

    let listed = &window.folders[0];
    assert_eq!(listed.name, personal);
    assert_eq!(listed.full_path.as_deref(), Some(root_path.as_str()));
    assert_ne!(
        listed.path, listed.full_path,
        "the header shortens the path"
    );
    let show = listed
        .show_in_finder
        .clone()
        .expect("a listed folder has Show in Finder");
    assert_eq!(show.label, strings::COMMANDS_WINDOW_SHOW_IN_FINDER);
    assert_eq!(show.label, "Show in Finder");
    assert!(!show.touch_id && show.touch_id_label.is_none() && !show.off);
    assert_eq!(
        show.action,
        act(WindowAction::CommandsShowFolder {
            root_id: root_id.clone()
        })
    );

    // A folder `root.list` doesn't list: no path, no Show in Finder, no Remove.
    let stray = window
        .folders
        .iter()
        .find(|folder| folder.name == GONE)
        .expect("the unlisted folder has its group");
    assert!(stray.path.is_none() && stray.full_path.is_none());
    assert!(stray.show_in_finder.is_none() && stray.remove.is_none());

    // An archived row's help is the full path of the folder it came from, when one is listed.
    let help: Vec<_> = window
        .archived
        .iter()
        .map(|row| (row.title.as_str(), row.full_path.as_deref()))
        .collect();
    assert_eq!(
        help,
        [("Old", Some(root_path.as_str())), ("Stray old", None)]
    );

    // Pressing it opens the folder by its full path, asking for nothing and deciding nothing.
    app.dispatch(show.action.clone()).unwrap();
    assert!(app.state().effects.iter().any(|effect| matches!(
        effect,
        Effect::OpenPath { path } if *path == root_path
    )));
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().decisions.is_empty());

    // While Restore waits for Touch ID, Remove is off and Show in Finder still opens the folder.
    let restore = window.archived[0].restore.action.clone();
    app.dispatch(restore).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert!(matches!(window.stage, ApprovalStage::Authenticating));
    assert!(
        window.folders[0]
            .remove
            .as_ref()
            .is_some_and(|remove| remove.off)
    );
    let show = window.folders[0].show_in_finder.clone().unwrap();
    assert!(!show.off);
    app.dispatch(show.action).unwrap();
    assert!(app.state().effects.iter().any(|effect| matches!(
        effect,
        Effect::OpenPath { path } if *path == root_path
    )));

    // A folder no longer listed opens nothing.
    assert_eq!(
        app.dispatch(act(WindowAction::CommandsShowFolder {
            root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6zz".to_owned(),
        })),
        Err(ActionError::UnknownRoot(
            "root_01j8x2z0a2b4c6d8e0f2g4h6zz".to_owned()
        ))
    );
}

/// A removal the runtime refuses keeps the question, with the runtime's words.
#[test]
fn a_refused_removal_keeps_the_question() {
    let world = world();
    let root_id = world.borrow().roots[0].root_id.clone();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    app.dispatch(act(WindowAction::CommandsRemoveFolder { root_id }))
        .unwrap();
    world.borrow_mut().channel_refusal = Some(support::refusal(
        "not_found",
        "No such folder is registered.",
    ));
    app.dispatch(act(WindowAction::CommandsConfirmRemoveFolder))
        .unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(
        window.refusal.as_deref(),
        Some("No such folder is registered.")
    );
    assert!(window.folders[0].removing.is_some());
}

/// The remove question says the folder's commands as their count reads.
#[test]
fn the_remove_question_counts_the_commands() {
    assert_eq!(
        strings::commands_window_remove_message("~/w", 0),
        "Overcoil stops reading ~/w. The folder and its files stay where they are."
    );
    assert_eq!(
        strings::commands_window_remove_message("~/w", 3),
        "Overcoil stops reading ~/w, and its 3 commands stop and leave this list. The folder \
         and its files stay where they are."
    );
}

/// A result shows the outcome chip, who started the run and how long it took, the routine's
/// summary, its checks and files, and the last lines of output; Copy details copies, and a run
/// that succeeded has no Fix with.
#[test]
fn a_result_shows_what_overcoil_saw_and_what_the_routine_reports() {
    let world = world();
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.window_title, strings::RESULT_WINDOW_TITLE);
    assert_eq!(window.chip, strings::OUTCOME_FINISHED);
    assert_eq!(window.chip_tone, Tone::Success);
    let line = words_of(&window.line);
    assert!(line.contains(strings::WHO_LINE_SCHEDULED), "{line}");
    assert!(line.contains("took "), "{line}");
    // Its few lines of output start open.
    let output = window.output.as_ref().unwrap();
    assert_eq!(output.size, "1 line");
    assert!(!output.folded);
    assert!(window.fix_with.is_none());
    app.dispatch(window.copy_details.action).unwrap();
    assert!(app.state().effects.iter().any(
        |effect| matches!(effect, Effect::CopyText { text, .. } if text.contains(&window.title))
    ));
    app.dispatch(act(WindowAction::CloseResult)).unwrap();
    assert!(app.state().result_window.is_none());
}

/// The outcome pair shows only when what the routine reports differs from what Overcoil saw: a
/// run that finished whose routine reports its task incomplete or failed, one that failed whose
/// routine reports it done, or a report Overcoil couldn't read. With no report, or one that
/// agrees, the chip and the routine's summary say it, and the pair never reads "No report"; the
/// two facts stay apart either way.
#[test]
fn the_outcome_pair_shows_only_when_the_report_differs() {
    use serde_json::json;
    let report = |status: &str| {
        Some(json!({"overcoil_result": 1, "status": status, "summary": "The routine's words."}))
    };
    let cases = [
        // Agree.
        (RunState::Succeeded, 0, report("complete"), None),
        (RunState::Failed, 1, report("failed"), None),
        // No report.
        (RunState::Succeeded, 0, None, None),
        (RunState::Failed, 1, None, None),
        // Differ.
        (
            RunState::Succeeded,
            0,
            report("incomplete"),
            Some(strings::TASK_CARD_INCOMPLETE),
        ),
        (
            RunState::Succeeded,
            0,
            report("failed"),
            Some(strings::TASK_CARD_FAILED),
        ),
        (
            RunState::Failed,
            1,
            report("complete"),
            Some(strings::TASK_CARD_DONE),
        ),
    ];
    for (state, exit_code, report, reports) in cases {
        let world = world();
        let reported = report.is_some();
        end_run(
            &world,
            &Ending {
                state,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 14,
                exit_code,
                report,
                lines: &[("stdout", "done")],
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = refreshed(&world);
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        let window = app.state().result_window.clone().unwrap();
        let case = format!("{state:?} with {reports:?}");
        assert_eq!(window.summary.is_some(), reported, "{case}");
        match reports {
            Some(words) => {
                let pair = window.outcome.expect("the pair shows");
                assert_eq!(pair.reports.unwrap().outcome, words, "{case}");
                assert_ne!(pair.saw, words, "{case}");
            }
            None => assert_eq!(window.outcome, None, "{case}"),
        }
    }

    // A report Overcoil couldn't read says so beside what Overcoil saw.
    let world = world();
    end_run(
        &world,
        &Ending {
            state: RunState::Succeeded,
            started_at: "2026-09-15T07:00:00.000Z",
            seconds: 14,
            exit_code: 0,
            report: None,
            lines: &[],
        },
    );
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    if let Some(result) = world.borrow_mut().results.get_mut(&run_id) {
        result.task_outcome =
            serde_json::from_value(json!({"status": null, "result_file": "invalid"})).unwrap();
    }
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult { run_id }))
        .unwrap();
    let pair = app.state().result_window.clone().unwrap().outcome.unwrap();
    assert_eq!(pair.reports.unwrap().outcome, strings::TASK_CARD_UNREADABLE);
}

/// A run that succeeded shows 1 to 5 lines of output open, and folds none or 6 or more behind a
/// press; a run that failed never folds its output. Output of 1 to 5 lines shows every line with
/// no "Show the whole log"; longer output shows its last 3 lines and the button. Its header reads
/// "Last lines of output" only while lines are left out, and "Output" once every line shows.
#[test]
fn a_succeeded_runs_short_output_starts_open() {
    let written: Vec<(&str, &str)> = vec![("stdout", "a line"); 6];
    let cases = [
        (RunState::Succeeded, 0, true),
        (RunState::Succeeded, 1, false),
        (RunState::Succeeded, 5, false),
        (RunState::Succeeded, 6, true),
        (RunState::Failed, 0, false),
        (RunState::Failed, 1, false),
        (RunState::Failed, 5, false),
        (RunState::Failed, 6, false),
    ];
    for (state, count, folded) in cases {
        let world = world();
        end_run(
            &world,
            &Ending {
                state,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 14,
                exit_code: i64::from(state != RunState::Succeeded),
                report: None,
                lines: &written[..count],
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = refreshed(&world);
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        let output = app
            .state()
            .result_window
            .clone()
            .unwrap()
            .output
            .expect("a run that started shows its output");
        let case = format!("{state:?} with {count} lines");
        assert_eq!(output.folded, folded, "{case}");
        assert_eq!(output.size, strings::result_lines(count as u64));
        let (shown, whole) = if count <= 5 {
            (count, false)
        } else {
            (3, true)
        };
        assert_eq!(output.lines.len(), shown, "{case}");
        assert_eq!(output.whole.is_some(), whole, "{case}");
        // "Last lines of output" only while lines are left out; every line shown is the output.
        let label = if state == RunState::Failed && whole {
            strings::RESULT_LAST_LINES
        } else {
            strings::RESULT_OUTPUT
        };
        assert_eq!(output.label, label, "{case}");
    }
}

/// Run again carries the Touch ID mark only when the command asks on every run.
#[test]
fn run_again_carries_the_mark_only_when_the_command_asks() {
    let world = world();
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    let again = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .run_again
        .unwrap();
    assert!(again.touch_id);
    assert_eq!(
        again.touch_id_label.as_deref(),
        Some(strings::ASKS_FOR_TOUCH_ID)
    );

    approved_automatic(&world);
    app.dispatch(Action::Refresh).unwrap();
    let again = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .run_again
        .unwrap();
    assert!(!again.touch_id);
    assert_eq!(again.touch_id_label, None);
}

/// A run that failed offers Fix with: the default target from the settings file's `agent`, the
/// terminal targets and the apps found in the menu with the default marked, and "Fix with"
/// while the file says to ask each time. Its note is the person's.
#[test]
fn a_failed_run_offers_fix_with_its_default_target() {
    let world = world();
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(&run_id).unwrap();
        run.state = RunState::Failed;
        held.runtime.settings.agent.agent = Some(overcoil_protocol::ops::AgentName::ClaudeCode);
        held.runtime.settings.agent.terminal = overcoil_protocol::ops::AgentTerminal::Iterm;
    }
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    app.dispatch(Action::FixTargetsFound {
        targets: vec![
            overcoil_app::core::FixTarget {
                host: overcoil_app::core::AgentHost::ClaudeCode,
                open_in: overcoil_app::core::OpenIn::Terminal,
            },
            overcoil_app::core::FixTarget {
                host: overcoil_app::core::AgentHost::ClaudeCode,
                open_in: overcoil_app::core::OpenIn::App,
            },
        ],
        terminal: None,
    })
    .unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.chip, strings::OUTCOME_FAILED);
    // The example's few lines all show, so they are the output, not its last lines.
    assert_eq!(
        window.output.as_ref().unwrap().label,
        strings::RESULT_OUTPUT
    );
    let fix = window.fix_with.unwrap();
    assert_eq!(fix.text, strings::FIX_WITH_BOX);
    assert_eq!(fix.main_label, strings::fix_with_agent("Claude Code"));
    assert!(!fix.main_opens_menu);
    assert_eq!(
        fix.main_help,
        Some(strings::fix_with_terminal_help("iTerm", "Claude Code"))
    );
    assert_eq!(fix.terminals[0].label, "Claude Code in iTerm");
    assert!(fix.terminals[0].default);
    assert!(fix.apps.iter().all(|app| !app.default));
    app.dispatch(act(WindowAction::EditFixNote {
        text: "the header changed".to_owned(),
    }))
    .unwrap();
    assert_eq!(
        app.state()
            .result_window
            .clone()
            .unwrap()
            .fix_with
            .unwrap()
            .note,
        "the header changed"
    );

    world
        .borrow_mut()
        .runtime
        .settings
        .fix_failed_runs
        .ask_each_time = true;
    app.dispatch(Action::Refresh).unwrap();
    let fix = app.state().result_window.clone().unwrap().fix_with.unwrap();
    assert_eq!(fix.main_label, strings::FIX_WITH_ASK);
    assert!(fix.main_opens_menu);
    assert!(fix.terminals.iter().all(|target| !target.default));
}

/// Every string the windows show sets its apostrophes curly.
#[test]
fn the_windows_words_set_their_apostrophes_curly() {
    for text in [strings::FIX_WITH_BOX, strings::FIX_WITH_BOX_APPROVAL] {
        assert_eq!(overcoil_fixtures::words::straight_apostrophe(text), None);
    }
}

/// A Recent row's words for why a run didn't start are the design's, for every refusal its table
/// names, each a code the error registry holds; a refusal it doesn't name adds none.
#[test]
fn why_a_run_didnt_start_reads_in_the_designs_words() {
    use overcoil_app::core::labels::refusal_words;
    let text = overcoil_fixtures::spec_text("design/core-screens.md").unwrap();
    let section = text
        .split("\n### Why a run didn't start\n")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .unwrap();
    let registry = overcoil_fixtures::spec_json("protocol/errors.json").unwrap();
    let registered = |code: &str| {
        registry["codes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["code"] == code)
    };
    let mut listed = 0;
    for row in section.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let named: Vec<&str> = cells[1].split('`').skip(1).step_by(2).collect();
        let words = cells[2].trim_matches('"');
        let (codes, reason): (Vec<&str>, Option<&str>) = if cells[1].contains("with reason") {
            (vec![named[0]], Some(named[1]))
        } else {
            (named, None)
        };
        for code in codes {
            assert!(registered(code), "{code} is a registered code");
            let reason = reason.or(Some("never_approved"));
            assert_eq!(refusal_words(code, reason), Some(words), "{code}");
            listed += 1;
        }
    }
    assert!(listed >= 16, "{listed}");
    assert_eq!(refusal_words("capability_denied", None), None);
}

#[cfg(test)]
mod flow_results {
    use super::*;
    use overcoil_protocol::envelope::ProtocolError;
    use overcoil_protocol::ops::{
        ResultFileState, ResultGetResult, Run, StepLane, StepRow, StepSettled, TaskOutcome,
        TaskStatus,
    };
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The step runs the flow's tests name.
    pub const NOTIFY_RUN: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6p1";
    pub const SCAN_RUN: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6p2";
    pub const ITEM_RUN: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6p3";

    /// A flow result in `state` with `summary` and `links`, its result step `pick`, and how each
    /// of `steps` settled.
    pub fn flow_result(state: &str, summary: &str, links: Value, steps: Value) -> Value {
        json!({
            "overcoil_flow_result": 1,
            "state": state,
            "continued_past_failure": false,
            "result_step": "pick",
            "task_status": if state == "succeeded" { "complete" } else { "failed" },
            "summary": summary,
            "links": links,
            "outputs": null,
            "steps": steps,
        })
    }

    /// One settlement of a flow result's `steps`.
    pub fn settlement(settled: &str, failed: bool, run_state: Option<&str>) -> Value {
        json!({
            "settled": settled, "failed": failed, "run_state": run_state,
            "task_status": null, "inputs": null, "items": null,
        })
    }

    /// A settled step row of `step` that ran `run_id`, which ended in `state`.
    pub fn ran(step: &str, run_id: &str, state: RunState) -> StepRow {
        StepRow {
            settled: Some(StepSettled::Ran),
            failed: Some(state != RunState::Succeeded),
            run_id: Some(run_id.to_owned()),
            run_state: Some(state),
            ..support::flow_runs::row(step, StepLane::Settled)
        }
    }

    /// A step run `run_id` of the flow's run, a run of the example command, in `state`.
    pub fn step_run(world: &Rc<RefCell<World>>, run_id: &str, state: RunState) -> Run {
        let held = world.borrow();
        let mut run = held.runs.values().next().unwrap().clone();
        run.run_id = run_id.to_owned();
        run.state = state;
        run
    }

    /// `run`'s result, its process having exited with `exit_code` and its routine having
    /// reported `report`.
    pub fn step_result(run: &Run, exit_code: i64, report: Option<Value>) -> ResultGetResult {
        serde_json::from_value(json!({
            "run_id": run.run_id,
            "state": run.state,
            "process_outcome": {
                "exit_code": exit_code, "signal": null, "spawn_error": null, "duration_ms": 2056,
                "stdout": {"captured_bytes": 0, "total_bytes": 0, "truncated": false},
                "stderr": {"captured_bytes": 0, "total_bytes": 0, "truncated": false},
            },
            "task_outcome": {
                "status": report.as_ref().map(|report| report["status"].clone()),
                "result_file": if report.is_some() { "valid" } else { "missing" },
            },
            "result": report,
            "result_diagnostics": [],
        }))
        .unwrap()
    }

    /// The flow's run `FLOW_RUN` ended in `state` with `result` its flow result, `rows` its
    /// step rows and `children` its step runs, with their results, as the runtime serves them.
    pub fn ended_flow(
        world: &Rc<RefCell<World>>,
        state: RunState,
        result: Option<Value>,
        rows: Vec<StepRow>,
        children: Vec<(Run, Option<ResultGetResult>)>,
    ) {
        let mut held = world.borrow_mut();
        let task_outcome = TaskOutcome {
            outputs_accepted: None,
            status: Some(if state == RunState::Succeeded {
                TaskStatus::Complete
            } else {
                TaskStatus::Failed
            }),
            result_file: ResultFileState::Composed,
        };
        let mut flow = flow_run(FLOW_RUN, state);
        flow.process_outcome = None;
        flow.task_outcome = Some(task_outcome.clone());
        let entry = held.run_entry(FLOW_RUN, state, "A run.");
        held.history.insert(0, entry);
        held.step_rows.insert(FLOW_RUN.to_owned(), rows);
        held.runs.insert(FLOW_RUN.to_owned(), flow);
        for (child, read) in children {
            if let Some(read) = read {
                held.results.insert(child.run_id.clone(), read);
            }
            held.runs.insert(child.run_id.clone(), child);
        }
        held.results.insert(
            FLOW_RUN.to_owned(),
            ResultGetResult {
                run_id: FLOW_RUN.to_owned(),
                state,
                process_outcome: None,
                task_outcome: Some(task_outcome),
                result: None,
                result_diagnostics: Vec::new(),
                flow_result: Some(result.and_then(|result| result.as_object().cloned())),
            },
        );
    }

    /// The flow run's result window, opened, and what its Copy details copies.
    pub fn opened(world: &Rc<RefCell<World>>) -> (overcoil_app::core::ResultWindowView, String) {
        let (_, window, copied) = opened_in(world);
        (window, copied)
    }

    /// The same, with the core that opened it.
    pub fn opened_in(
        world: &Rc<RefCell<World>>,
    ) -> (Core, overcoil_app::core::ResultWindowView, String) {
        let mut app = refreshed(world);
        app.dispatch(act(WindowAction::OpenResult {
            run_id: FLOW_RUN.to_owned(),
        }))
        .unwrap();
        let window = app.state().result_window.clone().unwrap();
        app.dispatch(window.copy_details.action.clone()).unwrap();
        let copied = app
            .state()
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::CopyText {
                    text,
                    request: Some(_),
                } => Some(text.clone()),
                _ => None,
            })
            .expect("Copy details copies");
        (app, window, copied)
    }

    /// The refusal the runtime records for a step run that names a protected folder.
    pub fn no_full_disk_access() -> ProtocolError {
        ProtocolError {
            code: "full_disk_access_missing".to_owned(),
            message: "cleanup-survey names a path in the protected location documents, which \
                      Overcoil reaches only with Full Disk Access, and Overcoil doesn\u{2019}t \
                      have Full Disk Access."
                .to_owned(),
            field: None,
            spans: Vec::new(),
            diagnostics: Vec::new(),
            retryable: false,
            next_step: None,
            details: serde_json::Map::new(),
        }
    }
}

/// A flow's run writes no result file, so its report is the flow result the engine composed
/// (`spec/results/flows.md`): its result window shows that summary under the title and its links
/// as a command's report shows its own, with no checks, no files the flow result doesn't hold
/// and no output panel, since a flow starts no process of its own. Copy details carries the
/// summary in place of output.
#[test]
fn a_flows_result_shows_its_flow_results_summary_and_links() {
    use flow_results::*;
    use serde_json::json;
    let world = world();
    let pick = step_run(&world, NOTIFY_RUN, RunState::Succeeded);
    ended_flow(
        &world,
        RunState::Succeeded,
        Some(flow_result(
            "succeeded",
            "8 issues picked.",
            json!([{"label": "Triage board", "url": "https://tracker.example.com/board/7"}]),
            json!({"pick": settlement("ran", false, Some("succeeded"))}),
        )),
        vec![ran("pick", NOTIFY_RUN, RunState::Succeeded)],
        vec![(pick, None)],
    );
    let (window, copied) = opened(&world);
    assert_eq!(window.summary.as_deref(), Some("8 issues picked."));
    let links: Vec<(String, String, String)> = window
        .links
        .iter()
        .map(|link| (link.label.clone(), link.host.clone(), link.url.clone()))
        .collect();
    assert_eq!(
        links,
        [(
            strings::quoted("Triage board"),
            "tracker.example.com".to_owned(),
            "https://tracker.example.com/board/7".to_owned(),
        )]
    );
    assert!(window.checks.is_empty());
    assert_eq!(window.checks_title, None);
    assert!(window.files.is_empty());
    // The composed task outcome agrees with what Overcoil saw, so no outcome pair shows.
    assert!(window.outcome.is_none());
    assert_eq!(window.output, None, "a flow has no output of its own");
    assert_eq!(window.failed_step, None, "no step failed");
    assert!(copied.contains("8 issues picked."), "{copied}");
    assert!(!copied.contains(strings::RESULT_NO_OUTPUT), "{copied}");

    // A missing flow result contributes neither a summary nor links.
    world
        .borrow_mut()
        .results
        .get_mut(FLOW_RUN)
        .unwrap()
        .flow_result = Some(None);
    let (window, _) = opened(&world);
    assert_eq!(window.summary, None);
    assert!(window.links.is_empty());
}

/// A flow that failed because a step's routine reported its task failed names that step and
/// says why in its routine's words, below the flow's summary and in Copy details, however many
/// steps before it succeeded.
#[test]
fn a_failed_flow_names_its_failed_step_and_its_routines_summary() {
    use flow_results::*;
    use serde_json::json;
    let world = world();
    let before = step_run(&world, ITEM_RUN, RunState::Succeeded);
    let notify = step_run(&world, NOTIFY_RUN, RunState::Failed);
    let said = "The channel could not be reached. Check the connection.";
    let notified = step_result(
        &notify,
        1,
        Some(json!({
            "overcoil_result": 1, "status": "failed", "summary": said,
            "checks": [], "deliverables": [], "findings": null,
        })),
    );
    ended_flow(
        &world,
        RunState::Failed,
        Some(flow_result(
            "failed",
            "8 issues picked.",
            json!([]),
            json!({
                "pick": settlement("ran", false, Some("succeeded")),
                "notify": settlement("ran", true, Some("failed")),
            }),
        )),
        vec![
            ran("pick", ITEM_RUN, RunState::Succeeded),
            ran("notify", NOTIFY_RUN, RunState::Failed),
        ],
        vec![(before, None), (notify, Some(notified))],
    );
    let (app, window, copied) = opened_in(&world);
    assert_eq!(window.summary.as_deref(), Some("8 issues picked."));
    let failed = format!("Step {} failed: {said}", strings::quoted("notify"));
    assert_eq!(window.failed_step.as_deref(), Some(failed.as_str()));
    assert_eq!(window.output, None);
    assert!(window.fix_with.is_some(), "a failed flow offers Fix with");
    assert!(copied.contains(&window.title), "{copied}");
    assert!(copied.contains("8 issues picked."), "{copied}");
    assert!(copied.contains(&failed), "{copied}");
    support::record_screen("engine-result-flow-failed", &app);
}

/// A step whose run was refused at its own boundary never started: the flow's result says which
/// and quotes the runtime's refusal, as a run that didn't start says it, in the window and in
/// Copy details, with no summary when its steps reported none.
#[test]
fn a_flow_whose_step_was_refused_says_it_didnt_start_and_why() {
    use flow_results::*;
    use overcoil_protocol::ops::StepRow;
    use serde_json::json;
    let world = world();
    let mut scan = step_run(&world, SCAN_RUN, RunState::Rejected);
    scan.started_at = None;
    scan.process_outcome = None;
    scan.rejection = Some(no_full_disk_access());
    ended_flow(
        &world,
        RunState::Failed,
        Some(flow_result(
            "failed",
            "",
            json!([]),
            json!({
                "scan": settlement("ran", true, Some("rejected")),
                "caches": settlement("skipped", false, None),
            }),
        )),
        vec![
            ran("scan", SCAN_RUN, RunState::Rejected),
            StepRow {
                settled: Some(overcoil_protocol::ops::StepSettled::Skipped),
                reason: Some("stopped_by_failure".to_owned()),
                failed: Some(false),
                ..support::flow_runs::row("caches", overcoil_protocol::ops::StepLane::Settled)
            },
        ],
        vec![(scan, None)],
    );
    let (window, copied) = opened(&world);
    assert_eq!(window.summary, None);
    let failed = format!(
        "Step {} didn\u{2019}t start: {}",
        strings::quoted("scan"),
        no_full_disk_access().message
    );
    assert_eq!(window.failed_step.as_deref(), Some(failed.as_str()));
    assert_eq!(window.output, None);
    assert_eq!(window.didnt_start, None, "the flow's own run started");
    assert!(copied.contains(&failed), "{copied}");
}

/// A fan-out's item whose process failed with no report names the step, the item and how its
/// process ended; the fan-out's own row, which holds the item, is passed over for it.
#[test]
fn a_flow_whose_item_failed_names_the_item_and_its_exit() {
    use flow_results::*;
    use overcoil_protocol::ops::{StepLane, StepRow};
    use serde_json::json;
    let world = world();
    let mut item = step_run(&world, ITEM_RUN, RunState::Failed);
    let read = step_result(&item, 1, None);
    item.process_outcome = read.process_outcome.clone();
    ended_flow(
        &world,
        RunState::Failed,
        Some(flow_result(
            "failed",
            "",
            json!([]),
            json!({"langfuse": settlement("ran", true, None)}),
        )),
        vec![
            StepRow {
                fans_out: true,
                failed: Some(true),
                settled: Some(overcoil_protocol::ops::StepSettled::Ran),
                ..support::flow_runs::row("langfuse", StepLane::Settled)
            },
            StepRow {
                items: vec![2],
                item_label: Some("item-value".to_owned()),
                ..ran("langfuse", ITEM_RUN, RunState::Failed)
            },
        ],
        vec![(item, Some(read))],
    );
    let (window, copied) = opened(&world);
    let exit = window.failed_step.unwrap();
    assert!(copied.contains(&exit));
    assert!(!copied.contains("item-value"));
    assert!(
        exit.starts_with(&format!(
            "Step {} failed on item 3: Exit code 1",
            strings::quoted("langfuse")
        )),
        "{exit}"
    );
}

/// When retention or visibility leaves only the row, state what it proves. No input value,
/// unredacted payload or inferred exit code is needed to explain these failures.
#[test]
fn a_failed_flow_keeps_the_step_when_the_child_is_unavailable() {
    use flow_results::*;
    use overcoil_protocol::ops::{StepRow, TaskStatus};
    for (state, detail) in [
        (RunState::Rejected, "didn\u{2019}t start."),
        (RunState::TimedOut, "failed: the run timed out."),
        (RunState::Cancelled, "failed: the run was cancelled."),
        (
            RunState::InterruptedUnknown,
            "failed: the run was interrupted and its outcome is unknown.",
        ),
        (RunState::Succeeded, "failed: the task failed."),
        (RunState::Failed, "failed."),
    ] {
        let world = world();
        let row = StepRow {
            failed: Some(true),
            task_status: (state == RunState::Succeeded).then_some(TaskStatus::Failed),
            ..ran("publish", SCAN_RUN, state)
        };
        ended_flow(&world, RunState::Failed, None, vec![row], vec![]);
        let (window, copied) = opened(&world);
        let line = format!("Step {} {detail}", strings::quoted("publish"));
        assert_eq!(window.failed_step.as_deref(), Some(line.as_str()));
        assert!(copied.contains(&line));
        assert_eq!(window.output, None);
    }
}

#[test]
fn a_failed_flow_names_a_refusal_before_any_child_run() {
    use flow_results::*;
    use overcoil_protocol::ops::{StepLane, StepRow, StepSettled};
    for (why, words) in [
        ("invalid_binding", "the command rejected an input value."),
        (
            "too_many_items",
            "the list exceeded the step\u{2019}s item limit.",
        ),
    ] {
        let world = world();
        let row = StepRow {
            fans_out: why == "too_many_items",
            failed: Some(true),
            reason: Some(why.to_owned()),
            settled: Some(StepSettled::Refused),
            ..support::flow_runs::row("prepare", StepLane::Settled)
        };
        ended_flow(
            &world,
            RunState::Failed,
            None,
            vec![row, ran("later", ITEM_RUN, RunState::Failed)],
            vec![],
        );
        let (window, copied) = opened(&world);
        let expected = format!(
            "Step {} didn\u{2019}t start: {words}",
            strings::quoted("prepare")
        );
        assert_eq!(window.failed_step.as_deref(), Some(expected.as_str()));
        assert!(copied.contains(&expected));
    }
}

#[test]
fn a_failed_flow_does_not_explain_a_failed_task_by_an_accepted_exit() {
    use flow_results::*;
    use overcoil_protocol::ops::{StepRow, TaskStatus};
    let world = world();
    let mut child = step_run(&world, ITEM_RUN, RunState::Succeeded);
    let mut read = step_result(&child, 0, None);
    read.task_outcome.as_mut().unwrap().outputs_accepted = Some(false);
    read.task_outcome.as_mut().unwrap().status = Some(TaskStatus::Failed);
    child.process_outcome = read.process_outcome.clone();
    let row = StepRow {
        failed: Some(true),
        task_status: Some(TaskStatus::Failed),
        ..ran("create", ITEM_RUN, RunState::Succeeded)
    };
    ended_flow(
        &world,
        RunState::Failed,
        None,
        vec![row],
        vec![(child, Some(read))],
    );
    let (window, copied) = opened(&world);
    assert!(
        window
            .failed_step
            .as_deref()
            .unwrap()
            .contains("required outputs were unavailable")
    );
    assert!(copied.contains("required outputs were unavailable"));
    assert!(!copied.contains("Exit code"));
}

#[test]
fn a_failed_flow_explains_a_spawn_failure_and_a_retained_result() {
    use flow_results::*;
    let world = world();
    let mut child = step_run(&world, ITEM_RUN, RunState::Failed);
    let read = step_result(&child, 12, None);
    child.process_outcome = read.process_outcome.clone();
    let process = child.process_outcome.as_mut().unwrap();
    process.exit_code = None;
    process.spawn_error = Some("Executable unavailable".to_owned());
    ended_flow(
        &world,
        RunState::Failed,
        None,
        vec![ran("fetch", ITEM_RUN, RunState::Failed)],
        vec![(child, None)],
    );
    let (window, copied) = opened(&world);
    let expected = format!(
        "Step {} didn\u{2019}t start: Executable unavailable",
        strings::quoted("fetch")
    );
    assert_eq!(window.failed_step.as_deref(), Some(expected.as_str()));
    assert!(copied.contains(&expected));
    world.borrow_mut().runs.remove(ITEM_RUN);
    world.borrow_mut().results.insert(ITEM_RUN.to_owned(), read);
    let (window, copied) = opened(&world);
    assert!(window.failed_step.unwrap().contains("Exit code 12"));
    assert!(copied.contains("Exit code 12"));
}

#[test]
fn a_failed_flow_reads_only_the_subflows_reported_summary() {
    use flow_results::*;
    use overcoil_protocol::ops::{StepKind, StepLane, StepRow, StepSettled};
    use serde_json::json;
    let world = world();
    let mut child = flow_run(SCAN_RUN, RunState::Failed);
    child.process_outcome = None;
    let mut report = flow_result(
        "failed",
        "The server rejected [redacted].",
        json!([]),
        json!({}),
    );
    report["outputs"] = json!({"other":"output-value"});
    let mut read = step_result(&child, 1, None);
    read.process_outcome = None;
    read.flow_result = Some(report.as_object().cloned());
    let scope = StepRow {
        kind: StepKind::Scope,
        failed: Some(true),
        settled: Some(StepSettled::Ran),
        ..support::flow_runs::row("group", StepLane::Settled)
    };
    ended_flow(
        &world,
        RunState::Failed,
        None,
        vec![scope.clone(), ran("scan", SCAN_RUN, RunState::Failed)],
        vec![(child, Some(read))],
    );
    let (window, copied) = opened(&world);
    let expected = format!(
        "Step {} failed: The server rejected [redacted].",
        strings::quoted("scan")
    );
    assert_eq!(window.failed_step.as_deref(), Some(expected.as_str()));
    assert!(copied.contains(&expected));
    assert!(!copied.contains("output-value"));
    world
        .borrow_mut()
        .step_rows
        .insert(FLOW_RUN.to_owned(), vec![scope]);
    let (window, copied) = opened(&world);
    let expected = format!("Step {} failed.", strings::quoted("group"));
    assert_eq!(window.failed_step.as_deref(), Some(expected.as_str()));
    assert!(copied.contains(&expected));
}

#[test]
fn a_flow_whose_run_is_in_progress_has_no_output_or_terminal_reason() {
    use flow_results::*;
    let world = world();
    ended_flow(
        &world,
        RunState::Running,
        None,
        vec![ran("early", SCAN_RUN, RunState::Failed)],
        vec![],
    );
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult {
        run_id: FLOW_RUN.to_owned(),
    }))
    .unwrap();
    let window = app.state().result_window.as_ref().unwrap();
    assert!(window.running);
    assert_eq!(window.output, None);
    assert_eq!(window.failed_step, None);
    assert_eq!(window.summary, None);
}

/// A command's run shows the summary and links of its own result file, with no flow result
/// beside it, as before a flow's report was read.
#[test]
fn a_commands_result_shows_its_own_reports_summary_and_links() {
    use serde_json::json;
    let world = world();
    end_run(
        &world,
        &Ending {
            state: RunState::Succeeded,
            started_at: "2026-09-15T07:00:00.000Z",
            seconds: 14,
            exit_code: 0,
            report: Some(json!({
                "overcoil_result": 2,
                "status": "complete",
                "summary": "Opened a pull request.",
                "deliverables": [],
                "checks": [{"name": "tests", "ok": true}],
                "findings": null,
                "links": [
                    {"label": "Pull request 4821", "url": "https://code.example.com/pull/4821"},
                ],
            })),
            lines: &[("stdout", "done")],
        },
    );
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    assert_eq!(world.borrow().results[&run_id].flow_result, None);
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult { run_id }))
        .unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.summary.as_deref(), Some("Opened a pull request."));
    assert_eq!(window.checks.len(), 1);
    let urls: Vec<&str> = window.links.iter().map(|link| link.url.as_str()).collect();
    assert_eq!(urls, ["https://code.example.com/pull/4821"]);
    assert_eq!(window.output.as_ref().unwrap().size, "1 line");
    assert_eq!(window.failed_step, None);
    app.dispatch(window.copy_details.action.clone()).unwrap();
    assert!(app.state().effects.iter().any(|effect| matches!(
        effect,
        Effect::CopyText { text, request: Some(_) } if text.contains("done") && !text.contains("Opened a pull request.")
    )), "a command's Copy details carries its output, as before");
}

/// A summary that is empty or only white space is no summary: the result window shows no summary
/// line, and Recent says when the run ended and who started it with no dangling separator.
#[test]
fn an_empty_summary_is_no_summary() {
    use serde_json::json;
    for summary in ["", "  \n\t "] {
        let world = world();
        end_run(
            &world,
            &Ending {
                state: RunState::Succeeded,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 14,
                exit_code: 0,
                report: Some(
                    json!({"overcoil_result": 1, "status": "complete", "summary": summary}),
                ),
                lines: &[("stdout", "done")],
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = refreshed(&world);
        let row = app.state().menu.clone().unwrap().recent[0].clone();
        assert_eq!(
            words_of(&row.line),
            format!(
                "<time>{}{}",
                strings::SOURCE_SEPARATOR,
                strings::WHO_LINE_SCHEDULED
            ),
            "{summary:?}"
        );
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        let window = app.state().result_window.clone().unwrap();
        assert_eq!(window.summary, None, "{summary:?}");
    }
}

/// Recent leaves the routine's summary to the result: a run that succeeded and reported a long
/// summary has a Recent line of when it ended and who started it, and its result window shows the
/// whole summary.
#[test]
fn recent_leaves_the_summary_to_the_result() {
    use serde_json::json;
    let summary = "Removed 38 scratchpads, 12 stale worktrees and 4 old release packages, freeing \
                   41 GB, and skipped the Go build cache while the disk janitor ran";
    let world = world();
    end_run(
        &world,
        &Ending {
            state: RunState::Succeeded,
            started_at: "2026-09-15T07:00:00.000Z",
            seconds: 14,
            exit_code: 0,
            report: Some(json!({"overcoil_result": 1, "status": "complete", "summary": summary})),
            lines: &[("stdout", "done")],
        },
    );
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    let mut app = refreshed(&world);
    let row = app.state().menu.clone().unwrap().recent[0].clone();
    assert_eq!(row.tone, Tone::Success);
    assert_eq!(
        words_of(&row.line),
        format!(
            "<time>{}{}",
            strings::SOURCE_SEPARATOR,
            strings::WHO_LINE_SCHEDULED
        )
    );
    app.dispatch(act(WindowAction::OpenResult { run_id }))
        .unwrap();
    let window = app.state().result_window.clone().unwrap();
    assert_eq!(window.summary.as_deref(), Some(summary));
}

/// A deliverable's Open opens the file the runtime resolved: a relative path inside the run's
/// artifact directory under the support directory, normalized as `result-file.md` resolves it,
/// and an absolute path as it is. One the runtime refused, or a relative path that leaves the
/// artifact directory, has no card, since nothing may be opened for it.
#[test]
fn a_deliverable_opens_the_file_the_runtime_resolved() {
    use overcoil_protocol::envelope::{Diagnostic, DiagnosticSeverity};
    use serde_json::json;
    let world = world();
    end_run(
        &world,
        &Ending {
            state: RunState::Succeeded,
            started_at: "2026-09-15T07:00:00.000Z",
            seconds: 14,
            exit_code: 0,
            report: Some(json!({
                "overcoil_result": 1,
                "status": "complete",
                "summary": "Wrote the report.",
                "deliverables": [
                    {"path": "report.md", "label": "Report"},
                    {"path": "./days//../days/2026-09-15.md", "label": "Day"},
                    {"path": "../elsewhere.md", "label": "Outside"},
                    {"path": "/Users/someone/Feedback/2026-09-15.md", "label": "Feedback"},
                    {"path": "/Applications/Something.app", "label": "Refused"}
                ]
            })),
            lines: &[("stdout", "done")],
        },
    );
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    world
        .borrow_mut()
        .results
        .get_mut(&run_id)
        .unwrap()
        .result_diagnostics = vec![Diagnostic {
        code: "deliverable_outside_run".to_owned(),
        severity: DiagnosticSeverity::Error,
        message: "The deliverable lies outside the run.".to_owned(),
        field: Some("/deliverables/4/path".to_owned()),
        spans: Vec::new(),
    }];
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    let window = app.state().result_window.clone().unwrap();
    let artifacts = format!("/tmp/overcoil-fixture-support/runs/{run_id}/artifacts");
    let files: Vec<(&str, Effect)> = window
        .files
        .iter()
        .map(|file| (file.name.as_str(), file.open.clone()))
        .collect();
    assert_eq!(
        files,
        [
            (
                "report.md",
                Effect::OpenPath {
                    path: format!("{artifacts}/report.md")
                }
            ),
            (
                "2026-09-15.md",
                Effect::OpenPath {
                    path: format!("{artifacts}/days/2026-09-15.md")
                }
            ),
            (
                "2026-09-15.md",
                Effect::OpenPath {
                    path: "/Users/someone/Feedback/2026-09-15.md".to_owned()
                }
            ),
        ]
    );
}

/// Who started a run, walked from the one table the design gives
/// (`spec/design/core-screens.md`, who started a run): each source, by its name alone, is the
/// last part of its Recent row and follows when it started on its result's line; the person's
/// own run reads "manually", an offer they took included, and no line says "asked by".
#[test]
fn recent_and_the_result_name_every_source_alone() {
    use overcoil_protocol::ops::{RequestedBy, RunOffer, RunParent};
    const FLOW: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6f9";
    const CLAUDE: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6c2";
    let schedule = RequestedBy {
        kind: RequesterKind::Schedule,
        principal_id: None,
        principal_name: None,
        principal_kind: None,
        schedule_id: Some("sch_01j8x5a0b2c4d6e8f0g2h4j6k8".to_owned()),
        verification_id: None,
    };
    let app = asked_by(ClientKind::App, "app", support::APP_PRINCIPAL);
    let flow = RequestedBy {
        kind: RequesterKind::Flow,
        principal_id: None,
        principal_name: None,
        principal_kind: None,
        schedule_id: None,
        verification_id: None,
    };
    // The requester, whether the person took an offer, whether a flow handed it off, and the
    // words.
    let cases: Vec<(RequestedBy, bool, bool, &str)> = vec![
        (app.clone(), false, false, strings::WHO_LINE_MANUALLY),
        (app, true, false, strings::WHO_LINE_MANUALLY),
        (
            asked_by(ClientKind::Raycast, "raycast", RAYCAST),
            false,
            false,
            "Raycast",
        ),
        (
            asked_by(ClientKind::StreamDeck, "stream-deck", RAYCAST),
            false,
            false,
            "Stream Deck",
        ),
        (
            asked_by(ClientKind::Mcp, "claude-code", CLAUDE),
            false,
            false,
            "Claude Code",
        ),
        (
            asked_by(ClientKind::Mcp, "codex", CODEX),
            false,
            false,
            "Codex",
        ),
        (
            asked_by(ClientKind::Cli, "cli", RAYCAST),
            false,
            false,
            "Terminal",
        ),
        (schedule, false, false, strings::WHO_LINE_SCHEDULED),
        (flow, false, true, "handed off by Weekly release"),
    ];
    for (requested_by, offer, detached, who) in cases {
        let world = world();
        let run_id = {
            let mut held = world.borrow_mut();
            let run_id = held.runs.keys().next().unwrap().clone();
            if detached {
                let mut parent = held.runs[&run_id].clone();
                parent.run_id = FLOW.to_owned();
                parent.command.id = "5e2d8b1a-3c4f-4a6b-8d9e-0f1a2b3c4d5e".to_owned();
                parent.command.title = Some("Weekly release".to_owned());
                held.runs.insert(FLOW.to_owned(), parent);
            }
            let run = held.runs.get_mut(&run_id).unwrap();
            run.requested_by = requested_by;
            run.offer = offer.then(|| RunOffer {
                offer_id: "ofr_01j8x3p0a2b4c6d8e0f2g4h6o1".to_owned(),
                run_id: FLOW.to_owned(),
                step: "publish".to_owned(),
                items: Vec::new(),
            });
            run.parent = detached.then(|| RunParent {
                run_id: FLOW.to_owned(),
                step: "publish".to_owned(),
                items: Vec::new(),
                attempt: 1,
                claim: 1,
                detached: true,
                stopped_by: None,
            });
            run_id
        };
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        let row = app.state().menu.clone().unwrap().recent[0].clone();
        let line = words_of(&row.line);
        assert!(
            line.ends_with(&format!("{}{who}", strings::SOURCE_SEPARATOR)),
            "{who}: {line}"
        );
        assert!(!line.contains("asked by"), "{line}");
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        let line = words_of(&app.state().result_window.clone().unwrap().line);
        assert!(
            line.starts_with(&format!("<time>{}{who}", strings::SOURCE_SEPARATOR)),
            "{who}: {line}"
        );
    }
}
