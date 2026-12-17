//! Only the person closes a window (`spec/design/visual-system.md`, the windows), against the fake
//! runtime and approval channel: every press in the Commands, Secrets, Schedules and Connections
//! windows, the result window and setup, each Touch ID answer (a touch, a cancel, a failure), each
//! refusal, and a read again in between, the runtime going away included, leave the window open,
//! and no snapshot but the one after its own close carries `Effect::CloseWindow`. The decision
//! window is the one exception, which closes itself once nothing waits (`decision_window.rs`), so
//! here a page always waits in it. The window's
//! Done, its close button or Escape (the same close action) closes it, and says so even when it
//! was closed already, so a window the shell still shows always closes.

use crate::connecting::helpers::{Support, opened};
use crate::support;
use crate::windows::helpers::{act, approved_automatic, presence, refreshed, world};

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{
    Action, AgentHost, AppWindow, Effect, SecretInput, StreamDeckFound, WindowAction,
};
use overcoil_protocol::ops::{CatalogueState, ReviewState, RunState};
use support::{Core, World};

#[cfg(test)]
mod helpers {
    use super::*;

    /// Whether the snapshot holds `window`'s view.
    pub fn shows(app: &Core, window: AppWindow) -> bool {
        let state = app.state();
        match window {
            AppWindow::Decisions => state.decision_window.is_some(),
            AppWindow::Setup => state.setup.is_some(),
            AppWindow::Result => state.result_window.is_some(),
            AppWindow::Secrets => state.secrets_window.is_some(),
            AppWindow::Schedules => state.schedules_window.is_some(),
            AppWindow::Commands => state.commands_window.is_some(),
            AppWindow::Connections => state.connections_window.is_some(),
            AppWindow::StopQuestion => state.stop_question.is_some(),
            AppWindow::MoveQuestion => state.move_question.is_some(),
        }
    }

    /// The windows the snapshot's effects close.
    pub fn closed(app: &Core) -> Vec<AppWindow> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::CloseWindow { window } => Some(*window),
                _ => None,
            })
            .collect()
    }

    /// `window` is open after `what`, and nothing closes any window.
    #[track_caller]
    pub fn stays(app: &Core, window: AppWindow, what: &str) {
        assert!(
            shows(app, window),
            "{what}: the {window:?} window stays open"
        );
        assert!(closed(app).is_empty(), "{what}: nothing closes a window");
    }

    /// Presses `press`, which the core takes, and checks `window` stays.
    #[track_caller]
    pub fn pressed(app: &mut Core, window: AppWindow, press: Action, what: &str) {
        if let Err(error) = app.dispatch(press) {
            panic!("{what}: the press is refused: {error:?}");
        }
        stays(app, window, what);
    }

    /// Presses `press`, which the core or the runtime refuses, and checks `window` stays.
    #[track_caller]
    pub fn refused(app: &mut Core, window: AppWindow, press: Action, what: &str) {
        assert!(app.dispatch(press).is_err(), "{what}: the press is refused");
        stays(app, window, what);
    }

    /// How a press that asks for Touch ID is answered.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Answer {
        /// The person touches the sensor and the runtime takes the decision.
        Touch,
        /// The person cancels the dialog.
        Cancel,
        /// The dialog fails.
        Fail,
        /// The person touches the sensor and the runtime refuses the decision.
        Refused,
    }

    pub const ANSWERS: [Answer; 4] = [Answer::Touch, Answer::Cancel, Answer::Fail, Answer::Refused];

    /// Presses `press`, which asks for Touch ID, reads everything again while the dialog is up,
    /// the timer's way and in full, then answers the dialog as `answer` and reads again: `window`
    /// stays open through each. A secret's save is handed its value after the touch, as the
    /// shell hands it over.
    #[track_caller]
    pub fn through_touch_id(
        app: &mut Core,
        world: &Rc<RefCell<World>>,
        window: AppWindow,
        press: Action,
        answer: Answer,
        what: &str,
    ) {
        let what = format!("{what}, answered {answer:?}");
        if let Err(error) = app.dispatch(press) {
            panic!("{what}: the press is refused: {error:?}");
        }
        stays(app, window, &format!("{what}: the press"));
        let token = support::ask(app);
        assert_ne!(token, 0, "{what}: the press asks for Touch ID");
        app.dispatch(Action::RefreshPending).unwrap();
        stays(app, window, &format!("{what}: the timer's read"));
        app.dispatch(Action::Refresh).unwrap();
        stays(app, window, &format!("{what}: a read again"));
        if answer == Answer::Refused {
            world.borrow_mut().channel_refusal = Some(support::refusal(
                "integrity_lockdown",
                "Overcoil is in lockdown.",
            ));
        }
        let answered = match answer {
            Answer::Touch | Answer::Refused => Action::ConfirmPresence {
                presence: presence(),
                token,
            },
            Answer::Cancel => Action::PresenceCancelled { token },
            Answer::Fail => Action::PresenceFailed { token },
        };
        let _ = app.dispatch(answered);
        stays(app, window, &format!("{what}: the answer"));
        if matches!(answer, Answer::Touch | Answer::Refused)
            && app.state().effects.contains(&Effect::SendSecretValue)
        {
            let _ = app.set_secret(SecretInput::new("not-a-real-value".to_owned()));
            stays(app, window, &format!("{what}: the value"));
        }
        world.borrow_mut().channel_refusal = None;
        app.dispatch(Action::RefreshPending).unwrap();
        stays(app, window, &format!("{what}: the next read"));
    }

    /// The runtime goes away and comes back: `window` stays open through the reads that fail.
    #[track_caller]
    pub fn through_an_outage(app: &mut Core, world: &Rc<RefCell<World>>, window: AppWindow) {
        world.borrow_mut().transport_down = true;
        let _ = app.dispatch(Action::RefreshPending);
        stays(app, window, "the runtime away, the timer's read");
        let _ = app.dispatch(Action::Refresh);
        stays(app, window, "the runtime away, a read again");
        world.borrow_mut().transport_down = false;
        app.dispatch(Action::Refresh).unwrap();
        stays(app, window, "the runtime back");
    }

    /// The window's own close action closes it and says so, and says so again when the window
    /// was closed already, which a window the shell still shows sends.
    #[track_caller]
    pub fn only_its_close_closes(app: &mut Core, window: AppWindow, close: Action) {
        app.dispatch(close.clone()).unwrap();
        assert!(
            !shows(app, window),
            "its close closes the {window:?} window"
        );
        assert_eq!(closed(app), [window], "its close says so");
        app.dispatch(Action::Refresh).unwrap();
        assert!(!shows(app, window), "a read leaves it closed");
        assert!(closed(app).is_empty());
        app.dispatch(close).unwrap();
        assert_eq!(closed(app), [window], "closing it again says so again");
    }

    /// Restore on the Commands window's first archived command.
    pub fn restore_of(app: &Core) -> Action {
        app.state().commands_window.clone().unwrap().archived[0]
            .restore
            .action
            .clone()
    }

    /// The Commands window's first row.
    pub fn first_row(app: &Core) -> overcoil_app::core::CommandRowView {
        app.state().commands_window.clone().unwrap().folders[0].rows[0].clone()
    }
}

use helpers::*;

/// Every press in the Commands window leaves it open: Disable, Enable, Archive, Restore, the
/// Raycast and Stream Deck switches, Show in Finder, Add folder… and its folder, Remove… with its
/// question's Cancel and Remove; each Touch ID answer and each refusal; a read again and an
/// outage in between. Only Done closes it. Restore is the press that asks for Touch ID on an
/// archived command, the press after which the window was reported to close.
#[test]
fn the_commands_window_stays_open_through_every_press() {
    const WINDOW: AppWindow = AppWindow::Commands;
    let world = world();
    approved_automatic(&world);
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::CloseDecisions).ok();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    stays(&app, WINDOW, "opening it");

    // Restore, on an archived command, under every Touch ID answer.
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Archived);
        held.command_mut().0.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
    }
    app.dispatch(Action::Refresh).unwrap();
    for answer in ANSWERS {
        {
            let mut held = world.borrow_mut();
            held.set_review_state(ReviewState::Archived);
            held.command_mut().0.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
        }
        app.dispatch(Action::Refresh).unwrap();
        let restore = app.state().commands_window.clone().unwrap().archived[0]
            .restore
            .clone();
        assert!(restore.touch_id);
        through_touch_id(&mut app, &world, WINDOW, restore.action, answer, "Restore");
        if answer == Answer::Touch {
            // The restored command waits for review again, so the decision window opens by
            // itself at its page, beside the Commands window, which stays.
            assert!(
                shows(&app, AppWindow::Decisions),
                "the restored command's page opens"
            );
            app.dispatch(Action::CloseDecisions).unwrap();
            assert_eq!(closed(&app), [AppWindow::Decisions]);
            assert!(
                shows(&app, WINDOW),
                "closing the decision window leaves Commands"
            );
        }
    }
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Archived);
        held.command_mut().0.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
    }
    app.dispatch(Action::Refresh).unwrap();
    // A second press while the dialog is up is refused, and the window stays.
    app.dispatch(restore_of(&app)).unwrap();
    let token = support::ask(&app);
    let again = restore_of(&app);
    refused(
        &mut app,
        WINDOW,
        again,
        "Restore again while the dialog is up",
    );
    assert_eq!(support::ask(&app), 0, "the refused press asks for nothing");
    app.dispatch(Action::PresenceCancelled { token }).unwrap();
    stays(&app, WINDOW, "the dialog cancelled");
    // A Restore the runtime refuses before Touch ID, at its challenge.
    world.borrow_mut().challenge_refusal = Some(support::refusal(
        "integrity_lockdown",
        "Overcoil is in lockdown.",
    ));
    let restore = app.state().commands_window.clone().unwrap().archived[0]
        .restore
        .clone();
    pressed(&mut app, WINDOW, restore.action, "Restore refused at once");
    assert!(
        app.state()
            .commands_window
            .clone()
            .unwrap()
            .refusal
            .is_some(),
        "the window says why"
    );
    world.borrow_mut().challenge_refusal = None;

    // Disable, then Enable under every answer, then Archive.
    approved_automatic(&world);
    world.borrow_mut().command_mut().0.core.archived_at = None;
    app.dispatch(Action::Refresh).unwrap();
    let disable = first_row(&app).lifecycle.unwrap();
    assert!(!disable.touch_id);
    pressed(
        &mut app,
        WINDOW,
        disable.action.expect("Disable can be pressed"),
        "Disable",
    );
    for answer in ANSWERS {
        {
            let mut held = world.borrow_mut();
            let core = &mut held.command_mut().0.core;
            core.disabled = true;
            core.disabled_at = Some("2026-09-15T10:20:00.000Z".to_owned());
        }
        app.dispatch(Action::Refresh).unwrap();
        let enable = first_row(&app).lifecycle.unwrap();
        assert!(enable.touch_id, "{answer:?}");
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            enable.action.expect("Enable can be pressed"),
            answer,
            "Enable",
        );
    }
    {
        let mut held = world.borrow_mut();
        let core = &mut held.command_mut().0.core;
        core.disabled = false;
        core.disabled_at = None;
    }
    app.dispatch(Action::Refresh).unwrap();
    world.borrow_mut().channel_refusal = Some(support::refusal(
        "integrity_lockdown",
        "Overcoil is in lockdown.",
    ));
    let archive = first_row(&app)
        .archive
        .unwrap()
        .action
        .expect("Archive can be pressed");
    pressed(&mut app, WINDOW, archive.clone(), "Archive refused");
    assert!(
        app.state()
            .commands_window
            .clone()
            .unwrap()
            .refusal
            .is_some()
    );
    world.borrow_mut().channel_refusal = None;
    pressed(&mut app, WINDOW, archive, "Archive");

    // The switches: on over an approval asks for Touch ID, off goes at once. The archived
    // command comes back with its file, since one whose file is gone has no row.
    approved_automatic(&world);
    world.borrow_mut().command_mut().0.core.catalogue_state = CatalogueState::Valid;
    for answer in ANSWERS {
        world.borrow_mut().command_mut().0.core.buttons.clear();
        app.dispatch(Action::Refresh).unwrap();
        let raycast = first_row(&app).raycast;
        assert!(raycast.touch_id && !raycast.on, "{answer:?}");
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            raycast.toggle.unwrap(),
            answer,
            "Raycast on",
        );
        let deck = first_row(&app).deck;
        if deck.touch_id {
            through_touch_id(
                &mut app,
                &world,
                WINDOW,
                deck.toggle.unwrap(),
                answer,
                "Deck on",
            );
        }
    }
    world.borrow_mut().command_mut().0.core.buttons = vec![
        overcoil_format::Button::Raycast,
        overcoil_format::Button::StreamDeck,
    ];
    app.dispatch(Action::Refresh).unwrap();
    let raycast = first_row(&app).raycast;
    assert!(raycast.on);
    pressed(&mut app, WINDOW, raycast.toggle.unwrap(), "Raycast off");
    let deck = first_row(&app).deck;
    assert!(deck.on);
    pressed(&mut app, WINDOW, deck.toggle.unwrap(), "Stream Deck off");

    // A folder's Show in Finder, and Remove… with its question.
    let folder = app.state().commands_window.clone().unwrap().folders[0].clone();
    pressed(
        &mut app,
        WINDOW,
        folder.show_in_finder.unwrap().action,
        "Show in Finder",
    );
    let remove = folder.remove.unwrap();
    pressed(&mut app, WINDOW, remove.action.clone(), "Remove…");
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::CommandsCancelRemoveFolder),
        "the question's Cancel",
    );
    pressed(&mut app, WINDOW, remove.action, "Remove… again");
    world.borrow_mut().channel_refusal = Some(support::refusal(
        "integrity_lockdown",
        "Overcoil is in lockdown.",
    ));
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::CommandsConfirmRemoveFolder),
        "a refused Remove",
    );
    assert!(
        app.state()
            .commands_window
            .clone()
            .unwrap()
            .refusal
            .is_some()
    );
    world.borrow_mut().channel_refusal = None;
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::CommandsConfirmRemoveFolder),
        "Remove",
    );

    // Add folder…: the folder panel, then the folder chosen under every answer.
    for answer in ANSWERS {
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::CommandsAddFolder),
            "Add folder…",
        );
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            Action::OnboardingFolderChosen {
                path: format!("/Users/person/Work/{answer:?}"),
            },
            answer,
            "the folder chosen",
        );
    }

    through_an_outage(&mut app, &world, WINDOW);
    let done = app.state().commands_window.clone().unwrap().done.action;
    assert_eq!(done, act(WindowAction::CloseCommandsWindow));
    only_its_close_closes(&mut app, WINDOW, done);
}

/// Restore's touch puts the command back into review, so the decision window opens by itself at
/// its page; the Commands window, whose press asked for Touch ID and which the dialog took the
/// keyboard from, is the one that comes forward with the keyboard, and the decision window comes
/// forward without it, so it never takes the Commands window's place.
#[test]
fn after_restores_touch_the_commands_window_comes_forward_over_the_page_it_opened() {
    let world = world();
    approved_automatic(&world);
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Archived);
        held.command_mut().0.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
    }
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).ok();
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    app.dispatch(restore_of(&app)).unwrap();
    let token = support::ask(&app);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    assert!(shows(&app, AppWindow::Commands));
    assert!(
        shows(&app, AppWindow::Decisions),
        "the restored command waits"
    );
    let raised: Vec<AppWindow> = app
        .state()
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::RaiseWindow { window } => Some(*window),
            _ => None,
        })
        .collect();
    assert_eq!(raised, [AppWindow::Commands]);
    assert!(closed(&app).is_empty());
}

/// Every press in the Secrets window leaves it open: the add row's Save, Replace's Save and
/// Cancel, Delete's question and its Delete, under every Touch ID answer, with a read again and
/// an outage in between. Only Done closes it.
#[test]
fn the_secrets_window_stays_open_through_every_press() {
    const WINDOW: AppWindow = AppWindow::Secrets;
    let world = world();
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSecretsWindow)).unwrap();
    stays(&app, WINDOW, "opening it");
    for answer in ANSWERS {
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::SecretsEditName {
                text: format!("new_token_{}", format!("{answer:?}").to_lowercase()),
            }),
            "a name typed",
        );
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::SecretsEditValue { filled: true }),
            "a value typed",
        );
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            act(WindowAction::SecretsAddSave),
            answer,
            "the add row's Save",
        );

        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::SecretsReplace {
                name: "slack_token".to_owned(),
            }),
            "Replace",
        );
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            act(WindowAction::SecretsSave),
            answer,
            "Replace's Save",
        );
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::SecretsCancel),
            "Replace's Cancel",
        );

        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::SecretsDelete {
                name: "slack_token".to_owned(),
            }),
            "Delete",
        );
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            act(WindowAction::SecretsConfirmDelete),
            answer,
            "Delete's question",
        );
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::SecretsCancel),
            "the question's Cancel",
        );
    }
    through_an_outage(&mut app, &world, WINDOW);
    let done = app.state().secrets_window.clone().unwrap().done.action;
    assert_eq!(done, act(WindowAction::CloseSecretsWindow));
    only_its_close_closes(&mut app, WINDOW, done);
}

/// Every press in the Schedules window leaves it open: a row's Pause and Resume and Pause all and
/// Resume all, refused or taken, and Edit with its Save under every Touch ID answer, with a read
/// again and an outage in between. Only Done closes it.
#[test]
fn the_schedules_window_stays_open_through_every_press() {
    use crate::schedules_window::helpers::{SLACK, canvas};

    const WINDOW: AppWindow = AppWindow::Schedules;
    let world = world();
    canvas(&world);
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenSchedulesWindow))
        .unwrap();
    stays(&app, WINDOW, "opening it");
    let window = |app: &Core| {
        app.state()
            .schedules_window
            .clone()
            .expect("the Schedules window is open")
    };
    let row = |app: &Core| {
        window(app)
            .rows
            .into_iter()
            .find(|row| row.schedule_id == SLACK)
            .expect("the schedule's row")
    };

    for refused in [true, false] {
        if refused {
            world.borrow_mut().channel_refusal = Some(support::refusal(
                "integrity_lockdown",
                "Overcoil is in lockdown.",
            ));
        }
        for _ in 0..2 {
            let button = row(&app).button.expect("the row has Pause or Resume");
            pressed(
                &mut app,
                WINDOW,
                button.action.expect("Pause or Resume can be pressed"),
                "the row's Pause or Resume",
            );
            app.dispatch(Action::Refresh).unwrap();
            stays(&app, WINDOW, "a read again after the row's press");
            let all = window(&app).pause_all.action;
            pressed(&mut app, WINDOW, all, "Pause all or Resume all");
            app.dispatch(Action::Refresh).unwrap();
            stays(&app, WINDOW, "a read again after the footer's press");
        }
        world.borrow_mut().channel_refusal = None;
    }

    for answer in ANSWERS {
        // A saved timing closes the panel; any other answer leaves it open with the timing still
        // changed.
        if row(&app).editor.is_none() {
            let edit = row(&app).edit.expect("the row has Edit");
            pressed(
                &mut app,
                WINDOW,
                edit.action.expect("Edit can be pressed"),
                "Edit",
            );
            pressed(
                &mut app,
                WINDOW,
                act(WindowAction::SchedulesEditDay { day: 6 }),
                "a day turned on",
            );
        }
        let save = row(&app).editor.expect("the row's panel is open").save;
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            save.action,
            answer,
            "the panel's Save",
        );
    }
    through_an_outage(&mut app, &world, WINDOW);
    let done = window(&app).done.action;
    assert_eq!(done, act(WindowAction::CloseSchedulesWindow));
    only_its_close_closes(&mut app, WINDOW, done);
}

/// Every press in the Connections window leaves it open: an agent host's Connect and Install,
/// Raycast's and Stream Deck's Connect, which open the decision window beside it, Install plugin,
/// Allow under every Touch ID answer, Withdraw and Disconnect, refused or taken, with a read
/// again and an outage in between. Only Done closes it.
#[test]
fn the_connections_window_stays_open_through_every_press() {
    const WINDOW: AppWindow = AppWindow::Connections;
    let support = Support::new();
    let (world, mut app) = opened(&support);
    stays(&app, WINDOW, "opening it");

    // An agent host's Connect: the shell configures it, then Touch ID approves its enrollment.
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::ConnectionsConnectAgent {
            host: AgentHost::ClaudeCode,
        }),
        "Claude Code's Connect",
    );
    through_touch_id(
        &mut app,
        &world,
        WINDOW,
        Action::AgentConfigured {
            host: AgentHost::ClaudeCode,
            configuration: overcoil_app::core::AgentConfiguration::Added {
                file: "/Users/someone/.claude.json".to_owned(),
            },
        },
        Answer::Cancel,
        "Claude Code configured",
    );
    // A host not on this Mac: Install runs its installer.
    app.dispatch(Action::AgentsDetected { found: Vec::new() })
        .unwrap();
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::ConnectionsInstallAgent {
            host: AgentHost::Codex,
        }),
        "Codex's Install",
    );
    pressed(
        &mut app,
        WINDOW,
        Action::ConnectSetupRaycast,
        "Raycast's Connect",
    );
    app.dispatch(Action::StreamDeckChecked {
        found: StreamDeckFound {
            app_installed: true,
            plugin_version: None,
        },
    })
    .unwrap();
    stays(&app, WINDOW, "Stream Deck found");
    pressed(
        &mut app,
        WINDOW,
        Action::ConnectSetupStreamDeck,
        "Stream Deck's Connect",
    );

    // A connected agent: Allow under every answer, Withdraw and Disconnect.
    world
        .borrow_mut()
        .clients
        .as_mut()
        .unwrap()
        .push(crate::windows::helpers::client(
            "codex",
            overcoil_protocol::ops::ClientKind::Mcp,
            crate::windows::helpers::CODEX,
        ));
    app.dispatch(Action::Refresh).unwrap();
    for answer in ANSWERS {
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            act(WindowAction::ConnectionsAllowAgentRuns {
                principal_id: crate::windows::helpers::CODEX.to_owned(),
            }),
            answer,
            "Allow",
        );
    }
    for refused in [true, false] {
        if refused {
            world.borrow_mut().channel_refusal = Some(support::refusal(
                "integrity_lockdown",
                "Overcoil is in lockdown.",
            ));
        }
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::ConnectionsWithdrawAgentRuns {
                principal_id: crate::windows::helpers::CODEX.to_owned(),
            }),
            "Withdraw",
        );
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::ConnectionsWithdraw {
                principal_id: crate::windows::helpers::CODEX.to_owned(),
            }),
            "Withdraw scheduled runs",
        );
        pressed(
            &mut app,
            WINDOW,
            act(WindowAction::ConnectionsDisconnect {
                principal_id: crate::windows::helpers::CODEX.to_owned(),
            }),
            "Disconnect",
        );
        world.borrow_mut().channel_refusal = None;
    }
    through_an_outage(&mut app, &world, WINDOW);
    let done = app.state().connections_window.clone().unwrap().done.action;
    assert_eq!(done, act(WindowAction::CloseConnectionsWindow));
    only_its_close_closes(&mut app, WINDOW, done);
}

/// A connected Stream Deck's Install plugin leaves the Connections window open.
#[test]
fn install_plugin_leaves_the_connections_window_open() {
    const WINDOW: AppWindow = AppWindow::Connections;
    let world = world();
    world
        .borrow_mut()
        .clients
        .get_or_insert_with(Vec::new)
        .push(crate::windows::helpers::client(
            "stream-deck",
            overcoil_protocol::ops::ClientKind::StreamDeck,
            "prn_01j8x3p0a2b4c6d8e0f2g4h6d1",
        ));
    let mut app = refreshed(&world);
    app.dispatch(act(WindowAction::OpenConnectionsWindow))
        .unwrap();
    app.dispatch(Action::StreamDeckChecked {
        found: StreamDeckFound {
            app_installed: true,
            plugin_version: None,
        },
    })
    .unwrap();
    stays(&app, WINDOW, "Stream Deck found");
    let deck = crate::windows::helpers::connection(&app, "Stream Deck");
    pressed(
        &mut app,
        WINDOW,
        deck.grants[0].button.action.clone(),
        "Install plugin",
    );
    assert_eq!(app.state().effects, [Effect::OpenStreamDeckInstaller]);
}

/// Every press in a failed run's result window leaves it open: the log's toggle, Copy details,
/// Fix with's note, its default, a target, Copy prompt and its hand-off's answer, Run again,
/// which opens the run's page in the decision window beside it, refused or taken, with a read
/// again and an outage in between. Only Done closes it.
#[test]
fn the_result_window_stays_open_through_every_press() {
    const WINDOW: AppWindow = AppWindow::Result;
    let world = world();
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    world.borrow_mut().runs.get_mut(&run_id).unwrap().state = RunState::Failed;
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(act(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    stays(&app, WINDOW, "opening it");
    let target = overcoil_app::core::FixTarget {
        host: AgentHost::ClaudeCode,
        open_in: overcoil_app::core::OpenIn::Terminal,
    };
    app.dispatch(Action::FixTargetsFound {
        targets: vec![target],
        terminal: None,
    })
    .unwrap();
    stays(&app, WINDOW, "the targets found");
    for press in [
        act(WindowAction::ToggleResultLog),
        act(WindowAction::ToggleResultLog),
        act(WindowAction::CopyResultDetails),
        act(WindowAction::EditFixNote {
            text: "the header changed".to_owned(),
        }),
        act(WindowAction::FixWith { target: None }),
        act(WindowAction::FixWith {
            target: Some(target),
        }),
        act(WindowAction::CopyFixPrompt),
        act(WindowAction::FixHandedOff {
            outcome: overcoil_app::core::FixOutcome::Opened,
        }),
    ] {
        let what = format!("{press:?}");
        pressed(&mut app, WINDOW, press, &what);
    }
    world.borrow_mut().refusals.insert(
        "run.request".to_owned(),
        support::refusal("integrity_lockdown", "Overcoil is in lockdown."),
    );
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::ResultRunAgain),
        "a refused Run again",
    );
    assert!(
        app.state().result_window.clone().unwrap().refusal.is_some(),
        "the window says why"
    );
    world.borrow_mut().refusals.clear();
    world.borrow_mut().request_state = Some(RunState::Running);
    pressed(
        &mut app,
        WINDOW,
        act(WindowAction::ResultRunAgain),
        "Run again",
    );
    through_an_outage(&mut app, &world, WINDOW);
    let done = app.state().result_window.clone().unwrap().done.action;
    assert_eq!(done, act(WindowAction::CloseResult));
    only_its_close_closes(&mut app, WINDOW, done);
}

/// While a page waits, the decision window stays open through a page's Touch ID under every
/// answer, a refusal and reads again; only its close, the close button or Escape, closes it. A
/// second page waits behind the one decided, so a touch moves the window on to it. Its last
/// page's decision closes it by itself (`decision_window.rs`), the one exception.
#[test]
fn the_decision_window_stays_open_until_its_close_while_a_page_waits() {
    use crate::decision_window::helpers::proposed;
    const WINDOW: AppWindow = AppWindow::Decisions;
    for answer in ANSWERS {
        let world = support::shared();
        proposed(&world);
        world.borrow_mut().add_pending(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "confirm",
            serde_json::Value::Null,
            serde_json::json!({"message": "hello"}),
            serde_json::json!(["/usr/bin/printf", "%s\n", "hello"]),
        );
        let mut app = crate::decision_window::helpers::refreshed(&world);
        stays(&app, WINDOW, "opening by itself");
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            Action::Decide,
            answer,
            "the page's decision",
        );
        through_an_outage(&mut app, &world, WINDOW);
        only_its_close_closes(&mut app, WINDOW, Action::CloseDecisions);
    }
}

/// Setup's presses and steps leave its window open; only its close, or Finish on its last step,
/// closes it.
#[test]
fn setup_stays_open_until_its_close() {
    const WINDOW: AppWindow = AppWindow::Setup;
    let world = support::shared();
    world.borrow_mut().roots.clear();
    let mut app = support::core(&world);
    app.dispatch(Action::Refresh).unwrap();
    stays(&app, WINDOW, "opening by itself");
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::OnboardingFolderChosen {
        path: "/Users/someone/Overcoil".to_owned(),
    })
    .unwrap();
    app.dispatch(Action::SetupBack).unwrap();
    for press in [
        Action::SetupGetStarted,
        Action::ToggleSetupExample,
        Action::ToggleSetupExample,
        Action::SetupBack,
        Action::SetupGetStarted,
        Action::SetupForward,
        Action::SetupForward,
        Action::SetupForward,
    ] {
        let what = format!("{press:?}");
        pressed(&mut app, WINDOW, press, &what);
    }
    // The touch last, since what it sets up moves setup on to its last step.
    for answer in [Answer::Cancel, Answer::Fail, Answer::Refused, Answer::Touch] {
        through_touch_id(
            &mut app,
            &world,
            WINDOW,
            Action::SetupForward,
            answer,
            "Set up",
        );
    }
    for press in [Action::SetupBack, Action::SetupForward, Action::SetupBack] {
        let what = format!("{press:?}");
        pressed(&mut app, WINDOW, press, &what);
    }
    through_an_outage(&mut app, &world, WINDOW);
    only_its_close_closes(&mut app, WINDOW, Action::CloseSetup);
}
