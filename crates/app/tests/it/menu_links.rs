//! Opening the menu and Needs you from outside the app (`spec/design/core-screens.md`, the menu
//! and links; decision 0043): the settings file's `menu_bar.shortcut`, held in the snapshot for
//! the shell to register while there is a menu, opens and closes the menu; `overcoil://menu`
//! opens it; `overcoil://needs-you` opens the decision window at its first page as that page's
//! Needs you row does. None of them decides anything.

use crate::decision_window::helpers::{decisions, page_of, refreshed, waiting_run};
use crate::support;

use overcoil_app::core::{
    Action, ActionError, AppWindow, DecisionPage, Effect, MenuShortcut, MenuShortcutKey,
};
use overcoil_protocol::settings::Shortcut;
use serde_json::{Value, json};
use support::{Core, shared};

const RUN: &str = "run_01j8x4a0b2c4d6e8f0g2h4j6k9";
const LATER: &str = "run_01j8x4a0b2c4d6e8f0g2h4j6ka";

fn open(app: &mut Core, url: &str) -> Result<(), ActionError> {
    app.dispatch(Action::OpenItem {
        url: url.to_owned(),
    })
}

#[test]
fn the_snapshot_holds_the_shortcut_in_force_while_there_is_a_menu() {
    let world = shared();
    let mut app = refreshed(&world);
    // The default, Option-Command-O.
    assert_eq!(
        app.state().menu_shortcut,
        Some(MenuShortcut {
            key: MenuShortcutKey::Letter { position: 14 },
            control: false,
            option: true,
            shift: false,
            command: true,
        })
    );
    assert_eq!(
        app.state().menu_shortcut.unwrap().written(),
        "option+command+o"
    );

    for (written, key) in [
        ("control+shift+f5", MenuShortcutKey::Function { number: 5 }),
        ("command+0", MenuShortcutKey::Digit { digit: 0 }),
        ("control+option+space", MenuShortcutKey::Space),
        ("option+a", MenuShortcutKey::Letter { position: 0 }),
        ("option+z", MenuShortcutKey::Letter { position: 25 }),
    ] {
        world.borrow_mut().runtime.settings.menu_bar.shortcut = Shortcut::parse(written);
        app.dispatch(Action::Refresh).unwrap();
        let shortcut = app.state().menu_shortcut.expect(written);
        assert_eq!(shortcut.key, key, "{written}");
        assert_eq!(shortcut.written(), written);
    }

    // `none` registers nothing.
    world.borrow_mut().runtime.settings.menu_bar.shortcut = None;
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(app.state().menu_shortcut, None);
    assert!(app.state().menu.is_some());

    // With the icon hidden there is no menu, and no shortcut to open it.
    let mut held = world.borrow_mut();
    held.runtime.settings.menu_bar.shortcut = Shortcut::parse("option+command+o");
    held.runtime.settings.menu_bar.show = false;
    drop(held);
    app.dispatch(Action::Refresh).unwrap();
    assert!(app.state().menu.is_none());
    assert_eq!(app.state().menu_shortcut, None);
}

#[test]
fn the_shortcut_toggles_the_menu_while_there_is_one() {
    let world = shared();
    let mut app = refreshed(&world);
    for _ in 0..2 {
        app.dispatch(Action::PressMenuShortcut).unwrap();
        assert_eq!(app.state().effects, [Effect::ToggleMenu]);
    }
    world.borrow_mut().runtime.settings.menu_bar.show = false;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::PressMenuShortcut).unwrap();
    assert!(app.state().effects.is_empty());
    assert!(decisions(&world).is_empty());
}

#[test]
fn a_shortcut_another_app_holds_is_one_log_line() {
    let world = shared();
    let mut app = refreshed(&world);
    let before = app.state().clone();
    let shortcut = before.menu_shortcut.unwrap();
    app.dispatch(Action::MenuShortcutTaken { shortcut })
        .unwrap();
    assert_eq!(
        app.state().effects,
        [Effect::Log {
            line: "menu shortcut option+command+o not registered: another app registered it first"
                .to_owned()
        }]
    );
    // Nothing else changes: no notice, no window, and the shortcut stays in the snapshot.
    assert_eq!(app.state().notice, None);
    assert_eq!(app.state().menu, before.menu);
    assert_eq!(app.state().menu_shortcut, before.menu_shortcut);
    assert!(app.state().decision_window.is_none());
}

#[test]
fn the_menu_link_opens_the_menu_while_there_is_one() {
    let world = shared();
    let mut app = refreshed(&world);
    open(&mut app, "overcoil://menu").unwrap();
    assert_eq!(app.state().effects, [Effect::OpenMenu]);
    assert!(app.state().decision_window.is_none());

    // With the icon hidden the link opens nothing, and isn't refused.
    world.borrow_mut().runtime.settings.menu_bar.show = false;
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app, "overcoil://menu").unwrap();
    assert!(app.state().effects.is_empty());
    assert_eq!(app.state().notice, None);
    assert!(decisions(&world).is_empty());
}

#[test]
fn a_menu_link_that_started_the_app_opens_the_menu_once_it_is_read() {
    // macOS hands the app the link that started it before the launch's first read, while the
    // core doesn't know yet whether there is a menu: the menu opens with the snapshot that
    // first holds it, once.
    let opened = |effects: &[Effect]| {
        effects
            .iter()
            .filter(|effect| **effect == Effect::OpenMenu)
            .count()
    };
    let world = shared();
    let mut app = support::core(&world);
    open(&mut app, "overcoil://menu").unwrap();
    assert!(app.state().menu.is_none());
    assert_eq!(opened(&app.state().effects), 0);
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert!(app.state().menu.is_some());
    assert_eq!(opened(&app.state().effects), 1);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        opened(&app.state().effects),
        0,
        "the link opens the menu once"
    );

    // A runtime that doesn't answer still has a menu, which says why.
    let world = shared();
    world.borrow_mut().transport_down = true;
    let mut app = support::core(&world);
    open(&mut app, "overcoil://menu").unwrap();
    app.dispatch(Action::Launched { at_login: false })
        .unwrap_err();
    assert!(app.state().menu.is_some());
    assert_eq!(opened(&app.state().effects), 1);

    // With the icon hidden the first read ends the ask: showing the icon later opens nothing.
    let world = shared();
    world.borrow_mut().runtime.settings.menu_bar.show = false;
    let mut app = support::core(&world);
    open(&mut app, "overcoil://menu").unwrap();
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert!(app.state().menu.is_none());
    assert_eq!(opened(&app.state().effects), 0);
    world.borrow_mut().runtime.settings.menu_bar.show = true;
    app.dispatch(Action::Refresh).unwrap();
    assert!(app.state().menu.is_some());
    assert_eq!(opened(&app.state().effects), 0);
    assert!(decisions(&world).is_empty(), "a link decides nothing");
}

#[test]
fn the_needs_you_link_opens_the_first_page_as_its_row_does() {
    let world = shared();
    let mut app = refreshed(&world);
    // Nothing waits: the window stays closed.
    open(&mut app, "overcoil://needs-you").unwrap();
    assert!(app.state().decision_window.is_none());
    assert!(app.state().effects.is_empty());

    // A run joins after the last read: the link reads what waits again and opens its page with
    // the Touch ID dialog up, as its Needs you row does.
    waiting_run(&world);
    open(&mut app, "overcoil://needs-you").unwrap();
    let run = DecisionPage::Run {
        run_id: RUN.to_owned(),
    };
    assert_eq!(page_of(&app).key, run);
    let linked = app.state().effects.clone();
    assert!(linked.contains(&Effect::RaiseWindow {
        window: AppWindow::Decisions
    }));
    assert!(
        linked
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );

    // The same as the first row's own press, made on a fresh core.
    let mut pressed = refreshed(&world);
    let row = support::waiting(&pressed)[0].clone();
    assert_eq!(row.page, run);
    pressed.dispatch(row.open).unwrap();
    assert_eq!(page_of(&pressed).key, run);
    let kinds = |effects: &[Effect]| -> Vec<String> {
        effects
            .iter()
            .map(|effect| {
                format!("{effect:?}")
                    .split([' ', '{'])
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(kinds(&linked), kinds(&pressed.state().effects));

    // With a second page waiting and the window left at it, the link starts at the first.
    app.dispatch(Action::PresenceCancelled {
        token: last_token(&app),
    })
    .unwrap();
    world.borrow_mut().add_pending(
        LATER,
        "confirm",
        Value::Null,
        json!({"message": "later"}),
        json!(["/usr/bin/printf", "%s\n", "later"]),
    );
    app.dispatch(Action::RefreshPending).unwrap();
    let later = DecisionPage::Run {
        run_id: LATER.to_owned(),
    };
    app.dispatch(Action::ShowDecision {
        page: later.clone(),
    })
    .unwrap();
    assert_eq!(page_of(&app).key, later);
    app.dispatch(Action::CloseDecisions).unwrap();
    open(&mut app, "overcoil://needs-you").unwrap();
    assert_eq!(page_of(&app).key, run);
    assert!(decisions(&world).is_empty(), "a link decides nothing");
}

/// The token of the last Touch ID ask in the snapshot's effects, or 0 when there is none.
fn last_token(app: &Core) -> u64 {
    app.state()
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::AuthenticatePresence { token, .. } => Some(*token),
            _ => None,
        })
        .unwrap_or(0)
}

#[test]
fn any_other_link_is_refused_and_opens_nothing() {
    let world = shared();
    waiting_run(&world);
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).unwrap();
    for url in [
        "overcoil://menu/",
        "overcoil://menus",
        "overcoil://needs-you/run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "overcoil://needs_you",
        "overcoil://item/needs-you",
        "overcoil://open?view=menu",
    ] {
        let error = open(&mut app, url).unwrap_err();
        assert!(matches!(error, ActionError::UnknownItemUrl), "{url}");
        assert!(!error.to_string().contains(url), "{url}");
        assert!(app.state().effects.is_empty(), "{url}");
        assert!(app.state().decision_window.is_none(), "{url}");
    }
    assert!(decisions(&world).is_empty());
}
