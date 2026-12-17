//! Which windows come forward with the keyboard (the release walk's `decision-window-opens-quietly`
//! scenario; `spec/design/core-screens.md`, the decision window): a window the person's action
//! opens, or asks for again while it is open, carries `Effect::RaiseWindow`, and a launch the
//! person made counts as theirs; a window a login launch or the timer's read opens by itself, such
//! as the decision window as a new page arrives, carries none, and comes forward without taking the
//! keyboard. A window the person's action brings forward closes the menu first
//! (`Effect::CloseMenu`), as the settings file opening does; a row that acts in place leaves it
//! open. The Touch ID dialog takes the keyboard from the window whose press asked for it, so its
//! answer, whatever it is, brings that window forward again, unless the decision closed it.

use crate::decision_window::helpers::refreshed;
use crate::setup::helpers::{Home, core_in, first_run};
use crate::support;

use overcoil_app::core::{Action, ActionError, AppWindow, Effect, WindowAction};
use serde_json::{Value, json};
use support::{Core, core, shared};

/// The windows the last action brought forward, in order.
fn raised(app: &Core) -> Vec<AppWindow> {
    app.state()
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::RaiseWindow { window } => Some(*window),
            _ => None,
        })
        .collect()
}

#[test]
fn a_run_waiting_opens_the_decision_window_quietly_and_a_needs_you_row_raises_it() {
    let world = shared();
    let mut app = refreshed(&world);
    assert!(app.state().decision_window.is_none());

    // A run asks to be confirmed while the person works elsewhere: the timer's read opens the
    // window by itself, without the keyboard.
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "confirm",
        Value::Null,
        json!({"message": "hello"}),
        json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(app.state().decision_window.is_some());
    assert_eq!(raised(&app), []);

    // The menu's Needs you row asks for the open window again, and each time it comes forward.
    let row = support::waiting(&app)[0].open.clone();
    for _ in 0..2 {
        app.dispatch(row.clone()).unwrap();
        assert_eq!(raised(&app), [AppWindow::Decisions]);
    }

    // The timer's next read raises nothing, and closing raises nothing.
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(raised(&app), []);
    app.dispatch(Action::CloseDecisions).unwrap();
    assert_eq!(raised(&app), []);
}

#[test]
fn a_window_the_menu_names_comes_forward_each_time_and_only_that_one() {
    let world = shared();
    let mut app = refreshed(&world);
    let windows = [
        (WindowAction::OpenCommandsWindow, AppWindow::Commands),
        (WindowAction::OpenSecretsWindow, AppWindow::Secrets),
        (WindowAction::OpenConnectionsWindow, AppWindow::Connections),
    ];
    for (open, window) in &windows {
        // The second press finds the window open and brings it forward again; the windows
        // already open stay where they are.
        for _ in 0..2 {
            app.dispatch(Action::from(open.clone())).unwrap();
            assert_eq!(raised(&app), [*window], "{open:?}");
        }
    }

    // A run's result, from a Recent row or a link that names the run.
    let run_id = world.borrow().runs.keys().next().unwrap().clone();
    app.dispatch(Action::from(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    assert_eq!(raised(&app), [AppWindow::Result]);
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/{run_id}"),
    })
    .unwrap();
    assert_eq!(raised(&app), [AppWindow::Result], "the open result again");

    // A press inside a window that opens nothing raises nothing.
    app.dispatch(Action::from(WindowAction::ToggleResultLog))
        .unwrap();
    assert_eq!(raised(&app), []);
}

#[test]
fn setup_comes_forward_at_the_persons_launch_and_quietly_otherwise() {
    // The person opened the app from the Finder, Spotlight, the Dock or `open`: setup takes the
    // keyboard.
    let home = Home::new();
    let (world, _) = first_run(&home);
    let mut app = core_in(&world, &home);
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert!(app.state().setup.is_some());
    assert_eq!(raised(&app), [AppWindow::Setup]);

    // macOS opened it at login: setup comes forward without the keyboard.
    let mut app = core_in(&world, &home);
    app.dispatch(Action::Launched { at_login: true }).unwrap();
    assert!(app.state().setup.is_some());
    assert_eq!(raised(&app), []);

    // A plain read again opens it quietly too.
    let mut app = core_in(&world, &home);
    app.dispatch(Action::Refresh).unwrap();
    assert!(app.state().setup.is_some());
    assert_eq!(raised(&app), []);

    // The runtime was away at the person's launch; the timer's read that finds it opens setup
    // by itself.
    world.borrow_mut().transport_down = true;
    let mut app = core_in(&world, &home);
    assert!(app.dispatch(Action::Launched { at_login: false }).is_err());
    assert!(app.state().setup.is_none());
    world.borrow_mut().transport_down = false;
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(app.state().setup.is_some());
    assert_eq!(raised(&app), []);
}

#[test]
fn a_decision_window_a_login_launch_opens_takes_no_keyboard() {
    let world = shared();
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "confirm",
        Value::Null,
        json!({"message": "hello"}),
        json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    let mut app = core(&world);
    app.dispatch(Action::Launched { at_login: true }).unwrap();
    assert!(app.state().decision_window.is_some());
    assert_eq!(raised(&app), []);

    let mut app = core(&world);
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert_eq!(raised(&app), [AppWindow::Decisions]);
}

/// Whether the last action closed the menu, and that it did so before any window came forward.
fn closed_menu(app: &Core) -> bool {
    let effects = &app.state().effects;
    let close = effects
        .iter()
        .position(|effect| *effect == Effect::CloseMenu);
    let first_raise = effects
        .iter()
        .position(|effect| matches!(effect, Effect::RaiseWindow { .. }));
    if let (Some(close), Some(raise)) = (close, first_raise) {
        assert!(
            close < raise,
            "the menu closes before a window comes forward"
        );
    }
    close.is_some()
}

/// The menu closes once a row opens something, as a macOS menu does
/// (`spec/design/core-screens.md`, the menu): each Needs you, Running and Recent row, Commands,
/// Secrets, Connections, Schedules and Settings. The Appearance switch acts in place and leaves
/// it open, and a window that opens on the timer's read closes nothing.
#[test]
fn a_menu_row_that_opens_something_closes_the_menu_and_one_that_acts_in_place_does_not() {
    let world = crate::windows::helpers::world();
    {
        let mut held = world.borrow_mut();
        held.add_pending(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "confirm",
            Value::Null,
            json!({"message": "hello"}),
            json!(["/usr/bin/printf", "%s\n", "hello"]),
        );
        for schedule in &mut held.schedules {
            schedule.state = overcoil_protocol::scheduling::ScheduleState::Enabled;
            schedule.enabled = true;
        }
    }
    // At a login home, so the settings file has its place.
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    // The decision window the read opened by itself closes no menu.
    assert!(app.state().decision_window.is_some());
    assert!(!closed_menu(&app));
    app.dispatch(Action::CloseDecisions).unwrap();

    let menu = app.state().menu.clone().unwrap();
    assert!(!menu.needs_you.is_empty() && !menu.recent.is_empty());
    let mut opening: Vec<Action> = Vec::new();
    opening.extend(menu.needs_you.iter().map(|row| row.open.clone()));
    opening.extend(menu.running.iter().map(|row| row.open.clone()));
    opening.extend(menu.recent.iter().map(|row| row.open.clone()));
    opening.extend([
        menu.commands.action.clone(),
        menu.secrets.action.clone(),
        menu.connections.action.clone(),
        menu.schedules.action.clone(),
    ]);
    for action in opening {
        app.dispatch(action.clone()).unwrap();
        assert!(closed_menu(&app), "{action:?}");
        // Pressed again with its window open, it brings the window forward and closes the menu
        // again.
        app.dispatch(action.clone()).unwrap();
        assert!(closed_menu(&app), "{action:?} again");
    }

    // The settings file opens in the person's editor.
    app.dispatch(menu.open_settings.action.clone()).unwrap();
    assert!(closed_menu(&app));
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::OpenPath { .. }))
    );

    // In place: the Appearance switch.
    for option in &menu.appearance.options {
        app.dispatch(option.action.clone()).unwrap();
        assert!(!closed_menu(&app), "{:?}", option.action);
    }

    // The timer's read and a press inside a window close nothing.
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(!closed_menu(&app));
    app.dispatch(Action::from(WindowAction::ToggleResultLog))
        .unwrap();
    assert!(!closed_menu(&app));
}

#[cfg(test)]
mod helpers {
    use super::*;

    /// The three answers the Touch ID dialog gives, each carrying the ask's token.
    pub fn answers() -> [fn(u64) -> Action; 3] {
        [
            |token| Action::ConfirmPresence {
                presence: crate::decision_window::helpers::presence(),
                token,
            },
            |token| Action::PresenceCancelled { token },
            |token| Action::PresenceFailed { token },
        ]
    }

    /// Answers the dialog the last action asked for with `answer`, and returns the windows that came
    /// forward. Answering the dialog closes no menu: the person pressed nothing in it.
    pub fn answer_raised(app: &mut Core, answer: fn(u64) -> Action) -> Vec<AppWindow> {
        let token = support::ask(app);
        assert_ne!(token, 0, "the press asked for Touch ID");
        // The timer reads what waits while the dialog is up, and raises nothing.
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(raised(app), []);
        app.dispatch(answer(token)).unwrap();
        assert!(!app.state().effects.contains(&Effect::CloseMenu));
        raised(app)
    }
}

use helpers::{answer_raised, answers};

/// Allow in the Connections window, Replace's Save in the Secrets window and Add folder in the
/// Commands window: each window comes forward again however the dialog answered, and only that
/// window, even with the others open.
#[test]
fn a_windows_button_that_asked_for_touch_id_brings_its_window_forward_again() {
    let world = crate::windows::helpers::world();
    let mut app = crate::windows::helpers::refreshed(&world);
    for open in [
        WindowAction::OpenCommandsWindow,
        WindowAction::OpenSecretsWindow,
        WindowAction::OpenConnectionsWindow,
    ] {
        app.dispatch(Action::from(open)).unwrap();
    }

    for answer in answers() {
        // The first grant line whose button asks for Touch ID: an agent host's Allow.
        let allow = app
            .state()
            .connections_window
            .clone()
            .unwrap()
            .rows
            .into_iter()
            .flat_map(|row| row.grants)
            .find(|grant| grant.button.touch_id)
            .expect("a connected agent host offers Allow")
            .button
            .action;
        app.dispatch(allow).unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Connections]);
    }

    for answer in answers() {
        app.dispatch(Action::from(WindowAction::SecretsReplace {
            name: "github_token".to_owned(),
        }))
        .unwrap();
        app.dispatch(Action::from(WindowAction::SecretsSave))
            .unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Secrets]);
        // A save the person authenticated waits for the field's value, which the shell hands
        // over; the next press finds the window ready.
        if app.state().effects.contains(&Effect::SendSecretValue) {
            app.set_secret(overcoil_app::core::SecretInput::new("a value".to_owned()))
                .unwrap();
        }
    }

    for answer in answers() {
        app.dispatch(Action::from(WindowAction::CommandsAddFolder))
            .unwrap();
        app.dispatch(Action::OnboardingFolderChosen {
            path: "/Users/person/Work/scripts".to_owned(),
        })
        .unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Commands]);
    }
}

/// Save in the Schedules window's edit panel: the window comes forward again however the dialog
/// answered, and only that window, even with the others open.
#[test]
fn the_schedules_windows_save_brings_its_window_forward_again() {
    use crate::schedules_window::helpers::{SLACK, canvas};

    let world = crate::windows::helpers::world();
    canvas(&world);
    let mut app = crate::windows::helpers::refreshed(&world);
    for open in [
        WindowAction::OpenCommandsWindow,
        WindowAction::OpenSecretsWindow,
        WindowAction::OpenSchedulesWindow,
    ] {
        app.dispatch(Action::from(open)).unwrap();
    }
    let row = |app: &Core| {
        app.state()
            .schedules_window
            .clone()
            .expect("the Schedules window is open")
            .rows
            .into_iter()
            .find(|row| row.schedule_id == SLACK)
            .expect("the schedule's row")
    };

    for answer in answers() {
        // A saved timing closes the panel; a cancelled or failed Touch ID leaves it open with
        // the timing still changed.
        if row(&app).editor.is_none() {
            let edit = row(&app).edit.expect("the row has Edit");
            app.dispatch(edit.action.unwrap()).unwrap();
            app.dispatch(Action::from(WindowAction::SchedulesEditDay { day: 6 }))
                .unwrap();
        }
        let save = row(&app).editor.expect("the row's panel is open").save;
        assert!(!save.off, "Save is on for a changed timing");
        app.dispatch(save.action).unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Schedules]);
    }
}

/// A row's Pause in the Schedules window while pausing asks for Touch ID: the window comes
/// forward again however the dialog answered, and only that window, even with the others open.
#[test]
fn the_schedules_windows_pause_brings_its_window_forward_again() {
    use crate::presence_settings::helpers::{in_force, settings};
    use crate::schedules_window::helpers::{CACHES, canvas};
    use overcoil_protocol::presence::PresenceDecision;

    for answer in answers() {
        let world = crate::windows::helpers::world();
        canvas(&world);
        in_force(&world, settings(&[], &[PresenceDecision::PauseSchedules]));
        let mut app = crate::windows::helpers::refreshed(&world);
        for open in [
            WindowAction::OpenCommandsWindow,
            WindowAction::OpenSecretsWindow,
            WindowAction::OpenSchedulesWindow,
        ] {
            app.dispatch(Action::from(open)).unwrap();
        }
        let pause = app
            .state()
            .schedules_window
            .clone()
            .expect("the Schedules window is open")
            .rows
            .into_iter()
            .find(|row| row.schedule_id == CACHES)
            .and_then(|row| row.button)
            .and_then(|button| button.action)
            .expect("the row's Pause");
        app.dispatch(pause).unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Schedules]);
    }
}

/// The decision window comes forward again after each answer while it is open, with the next
/// page or the page still waiting, and not once it closed, by the person or by itself once
/// nothing waits.
#[test]
fn the_decision_window_comes_forward_again_while_it_is_open() {
    let world = shared();
    crate::decision_window::helpers::proposed(&world);
    let mut app = refreshed(&world);
    for answer in answers().into_iter().skip(1) {
        app.dispatch(Action::Decide).unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Decisions]);
    }

    // Two pages: approving the first leaves the second on screen.
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "confirm",
        Value::Null,
        json!({"message": "hello"}),
        json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    app.dispatch(Action::RefreshPending).unwrap();
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(
        answer_raised(&mut app, answers()[0]),
        [AppWindow::Decisions]
    );
    assert!(app.state().decision_window.is_some());

    // The last page's decision closes the window, which then has nothing to bring forward.
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(answer_raised(&mut app, answers()[0]), []);
    assert!(crate::decision_window::helpers::window_closed(&app));
}

/// A decision window the person closed while the dialog was up stays closed, however the dialog
/// answered.
#[test]
fn a_decision_window_closed_while_the_dialog_is_up_stays_closed() {
    for answer in answers() {
        let world = shared();
        crate::decision_window::helpers::proposed(&world);
        let mut app = refreshed(&world);
        app.dispatch(Action::Decide).unwrap();
        let token = support::ask(&app);
        app.dispatch(Action::CloseDecisions).unwrap();
        // The page may still take the answer; either way the window stays where the person put
        // it.
        let _ = app.dispatch(answer(token));
        assert_eq!(raised(&app), []);
        assert!(app.state().decision_window.is_none());
    }
}

/// Setup's Set up: setup comes forward again however the dialog answered.
#[test]
fn setups_set_up_brings_setup_forward_again() {
    let home = Home::new();
    let (_world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    for _ in 0..3 {
        app.dispatch(Action::SetupForward).unwrap();
    }
    for answer in answers().into_iter().rev() {
        app.dispatch(Action::SetupForward).unwrap();
        assert_eq!(answer_raised(&mut app, answer), [AppWindow::Setup]);
    }
    assert!(app.state().setup.is_some(), "on to the last step");
}

/// An answer no decision waits for, as when its dialog was already answered, raises nothing.
#[test]
fn an_answer_no_decision_waits_for_raises_nothing() {
    let world = shared();
    crate::decision_window::helpers::proposed(&world);
    let mut app = refreshed(&world);
    app.dispatch(Action::Decide).unwrap();
    let token = support::ask(&app);
    app.dispatch(Action::PresenceCancelled { token }).unwrap();
    for answer in answers() {
        assert_eq!(
            app.dispatch(answer(token)),
            Err(ActionError::NoPresenceAsked)
        );
        assert_eq!(raised(&app), []);
    }
}
