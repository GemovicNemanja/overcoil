//! What the app's words and Touch ID marks say of presence follows the settings file's safety
//! values in force (`spec/policy/presence.md`, what the settings file changes;
//! `spec/design/core-screens.md`), as `runtime.status` reports them in `settings.presence`. Under
//! the defaults every note, line and mark reads exactly as it always did. A window's note names
//! only the actions that ask for Touch ID and goes when none does; a line or a footnote names
//! Touch ID only while its decision asks for it, and the password only while it may stand in;
//! and a button carries the Touch ID mark exactly while its decision asks. It runs
//! against the fake runtime and approval channel of `tests/it/support`.

use crate::presence_settings::helpers::{in_force, settings};
use crate::support;
use crate::windows::helpers::{act, refreshed};

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{
    Action, DecisionBody, SetupBody, SetupPage, SetupTool, WindowAction, strings,
};
use overcoil_protocol::ops::{
    Approval, CapabilityGrantEntry, ClientRequestKind, RequesterKind, ReviewState, RunState,
};
use overcoil_protocol::presence::{PresenceDecision, PresenceSettings};
use serde_json::json;
use support::World;

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// Every decision the defaults ask presence for no longer asked, and the password not allowed.
    pub fn loosened() -> PresenceSettings {
        PresenceSettings {
            asks_for: Vec::new(),
            allow_password: false,
        }
    }

    /// The defaults with every decision `presence.also_ask_for` may add asked too.
    pub fn also_asked() -> PresenceSettings {
        let added: Vec<PresenceDecision> = PresenceDecision::ALL
            .iter()
            .copied()
            .filter(|decision| !decision.by_default())
            .collect();
        settings(&[], &added)
    }

    /// Records `app`'s snapshot for `make snapshots` as `presence-<screen>-loosened` or
    /// `presence-<screen>-also-asked` while `presence` is one of those two.
    pub fn sample(presence: &PresenceSettings, screen: &str, app: &support::Core) {
        let named = if *presence == loosened() {
            "loosened"
        } else if *presence == also_asked() {
            "also-asked"
        } else {
            return;
        };
        support::record_screen(&format!("presence-{screen}-{named}"), app);
    }

    pub fn curly(text: &str) {
        assert_eq!(
            overcoil_fixtures::words::straight_apostrophe(text),
            None,
            "{text}"
        );
    }

    /// The notes of the Secrets, Commands and Connections windows under `presence`.
    pub fn notes(presence: PresenceSettings) -> [Option<String>; 3] {
        let world = crate::windows::helpers::world();
        in_force(&world, presence.clone());
        let mut app = refreshed(&world);
        for open in [
            WindowAction::OpenSecretsWindow,
            WindowAction::OpenCommandsWindow,
            WindowAction::OpenConnectionsWindow,
        ] {
            app.dispatch(act(open)).unwrap();
        }
        sample(&presence, "windows", &app);
        let state = app.state();
        [
            state.secrets_window.clone().unwrap().note,
            state.commands_window.clone().unwrap().note,
            state.connections_window.clone().unwrap().note,
        ]
    }

    /// The example command changed from an approved file with none of these to one with `added` in
    /// its frontmatter, waiting for approval.
    pub fn changed(added: &str) -> Rc<RefCell<World>> {
        use support::{APPROVED, file_with};
        let world = support::shared();
        {
            let mut held = world.borrow_mut();
            let id = held.commands[0].core.id.clone().unwrap();
            let mut approved = file_with(&held, &["printf '%s\\n' hello"]);
            let mut current = approved.clone();
            current.content = current.content.replacen(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\n{added}"),
                1,
            );
            assert_ne!(current.content, approved.content);
            current.size = current.content.len() as u64;
            approved.full_file_revision = APPROVED.to_owned();
            held.sources.insert(id, current);
            held.revision_sources.insert(APPROVED.to_owned(), approved);
            held.set_review_state(ReviewState::NeedsReview);
            let approval = Approval {
                generation: 3,
                recorded_at: "2026-09-12T09:00:00.000Z".to_owned(),
                full_file_revision: APPROVED.to_owned(),
                executable_digest: "sha256:bbbb".to_owned(),
                scope: None,
                target: None,
                secret_grants: Vec::new(),
                profiles: Vec::new(),
                examples: None,
                flow: None,
            };
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.approval = Some(approval.clone());
                core.needs_approval = Some(true);
            }
        }
        world
    }
}

use helpers::*;

/// Each window's note lists the actions that ask for Touch ID under the settings in force: the
/// defaults' sentences unchanged, a loosened action left out, an added one named in its place,
/// and no note at all while none of a window's actions asks. The Connections window also names
/// the actions that don't ask, and allowing always asks.
#[test]
fn each_windows_note_names_only_the_actions_that_ask() {
    let cases: [(PresenceSettings, [Option<&str>; 3]); 5] = [
        (
            PresenceSettings::default(),
            [
                Some("Saving, replacing and deleting a secret ask for Touch ID."),
                Some(
                    "Turning on Raycast or Deck for an approved command, enabling, restoring and adding a folder ask for \
                     Touch ID.",
                ),
                Some(
                    "Connecting and allowing ask for Touch ID.\nDisconnecting and withdrawing \
                     don\u{2019}t.",
                ),
            ],
        ),
        (
            loosened(),
            [
                None,
                None,
                Some(
                    // An agent's switch is on, and its grant always asks.
                    "Connecting and allowing ask for Touch ID.\nDisconnecting and withdrawing don\u{2019}t.",
                ),
            ],
        ),
        (
            also_asked(),
            [
                Some("Saving, replacing and deleting a secret ask for Touch ID."),
                Some(
                    "Turning on Raycast or Deck for an approved command, enabling, restoring, disabling, archiving, adding \
                     a folder and removing a folder ask for Touch ID.",
                ),
                Some("Connecting, allowing, disconnecting and withdrawing ask for Touch ID."),
            ],
        ),
        (
            settings(
                &[
                    PresenceDecision::ButtonOn,
                    PresenceDecision::EnableOrRestore,
                    PresenceDecision::AddFolder,
                    PresenceDecision::ConnectClient,
                ],
                &[PresenceDecision::Archive, PresenceDecision::Disconnect],
            ),
            [
                Some("Saving, replacing and deleting a secret ask for Touch ID."),
                Some("Archiving asks for Touch ID."),
                Some(
                    "Connecting, allowing and disconnecting ask for Touch ID.\nWithdrawing \
                     doesn\u{2019}t.",
                ),
            ],
        ),
        (
            settings(&[], &[PresenceDecision::Disconnect]),
            [
                Some("Saving, replacing and deleting a secret ask for Touch ID."),
                Some(
                    "Turning on Raycast or Deck for an approved command, enabling, restoring and adding a folder ask for \
                     Touch ID.",
                ),
                Some(
                    "Connecting, allowing and disconnecting ask for Touch ID.\nWithdrawing doesn\u{2019}t.",
                ),
            ],
        ),
    ];
    for (presence, expected) in cases {
        let shown = notes(presence.clone());
        let shown: Vec<Option<&str>> = shown.iter().map(Option::as_deref).collect();
        assert_eq!(shown, expected, "{presence:?}");
        for note in shown.into_iter().flatten() {
            curly(note);
        }
    }
}

/// Setup's lines say Touch ID is asked only while it is: while no folder is registered, the
/// connect step's line and the review's line and Set up's mark follow what Set up decides, and
/// the folder step's Continue never carries the mark; once a folder is registered, the connect
/// step's line follows a connection's presence.
#[test]
fn setups_lines_and_set_up_follow_the_settings() {
    for (presence, choose_line, review_line, set_up_mark, connect_line) in [
        (
            PresenceSettings::default(),
            "Choose what to connect. One Touch ID at the end connects them all.",
            "One Touch ID sets up everything you chose.",
            true,
            "Each one connects in one press with Touch ID. Overcoil installs what\u{2019}s missing.",
        ),
        (
            loosened(),
            "Choose what to connect. They all connect when you finish.",
            "Set up sets up everything you chose.",
            false,
            "Each one connects in one press. Overcoil installs what\u{2019}s missing.",
        ),
        (
            also_asked(),
            strings::ONBOARD_CHOOSE_LINE,
            strings::ONBOARD_REVIEW_LINE,
            true,
            strings::ONBOARD_CONNECT_LINE,
        ),
    ] {
        let home = crate::setup::helpers::Home::new();
        let (world, mut app) = crate::setup::helpers::first_run(&home);
        in_force(&world, presence.clone());
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        let shown = crate::setup::helpers::window(&app);
        assert!(matches!(shown.body, SetupBody::Folder { .. }));
        let forward = shown.footer.unwrap().forward;
        assert_eq!(forward.label, strings::SETUP_CONTINUE);
        assert!(!forward.touch_id, "{presence:?}");

        app.dispatch(Action::SetupForward).unwrap();
        app.dispatch(Action::ChooseSetupTool {
            tool: SetupTool::ClaudeCode,
        })
        .unwrap();
        // Letting the agent run low-risk commands always asks, so what the settings decide shows
        // with that switch off.
        let SetupBody::Connect { connect } = crate::setup::helpers::window(&app).body else {
            panic!("the connect step");
        };
        assert_eq!(
            connect.heading.line,
            "Choose what to connect. One Touch ID at the end connects them all."
        );
        app.dispatch(Action::SetAgentRuns { on: false }).unwrap();
        let SetupBody::Connect { connect } = crate::setup::helpers::window(&app).body else {
            panic!("the connect step");
        };
        assert_eq!(connect.heading.line, choose_line, "{presence:?}");
        curly(&connect.heading.line);
        sample(&presence, "setup-connect", &app);

        app.dispatch(Action::SetupForward).unwrap();
        app.dispatch(Action::SetupForward).unwrap();
        let shown = crate::setup::helpers::window(&app);
        let SetupBody::Review { review } = shown.body else {
            panic!("the review");
        };
        assert_eq!(review.heading.line, review_line, "{presence:?}");
        let forward = shown.footer.unwrap().forward;
        assert_eq!(forward.label, strings::ONBOARD_SET_UP);
        assert_eq!(forward.touch_id, set_up_mark, "{presence:?}");
        sample(&presence, "setup-review", &app);

        let (world, mut app) = crate::setup::helpers::at_page(&home, SetupPage::Connect);
        in_force(&world, presence.clone());
        app.dispatch(Action::Refresh).unwrap();
        let SetupBody::Connect { connect } = crate::setup::helpers::window(&app).body else {
            panic!("the connect step");
        };
        assert_eq!(connect.heading.line, connect_line, "{presence:?}");
        curly(&connect.heading.line);
    }
}

/// The recovery page's footnote names the password only while it may stand in for Touch ID.
/// Recovery always asks for presence, so no setting takes Touch ID off it.
#[test]
fn recovery_names_the_password_only_while_it_counts() {
    use overcoil_protocol::decisions::RecoveryResolution;
    use overcoil_protocol::ops::LockdownCause;
    for (presence, before, after) in [
        (
            PresenceSettings::default(),
            "Select an option to recover with Touch ID or your password.",
            "Recover asks for Touch ID or your password.",
        ),
        (
            loosened(),
            "Select an option to recover with Touch ID.",
            "Recover asks for Touch ID.",
        ),
    ] {
        let world = support::shared();
        crate::recovery::helpers::locked(&mut world.borrow_mut(), LockdownCause::HeadBehind);
        in_force(&world, presence.clone());
        let mut app = support::core(&world);
        app.dispatch(Action::Refresh).unwrap();
        crate::recovery::helpers::open(&mut app);
        let view = crate::recovery::helpers::shown(&app).unwrap();
        assert_eq!(view.footnote, before, "{presence:?}");
        app.dispatch(Action::SelectRecovery {
            resolution: RecoveryResolution::Retrust,
        })
        .unwrap();
        let view = crate::recovery::helpers::shown(&app).unwrap();
        assert_eq!(view.footnote, after, "{presence:?}");
        sample(&presence, "recovery", &app);
    }
}

/// Approving unchanged commands again says why Touch ID is asked and what macOS asks only while
/// approving a version asks for it, and names the password only while it may stand in.
#[test]
fn reapproval_says_touch_id_only_while_approving_asks_it() {
    let password_off = PresenceSettings {
        allow_password: false,
        ..PresenceSettings::default()
    };
    for (presence, reason, footnote) in [
        (
            PresenceSettings::default(),
            Some("One Touch ID covers the commands selected."),
            Some("macOS asks for Touch ID or your password.\nCancelling makes no decision."),
        ),
        (
            password_off,
            Some("One Touch ID covers the commands selected."),
            Some("macOS asks for Touch ID.\nCancelling makes no decision."),
        ),
        (
            settings(&[PresenceDecision::ApproveVersion], &[]),
            None,
            None,
        ),
        (loosened(), None, None),
    ] {
        let world = support::shared();
        crate::reapproval::helpers::retrusted(&mut world.borrow_mut());
        in_force(&world, presence.clone());
        let mut app = support::core(&world);
        app.dispatch(Action::Refresh).unwrap();
        crate::reapproval::helpers::open(&mut app);
        let view = crate::reapproval::helpers::shown(&app).unwrap();
        assert_eq!(view.presence_reason.as_deref(), reason, "{presence:?}");
        assert_eq!(view.presence_footnote.as_deref(), footnote, "{presence:?}");
        sample(&presence, "reapproval", &app);
    }
}

/// A change that makes a command need approval it didn't before says it needs Touch ID while
/// approving a version asks for it, and the person's approval otherwise.
#[test]
fn a_changes_note_names_touch_id_only_while_approving_asks_it() {
    let cases = [
        (
            "env:\n  TOKEN: {secret: slack_token}\n",
            "It now reads a secret, so it needs your Touch ID.",
            "It now reads a secret, so it needs your approval.",
        ),
        (
            "schedule:\n  - timing: {kind: weekly, days: [monday], times: [\"09:00\"], time_zone: Europe/Belgrade}\n",
            "It now has a schedule, so it needs your Touch ID.",
            "It now has a schedule, so it needs your approval.",
        ),
        (
            "buttons: [raycast]\n",
            "It\u{2019}s now on a button, so it needs your Touch ID.",
            "It\u{2019}s now on a button, so it needs your approval.",
        ),
    ];
    for (added, touch_id, approval) in cases {
        for (presence, expected) in [
            (PresenceSettings::default(), touch_id),
            (loosened(), approval),
        ] {
            let world = changed(added);
            in_force(&world, presence.clone());
            // Each is why only while the person asks for approval of the commands that have one.
            {
                let mut held = world.borrow_mut();
                held.runtime.settings.approval.secret = true;
                held.runtime.settings.approval.other = true;
            }
            let app = crate::decision_window::helpers::refreshed(&world);
            let page = crate::decision_window::helpers::page_of(&app);
            let DecisionBody::Changed { changed } = &page.body else {
                panic!("a changed page: {:?}", page.body);
            };
            assert_eq!(changed.attention.as_deref(), Some(expected), "{added}");
            assert_eq!(
                page.decide.clone().unwrap().touch_id,
                presence.asks(PresenceDecision::ApproveVersion)
            );
            curly(expected);
            if added.starts_with("schedule") {
                sample(&presence, "approve-changed", &app);
            }
        }
    }
}

/// Fix with's box says the fix comes back for one Touch ID only while approving a version asks
/// for it.
#[test]
fn fix_with_says_touch_id_only_while_approving_asks_it() {
    for (presence, expected) in [
        (
            PresenceSettings::default(),
            "Your agent gets this run\u{2019}s output and the command. If its fix needs approval, \
             it comes back to you for one Touch ID.",
        ),
        (
            loosened(),
            "Your agent gets this run\u{2019}s output and the command. If its fix needs approval, \
             it comes back to you.",
        ),
    ] {
        let world = crate::windows::helpers::world();
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        {
            let mut held = world.borrow_mut();
            held.runs.get_mut(&run_id).unwrap().state = RunState::Failed;
            held.runtime.settings.agent.agent = Some(overcoil_protocol::ops::AgentName::ClaudeCode);
        }
        in_force(&world, presence.clone());
        let mut app = refreshed(&world);
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        app.dispatch(Action::FixTargetsFound {
            targets: vec![overcoil_app::core::FixTarget {
                host: overcoil_app::core::AgentHost::ClaudeCode,
                open_in: overcoil_app::core::OpenIn::App,
            }],
            terminal: None,
        })
        .unwrap();
        let fix = app.state().result_window.clone().unwrap().fix_with.unwrap();
        assert_eq!(fix.text, expected, "{presence:?}");
        sample(&presence, "fix-with", &app);
    }
}

/// A request to change a profile says the commands that use it ask for Touch ID again only while
/// approving a version asks for it.
#[test]
fn a_profile_requests_footer_says_touch_id_only_while_approving_asks_it() {
    for (presence, expected) in [
        (
            PresenceSettings::default(),
            "The commands that use it ask for your Touch ID again before their next run.",
        ),
        (
            settings(&[PresenceDecision::ApproveVersion], &[]),
            "The commands that use it ask for your approval again before their next run.",
        ),
    ] {
        let world = support::shared();
        world.borrow_mut().requests = vec![crate::decision_window::helpers::pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k4",
            ClientRequestKind::ProfileDelete,
            json!({"name": "local-bin"}),
        )];
        in_force(&world, presence.clone());
        let mut app = crate::decision_window::helpers::refreshed(&world);
        app.dispatch(Action::OpenDecisions {
            page: Some(overcoil_app::core::DecisionPage::Request {
                request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k4".to_owned(),
            }),
        })
        .unwrap();
        let page = crate::decision_window::helpers::page_of(&app);
        assert!(
            matches!(page.body, DecisionBody::Request { .. }),
            "{:?}",
            page.body
        );
        assert_eq!(page.footer, expected, "{presence:?}");
    }
}

/// The Schedules window's notice names saving a changed timing while approving a version asks for
/// Touch ID and pausing while pausing does, then the rest, resuming always among them, and is led
/// by the fingerprint while pausing asks and by the clock otherwise; with neither asked it goes.
/// While pausing asks, Pause all is led by the Touch ID mark in place of the pause glyph, and each
/// row's Pause keeps its glyph and says it asks to a screen reader. Edit timing and Resume never
/// ask, and the edit panel's Save carries the mark exactly while approving a version asks.
#[test]
fn the_schedules_window_marks_pausing_and_saving_only_while_they_ask() {
    use crate::schedules_window::helpers::{METRICS, SLACK, canvas};
    use overcoil_app::core::{RowIcon, SchedulesFooterGlyph, SchedulesNoteGlyph};
    let cases = [
        (
            PresenceSettings::default(),
            Some("Saving a changed timing asks for Touch ID.\nPausing and resuming don\u{2019}t."),
            false,
            true,
        ),
        (
            also_asked(),
            Some("Saving a changed timing and pausing ask for Touch ID.\nResuming doesn\u{2019}t."),
            true,
            true,
        ),
        (loosened(), None, false, false),
        (
            settings(
                &[PresenceDecision::ApproveVersion],
                &[PresenceDecision::PauseSchedules],
            ),
            Some("Pausing asks for Touch ID.\nSaving a changed timing and resuming don\u{2019}t."),
            true,
            false,
        ),
    ];
    for (presence, note, pausing, saving) in cases {
        let world = crate::windows::helpers::world();
        canvas(&world);
        in_force(&world, presence.clone());
        let mut app = refreshed(&world);
        let open = app.state().menu.clone().unwrap().schedules.action;
        app.dispatch(open).unwrap();
        sample(&presence, "schedules", &app);
        let window = app.state().schedules_window.clone().unwrap();
        assert_eq!(window.note.as_deref(), note, "{presence:?}");
        if let Some(note) = &window.note {
            curly(note);
        }
        assert_eq!(
            window.note_glyph,
            if pausing {
                SchedulesNoteGlyph::TouchId
            } else {
                SchedulesNoteGlyph::Clock
            },
            "{presence:?}"
        );
        assert_eq!(window.pause_all.label, strings::SCHEDULES_WINDOW_PAUSE_ALL);
        assert_eq!(
            window.pause_all_glyph,
            if pausing {
                SchedulesFooterGlyph::TouchId
            } else {
                SchedulesFooterGlyph::Pause
            },
            "{presence:?}"
        );
        assert_eq!(window.pause_all.touch_id, pausing, "{presence:?}");
        assert_eq!(
            window.pause_all.touch_id_label.as_deref(),
            pausing.then_some(strings::ASKS_FOR_TOUCH_ID)
        );
        assert!(!window.done.touch_id);

        let row = |id: &str| {
            window
                .rows
                .iter()
                .find(|row| row.schedule_id == id)
                .cloned()
                .unwrap()
        };
        let on = row(SLACK);
        let pause = on.button.clone().unwrap();
        assert_eq!(pause.icon, RowIcon::Pause);
        assert_eq!(pause.touch_id, pausing, "{presence:?}");
        assert_eq!(
            pause.hint.as_deref(),
            pausing.then_some(strings::ASKS_FOR_TOUCH_ID)
        );
        let resume = row(METRICS).button.unwrap();
        assert_eq!(resume.icon, RowIcon::Resume);
        assert!(!resume.touch_id && resume.hint.is_none());
        let edit = on.edit.clone().unwrap();
        assert!(!edit.touch_id && edit.hint.is_none());

        app.dispatch(edit.action.unwrap()).unwrap();
        let save = app
            .state()
            .schedules_window
            .clone()
            .unwrap()
            .rows
            .into_iter()
            .find(|row| row.schedule_id == SLACK)
            .and_then(|row| row.editor)
            .expect("the edit panel under the row")
            .save;
        assert_eq!(save.label, strings::SAVE);
        assert_eq!(save.touch_id, saving, "{presence:?}");
        assert_eq!(
            save.touch_id_label.as_deref(),
            saving.then_some(strings::ASKS_FOR_TOUCH_ID)
        );
    }
}

/// A Commands row's icon buttons say they ask for Touch ID exactly while their decision does:
/// Disable and Archive by their hint while the settings file adds Touch ID to them, and Enable by
/// its name, "Enable \u{b7} asks for Touch ID" while enabling asks and "Enable" while it doesn't.
#[test]
fn a_commands_rows_icon_buttons_say_touch_id_only_while_asked() {
    for (presence, added, enabling) in [
        (PresenceSettings::default(), false, true),
        (loosened(), false, false),
        (also_asked(), true, true),
    ] {
        let world = crate::windows::helpers::world();
        in_force(&world, presence.clone());
        let mut app = refreshed(&world);
        app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
        let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
        let disable = row.lifecycle.clone().unwrap();
        let archive = row.archive.clone().unwrap();
        for button in [&disable, &archive] {
            assert_eq!(button.touch_id, added, "{} {presence:?}", button.label);
            assert_eq!(
                button.hint.as_deref(),
                added.then_some(strings::ASKS_FOR_TOUCH_ID),
                "{} {presence:?}",
                button.label
            );
        }

        {
            let mut held = world.borrow_mut();
            let (entry, _) = held.command_mut();
            entry.core.disabled = true;
            entry.core.disabled_at = Some("2026-11-01T09:00:00.000Z".to_owned());
        }
        app.dispatch(Action::Refresh).unwrap();
        let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
        let enable = row.lifecycle.unwrap();
        assert_eq!(
            enable.label,
            if enabling {
                "Enable \u{b7} asks for Touch ID"
            } else {
                "Enable"
            },
            "{presence:?}"
        );
        assert_eq!(enable.touch_id, enabling, "{presence:?}");
        assert_eq!(enable.hint, None);
    }
}

/// Disconnecting, withdrawing and removing a folder carry the Touch ID mark only while the
/// settings file adds Touch ID to them, and so do the stop question's answers to a disconnection
/// while a flow the client started runs.
#[test]
fn disconnect_withdraw_and_remove_carry_the_mark_only_while_asked() {
    use crate::windows::helpers::{CODEX, FLOW_RUN, connection};
    use overcoil_protocol::ops::Capability;
    for (presence, mark) in [
        (PresenceSettings::default(), false),
        (loosened(), false),
        (also_asked(), true),
    ] {
        let world = crate::windows::helpers::world();
        {
            let mut held = world.borrow_mut();
            held.clients.as_mut().unwrap()[0]
                .capability_grants
                .push(CapabilityGrantEntry {
                    capability: Capability::RunsWithoutApproval,
                    recorded_at: "2026-11-01T09:00:00.000Z".to_owned(),
                });
            let mut flow = support::flow_runs::flow_run(FLOW_RUN, RunState::Running);
            flow.requested_by.kind = RequesterKind::Principal;
            flow.requested_by.schedule_id = None;
            flow.requested_by.principal_id = Some(CODEX.to_owned());
            let mut entry = held.run_entry(FLOW_RUN, RunState::Running, "A run.");
            entry.principal_id = Some(CODEX.to_owned());
            held.history.insert(0, entry);
            held.step_rows.insert(FLOW_RUN.to_owned(), Vec::new());
            held.runs.insert(FLOW_RUN.to_owned(), flow);
        }
        in_force(&world, presence.clone());
        let mut app = refreshed(&world);
        app.dispatch(act(WindowAction::OpenConnectionsWindow))
            .unwrap();
        let codex = connection(&app, "Codex");
        let withdraw = &codex.grants[0].button;
        assert_eq!(withdraw.touch_id, mark, "{} {presence:?}", withdraw.label);
        assert_eq!(
            withdraw.touch_id_label.as_deref(),
            mark.then_some(strings::ASKS_FOR_TOUCH_ID)
        );
        // Disconnect is an icon button, which says it asks to a screen reader.
        assert_eq!(codex.button, None);
        let disconnect = codex.disconnect.clone().unwrap();
        assert_eq!(disconnect.label, strings::CONNECTIONS_WINDOW_DISCONNECT);
        assert_eq!(disconnect.touch_id, mark, "{presence:?}");
        assert_eq!(
            disconnect.hint.as_deref(),
            mark.then_some(strings::ASKS_FOR_TOUCH_ID)
        );
        app.dispatch(disconnect.action.unwrap()).unwrap();
        let question = app.state().stop_question.clone().unwrap();
        sample(&presence, "stop-question", &app);
        for answer in [&question.finish, &question.stop] {
            assert_eq!(answer.touch_id, mark, "{} {presence:?}", answer.label);
        }
        assert!(!question.cancel.touch_id);
        app.dispatch(question.cancel.action).unwrap();

        app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
        let folder = app.state().commands_window.clone().unwrap().folders[0].clone();
        app.dispatch(folder.remove.unwrap().action).unwrap();
        let question = app.state().commands_window.clone().unwrap().folders[0]
            .removing
            .clone()
            .unwrap();
        assert_eq!(question.confirm.touch_id, mark, "{presence:?}");
        assert!(!question.cancel.touch_id);
    }
}
