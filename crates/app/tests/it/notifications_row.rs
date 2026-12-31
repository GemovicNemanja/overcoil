//! The menu's row for notifications macOS doesn't let the helper post (`spec/design/core-screens.md`,
//! the menu): first in Needs you while the runtime reports them `not_asked`, `asking`, `refused` or
//! `off`,
//! counted once in the label and the icon, with no page in the decision window, gone once they are
//! `authorized`, and never there while the settings file has both kinds of notification off.

// Helpers in a cfg(test) module, so clippy reads them as test code (AGENTS.md §5).
#[cfg(test)]
mod cases {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use overcoil_app::core::{
        Action, ActionError, Clock, Effect, MenuView, SettingsPane, WindowAction, strings,
    };
    use overcoil_protocol::ops::{
        NotificationSettings, Notifications, OperationName, ReviewState, WhenARunFinishes,
    };

    use crate::support::{self, Core, World, core, shared};

    const MINUTE_MS: i64 = 60 * 1000;

    /// A world where nothing waits, whose helper's notifications stand at `state`.
    fn world(state: Notifications) -> Rc<RefCell<World>> {
        let world = shared();
        world.borrow_mut().set_review_state(ReviewState::Approved);
        world.borrow_mut().runtime.notifications = state;
        world
    }

    fn opened(world: &Rc<RefCell<World>>) -> Core {
        let mut app = core(world);
        app.dispatch(Action::Refresh).unwrap();
        app
    }

    fn menu(app: &Core) -> MenuView {
        app.state().menu.clone().expect("the menu shows")
    }

    /// How each status since the last look asked for the helper's notification settings.
    fn asked(world: &Rc<RefCell<World>>) -> Vec<String> {
        let mut world = world.borrow_mut();
        let asked = world
            .calls_of(OperationName::RuntimeStatus)
            .iter()
            .map(|call| call.params["notifications"].as_str().unwrap().to_owned())
            .collect();
        world.calls.clear();
        asked
    }

    #[test]
    fn each_state_has_its_row_counted_once() {
        for (state, detail, button, place) in [
            (
                Notifications::NotAsked,
                "You won\u{2019}t hear when a run fails",
                Some(("Allow", "Allow notifications", Action::RequestNotifications)),
                None,
            ),
            (
                Notifications::Asking,
                "You won\u{2019}t hear when a run fails",
                None,
                Some("Asking"),
            ),
            (
                Notifications::Refused,
                "macOS refused the request",
                Some((
                    "Try again",
                    "Try again to allow notifications",
                    Action::RequestNotifications,
                )),
                None,
            ),
            (
                Notifications::Off,
                "Turned off in macOS",
                Some((
                    "Open System Settings",
                    "Open System Settings for notifications",
                    Action::OpenSystemSettings {
                        pane: SettingsPane::Notifications,
                    },
                )),
                None,
            ),
        ] {
            let app = opened(&world(state));
            let menu = menu(&app);
            let row = menu.notifications.clone().expect("the row shows");
            assert_eq!(row.title, "Notifications are off");
            assert_eq!(row.detail, detail);
            assert_eq!(
                row.button
                    .map(|button| (button.label, button.accessibility_label, button.action)),
                button.map(|(label, spoken, action)| (label.to_owned(), spoken.to_owned(), action))
            );
            assert_eq!(row.state.as_deref(), place);
            // Counted once, though it is no page and opens no window.
            assert!(menu.needs_you.is_empty());
            assert_eq!(menu.needs_you_label.as_deref(), Some("Needs you \u{b7} 1"));
            assert!(menu.icon.needs_you);
            assert_eq!(menu.icon.label, strings::status_item_label(1, 0, 0));
            assert!(app.state().decision_window.is_none());
        }
        for state in [Notifications::Authorized, Notifications::Unavailable] {
            let menu = menu(&opened(&world(state)));
            assert_eq!(menu.notifications, None);
            assert_eq!(menu.needs_you_label, None);
            assert!(!menu.icon.needs_you);
        }
    }

    #[test]
    fn it_counts_beside_what_waits_and_the_window_counts_only_its_pages() {
        let world = crate::windows::helpers::world();
        world.borrow_mut().runtime.notifications = Notifications::NotAsked;
        crate::decision_window::helpers::proposed(&world);
        let mut app = opened(&world);
        let pages = menu(&app).needs_you.len();
        assert!(pages > 0);
        assert_eq!(
            menu(&app).needs_you_label,
            Some(strings::engine_menu_needs_you(pages + 1))
        );
        app.dispatch(menu(&app).needs_you[0].open.clone()).unwrap();
        assert!(app.state().decision_window.is_some());

        // The Needs you link opens the first page, never the row, and nothing with no page.
        world.borrow_mut().set_review_state(ReviewState::Approved);
        let mut app = opened(&world);
        app.dispatch(Action::OpenItem {
            url: "overcoil://needs-you".to_owned(),
        })
        .unwrap();
        assert!(app.state().decision_window.is_none());
    }

    #[test]
    fn both_kinds_off_in_the_settings_file_ask_for_nothing() {
        for (finishes, needs_you, shows) in [
            (WhenARunFinishes::Never, false, false),
            (WhenARunFinishes::Never, true, true),
            (WhenARunFinishes::Failures, false, true),
            (WhenARunFinishes::All, true, true),
        ] {
            for state in [
                Notifications::NotAsked,
                Notifications::Asking,
                Notifications::Refused,
                Notifications::Off,
            ] {
                let world = world(state);
                world.borrow_mut().runtime.settings.notifications = NotificationSettings {
                    when_a_run_finishes: finishes,
                    when_something_needs_you: needs_you,
                };
                let menu = menu(&opened(&world));
                assert_eq!(
                    menu.notifications.is_some(),
                    shows,
                    "{finishes:?} {needs_you}"
                );
                assert_eq!(menu.icon.needs_you, shows);
            }
        }
    }

    /// The core opened over `world` with the menu on the screen, and the clock it reads.
    fn on_screen(world: &Rc<RefCell<World>>) -> (Arc<AtomicI64>, Core) {
        let (now, clock) = support::hand_moved_clock();
        let mut app = support::core_with_clock(world, clock);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::MenuOnScreen { shows: true }).unwrap();
        (now, app)
    }

    /// The time "Asking" shows at least passes, and the shell says so.
    fn second_passes(now: &AtomicI64, app: &mut Core) {
        now.fetch_add(1000, Ordering::SeqCst);
        app.dispatch(Action::AskingEnded).unwrap();
    }

    fn says_asking(app: &Core) -> bool {
        menu(app)
            .notifications
            .is_some_and(|row| row.button.is_none() && row.state.as_deref() == Some("Asking"))
    }

    fn detail(app: &Core) -> Option<String> {
        menu(app).notifications.map(|row| row.detail)
    }

    #[test]
    fn an_answer_within_the_second_shows_once_it_has_passed() {
        for (answer, line) in [
            (Notifications::Refused, Some("macOS refused the request")),
            (Notifications::Off, Some("Turned off in macOS")),
            (Notifications::Authorized, None),
            (Notifications::Unavailable, None),
        ] {
            let world = world(Notifications::NotAsked);
            world.borrow_mut().notification_answer = answer;
            let (now, mut app) = on_screen(&world);
            app.dispatch(Action::RequestNotifications).unwrap();
            assert!(
                app.state()
                    .effects
                    .contains(&Effect::EndAskingAfter { ms: 1000 })
            );
            assert!(says_asking(&app), "{answer:?}");
            assert!(menu(&app).icon.needs_you);

            // Neither a read, the menu closing and opening, a second press nor an early end
            // shows it sooner or brings a button back.
            now.fetch_add(999, Ordering::SeqCst);
            for action in [
                Action::RefreshPending,
                Action::MenuOnScreen { shows: false },
                Action::MenuOnScreen { shows: true },
                Action::RequestNotifications,
                Action::AskingEnded,
            ] {
                app.dispatch(action).unwrap();
                assert!(says_asking(&app), "{answer:?}");
                assert!(app.state().effects.is_empty());
            }
            assert_eq!(world.borrow().notification_requests, 1);

            now.fetch_add(1, Ordering::SeqCst);
            app.dispatch(Action::AskingEnded).unwrap();
            assert_eq!(detail(&app).as_deref(), line, "{answer:?}");
            assert_eq!(menu(&app).icon.needs_you, line.is_some());
        }
    }

    #[test]
    fn the_second_delays_nothing_but_the_row() {
        let world = crate::windows::helpers::world();
        world.borrow_mut().runtime.notifications = Notifications::NotAsked;
        world.borrow_mut().notification_answer = Notifications::Refused;
        let (_, mut app) = on_screen(&world);
        app.dispatch(Action::RequestNotifications).unwrap();
        // A command that starts waiting joins Needs you at once.
        let before = menu(&app).needs_you.len();
        crate::decision_window::helpers::proposed(&world);
        app.dispatch(Action::RefreshPending).unwrap();
        assert!(says_asking(&app));
        assert!(menu(&app).needs_you.len() > before);
        // The settings file turning both kinds off takes the row away at once.
        world.borrow_mut().runtime.settings.notifications = NotificationSettings {
            when_a_run_finishes: WhenARunFinishes::Never,
            when_something_needs_you: false,
        };
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(menu(&app).notifications, None);
    }

    #[test]
    fn a_request_that_still_waits_says_asking_past_the_second() {
        let world = world(Notifications::NotAsked);
        world.borrow_mut().notification_answer = Notifications::Asking;
        let (now, mut app) = on_screen(&world);
        app.dispatch(Action::RequestNotifications).unwrap();
        second_passes(&now, &mut app);
        assert!(says_asking(&app));
        // Its answer shows with the next read, with nothing to wait for.
        world.borrow_mut().runtime.notifications = Notifications::Off;
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(detail(&app).as_deref(), Some("Turned off in macOS"));
    }

    #[test]
    fn a_clock_set_back_ends_the_second() {
        let world = world(Notifications::NotAsked);
        world.borrow_mut().notification_answer = Notifications::Refused;
        let (now, mut app) = on_screen(&world);
        app.dispatch(Action::RequestNotifications).unwrap();
        now.fetch_sub(60 * MINUTE_MS, Ordering::SeqCst);
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(detail(&app).as_deref(), Some("macOS refused the request"));
    }

    #[test]
    fn a_runtime_that_restarts_after_the_press_is_followed_from_its_own_report() {
        for (reports, line) in [
            (
                Notifications::NotAsked,
                Some("You won\u{2019}t hear when a run fails"),
            ),
            (Notifications::Refused, Some("macOS refused the request")),
            (Notifications::Authorized, None),
        ] {
            // Back within the second: "Asking" keeps it, then the new runtime's report shows.
            let world = world(Notifications::NotAsked);
            world.borrow_mut().notification_answer = Notifications::Asking;
            let (now, mut app) = on_screen(&world);
            app.dispatch(Action::RequestNotifications).unwrap();
            world.borrow_mut().transport_down = true;
            app.dispatch(Action::RefreshPending).unwrap_err();
            assert_eq!(menu(&app).notifications, None);
            world.borrow_mut().transport_down = false;
            world.borrow_mut().runtime.notifications = reports;
            app.dispatch(Action::RefreshPending).unwrap();
            assert!(says_asking(&app), "{reports:?}");
            second_passes(&now, &mut app);
            assert_eq!(detail(&app).as_deref(), line, "{reports:?}");

            // Away as the second passes: the end reads nothing, and the timer finds it.
            world.borrow_mut().runtime.notifications = Notifications::NotAsked;
            app.dispatch(Action::Refresh).unwrap();
            app.dispatch(Action::RequestNotifications).unwrap();
            world.borrow_mut().transport_down = true;
            app.dispatch(Action::RefreshPending).unwrap_err();
            second_passes(&now, &mut app);
            assert_eq!(menu(&app).notifications, None);
            world.borrow_mut().transport_down = false;
            world.borrow_mut().runtime.notifications = reports;
            app.dispatch(Action::RefreshPending).unwrap();
            assert_eq!(detail(&app).as_deref(), line, "{reports:?}");
        }
    }

    #[test]
    fn allow_asks_from_the_menu_and_the_row_goes_once_the_person_allows() {
        let world = world(Notifications::NotAsked);
        world.borrow_mut().notification_answer = Notifications::Asking;
        let (now, clock) = support::hand_moved_clock();
        let mut app = support::core_with_clock(&world, clock);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::MenuOnScreen { shows: true }).unwrap();
        app.dispatch(Action::RequestNotifications).unwrap();
        assert_eq!(world.borrow().notification_requests, 1);
        // It asks in place: nothing opens and the menu stays.
        assert!(!app.state().effects.contains(&Effect::CloseMenu));
        let row = menu(&app).notifications.expect("the row stays");
        assert_eq!((row.button, row.state.as_deref()), (None, Some("Asking")));

        app.dispatch(Action::MenuOnScreen { shows: false }).unwrap();
        second_passes(&now, &mut app);
        world.borrow_mut().runtime.notifications = Notifications::Authorized;
        asked(&world);
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(asked(&world), ["read"]);
        assert_eq!(menu(&app).notifications, None);
        assert!(!menu(&app).icon.needs_you);
        // With the row gone the timer reads them no more.
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(asked(&world), ["last_read"]);
        // Nothing offers it now, so nothing asks.
        assert_eq!(
            app.dispatch(Action::RequestNotifications),
            Err(ActionError::NoSetupOpen)
        );
        assert_eq!(world.borrow().notification_requests, 1);
    }

    #[test]
    fn a_refused_request_shows_and_try_again_asks_once_more() {
        let world = world(Notifications::NotAsked);
        world.borrow_mut().notification_answer = Notifications::Asking;
        let (now, mut app) = on_screen(&world);
        app.dispatch(Action::RequestNotifications).unwrap();
        for requests in [1, 2] {
            assert_eq!(world.borrow().notification_requests, requests);
            let row = menu(&app).notifications.unwrap();
            assert_eq!((row.button, row.state.as_deref()), (None, Some("Asking")));

            // macOS refuses it, which the second's end reads.
            world.borrow_mut().runtime.notifications = Notifications::Refused;
            second_passes(&now, &mut app);
            let row = menu(&app).notifications.unwrap();
            assert_eq!(row.detail, "macOS refused the request");
            assert_eq!(row.state, None);
            app.dispatch(row.button.unwrap().action).unwrap();
        }
        assert!(!app.state().effects.contains(&Effect::CloseMenu));

        // The prompt came this time and the person said no: the row says that instead.
        world.borrow_mut().runtime.notifications = Notifications::Off;
        second_passes(&now, &mut app);
        assert_eq!(
            menu(&app).notifications.unwrap().detail,
            "Turned off in macOS"
        );
    }

    #[test]
    fn system_settings_takes_the_menus_place_and_the_change_there_is_read() {
        let world = world(Notifications::Off);
        let now = Arc::new(AtomicI64::new(
            overcoil_protocol::time::parse_time(support::NOW).unwrap(),
        ));
        let read = Arc::clone(&now);
        let mut app =
            support::core_with_clock(&world, Clock::new(move || read.load(Ordering::SeqCst)));
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::MenuOnScreen { shows: true }).unwrap();
        let button = menu(&app).notifications.unwrap().button.unwrap();
        app.dispatch(button.action).unwrap();
        assert_eq!(
            app.state().effects,
            [
                Effect::CloseMenu,
                Effect::OpenSystemSettings {
                    pane: SettingsPane::Notifications
                }
            ]
        );
        app.dispatch(Action::MenuOnScreen { shows: false }).unwrap();

        // The timer reads them for 10 minutes after the press, then takes them as last read.
        asked(&world);
        now.fetch_add(10 * MINUTE_MS - 1, Ordering::SeqCst);
        app.dispatch(Action::RefreshPending).unwrap();
        now.fetch_add(1, Ordering::SeqCst);
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(asked(&world), ["read", "last_read"]);

        // The menu reads them as it opens, whenever that is, and the timer while it shows.
        app.dispatch(Action::MenuOnScreen { shows: true }).unwrap();
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(asked(&world), ["read", "read"]);
        app.dispatch(Action::MenuOnScreen { shows: false }).unwrap();
        world.borrow_mut().runtime.notifications = Notifications::Authorized;
        app.dispatch(Action::MenuOnScreen { shows: true }).unwrap();
        assert_eq!(menu(&app).notifications, None);
    }

    #[test]
    fn opening_the_menu_reads_nothing_while_the_row_is_not_in_it() {
        let world = world(Notifications::Authorized);
        let mut app = opened(&world);
        asked(&world);
        app.dispatch(Action::MenuOnScreen { shows: true }).unwrap();
        assert!(asked(&world).is_empty());
        app.dispatch(Action::from(WindowAction::OpenCommandsWindow))
            .unwrap();
        app.dispatch(Action::RefreshPending).unwrap();
        assert!(asked(&world).iter().all(|read| read == "last_read"));
    }
}
