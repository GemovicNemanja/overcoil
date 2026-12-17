//! The decision window's Run for a `touch_id` run, through the app's own core and its approval
//! connection against the runtime in this process: the page shows what will run, Run asks for
//! the challenge that names the run, the shell reports the person's presence, and the
//! confirmation the core sends carries the assertion the runtime checks, so the run starts and
//! prints its input. Opening the run from its Needs you row or its notification asks for that
//! presence at once, and Cancel declines the run and closes the window with nothing more said.
//! The presence dialog is the shell's; the test reports its answer as the shell does.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overcoil_app::approval::SharedConnection;
use overcoil_app::client::Paths;
use overcoil_app::core::{
    Action, AppCore, AppWindow, ApprovalStage, Clock, Config, DecisionBody, DecisionPage, Effect,
    PresenceResult, strings,
};
use overcoil_cli::Environment;
use overcoil_protocol::presence::PresenceMethod;
use overcoil_runtime::notifications::{Notice, Notifier, item_url};
use overcoil_store::policy::Policy;
use support::runtime::{AcceptingVerifier, Fixture};
use support::{cli, variant};

/// The owner's command: `printf` with a format that ends in a line feed, then the input.
const ARGV: &str = r#"["/usr/bin/printf", "%s\n", {"param": "word"}]"#;

/// The CLI as the built-in principal, and a run polled to its end.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }

    /// Polls `run status` until the run is terminal, and answers its state.
    pub fn terminal_state(fixture: &Fixture, run_id: &str) -> String {
        let started = Instant::now();
        loop {
            let captured = cli(
                &["--json", "run", "status", run_id],
                b"",
                &local(),
                &fixture.host(),
            );
            let state = captured.document().state.unwrap();
            if overcoil_cli::document::TERMINAL_STATES.contains(&state.as_str()) {
                return state;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the run {run_id} never ended"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The owner's command as a `touch_id` command, carried over from `confirm`.
    pub fn touch_id_command(fixture: &mut Fixture) {
        let file = String::from_utf8(variant("2c1d", "print-a-message", ARGV))
            .unwrap()
            .replace("risk: low\n", "risk: low\nrun: touch_id\n");
        fixture.command("print", file.as_bytes(), Some((Policy::Confirm, None)));
    }

    /// Asks for a run of the command from the CLI; it waits for the person.
    pub fn request(fixture: &Fixture) -> String {
        let requested = cli(
            &[
                "--json",
                "run",
                "print-a-message",
                "--param",
                "word=Hello from Overcoil",
            ],
            b"",
            &local(),
            &fixture.host(),
        );
        let document = requested.document();
        assert_eq!(requested.code, 7, "{document:?}");
        assert_eq!(document.state.as_deref(), Some("awaiting_confirmation"));
        document.run_id.unwrap()
    }

    pub type App = AppCore<SharedConnection, SharedConnection>;

    /// The app, as the shell builds it: one connection is both its client and its channel.
    pub fn app(fixture: &Fixture) -> App {
        let paths = Paths::new(&fixture.support);
        let connection =
            SharedConnection::new(paths.clone(), overcoil_runtime::platform::current_uid());
        AppCore::new(
            connection.clone(),
            connection,
            Config {
                paths,
                instance: "test".to_owned(),
                clock: Clock::system(),
                placement: Default::default(),
                time_zone: None,
            },
        )
    }

    /// The reasons of the presence dialogs the app's last action asked the shell for.
    pub fn asked(app: &App) -> Vec<String> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::AuthenticatePresence { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .collect()
    }

    /// The token of the Touch ID ask the app's last action made, which the shell carries back
    /// with the dialog's answer.
    pub fn ask(app: &App) -> u64 {
        app.state()
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::AuthenticatePresence { token, .. } => Some(*token),
                _ => None,
            })
            .unwrap_or(0)
    }

    /// The dialog's success, as the shell reports it for the ask the app's last action made.
    pub fn person(app: &App, method: PresenceMethod) -> Action {
        Action::ConfirmPresence {
            presence: PresenceResult {
                method,
                authenticated_at: "2026-12-03T10:00:00.000Z".to_owned(),
            },
            token: ask(app),
        }
    }

    /// The notifier substituted behind the platform interface: it records each notice the
    /// runtime posts and shows none.
    #[derive(Default)]
    pub struct Posting {
        pub posted: Mutex<Vec<Notice>>,
    }

    impl Notifier for Posting {
        fn post(&self, notice: &Notice) {
            self.posted.lock().unwrap().push(notice.clone());
        }
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: a `touch_id` run dispatches only with a presence assertion bound to it. The
/// assertion the person gives in the decision window reaches the runtime, whichever way they
/// authenticated, and the page shows the program once, before its arguments.
#[test]
fn the_decision_windows_run_confirms_a_touch_id_run_with_the_persons_presence() {
    for method in [PresenceMethod::Password, PresenceMethod::Biometry] {
        let mut fixture = Fixture::new();
        touch_id_command(&mut fixture);
        fixture.peer_verifier = Arc::new(AcceptingVerifier);
        fixture.start();
        let run_id = request(&fixture);

        let mut app = app(&fixture);
        app.dispatch(Action::Refresh).unwrap();
        // Under the settings file's defaults only the person opens the window.
        assert!(app.state().decision_window.is_none(), "{method:?}");
        app.dispatch(Action::OpenDecisions { page: None }).unwrap();
        let page = app
            .state()
            .decision_window
            .clone()
            .expect("Needs you opens the decision window at the waiting run")
            .page;
        let DecisionBody::Run { run } = &page.body else {
            panic!("the run's page: {:?}", page.body);
        };
        assert_eq!(
            run.will_run, "/usr/bin/printf %s\\x0a Hello from Overcoil",
            "the program once, then its arguments, with the line feed escaped"
        );
        assert!(page.decide.as_ref().unwrap().touch_id);

        app.dispatch(Action::Decide).unwrap();
        assert!(
            app.state()
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. })),
            "Run asks the shell for the person's presence"
        );
        app.dispatch(person(&app, method)).unwrap_or_else(|error| {
            panic!(
                "{method:?}: the runtime refused the confirmation: {error:?}, {:?}",
                app.state().decision_window
            )
        });

        assert_eq!(terminal_state(&fixture, &run_id), "succeeded", "{method:?}");
        let output = cli(&["run", "output", &run_id], b"", &local(), &fixture.host());
        assert_eq!(output.stdout_text(), "Hello from Overcoil\n", "{method:?}");
        fixture.stop();
    }
}

/// A waiting `touch_id` run the person opens goes straight to Touch ID against the real runtime:
/// the window the core opens by itself, as the settings file's
/// `app.decision_window_opens_itself` lets it, asks nothing, its Needs you row asks at once with the
/// dialog naming the command, and one touch runs it. A second run opened from its notification
/// asks at once too; cancelling the dialog sends nothing and leaves it waiting, and Cancel
/// declines it and closes the window, since nothing else waits, with no result window and no
/// notification after it.
#[test]
fn opening_a_waiting_run_asks_for_touch_id_and_cancel_moves_on_quietly() {
    let mut fixture = Fixture::new();
    touch_id_command(&mut fixture);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    let posting = Arc::new(Posting::default());
    fixture.notifier = posting.clone();
    fixture.settings("app:\n  decision_window_opens_itself: true\n");
    fixture.start();
    let first = request(&fixture);

    let mut app = app(&fixture);
    app.dispatch(Action::Refresh).unwrap();
    let title = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("the waiting run opens the decision window by itself")
        .title;
    assert!(
        asked(&app).is_empty(),
        "a window the core opened asks nothing"
    );
    app.dispatch(Action::CloseDecisions).unwrap();

    let page = DecisionPage::Run {
        run_id: first.clone(),
    };
    let row = app
        .state()
        .menu
        .as_ref()
        .and_then(|menu| menu.needs_you.iter().find(|row| row.page == page))
        .expect("the run's Needs you row")
        .open
        .clone();
    app.dispatch(row).unwrap();
    assert_eq!(asked(&app), [strings::run_presence_reason(&title)]);
    app.dispatch(person(&app, PresenceMethod::Biometry))
        .unwrap();
    assert_eq!(terminal_state(&fixture, &first), "succeeded");

    // The second run's notification, clicked.
    let second = request(&fixture);
    let notice = posting
        .posted
        .lock()
        .unwrap()
        .iter()
        .find(|notice| notice.item == second)
        .cloned()
        .expect("the waiting run's notification");
    app.dispatch(Action::OpenItem {
        url: item_url(&notice.item),
    })
    .unwrap();
    assert_eq!(asked(&app), [strings::run_presence_reason(&title)]);
    app.dispatch(Action::PresenceCancelled { token: ask(&app) })
        .unwrap();
    let shown = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("the page stays");
    assert_eq!(
        shown.key,
        DecisionPage::Run {
            run_id: second.clone()
        }
    );
    assert_eq!(shown.stage, ApprovalStage::Deciding);
    let status = cli(
        &["--json", "run", "status", &second],
        b"",
        &local(),
        &fixture.host(),
    );
    assert_eq!(
        status.document().state.as_deref(),
        Some("awaiting_confirmation"),
        "a cancelled dialog sends nothing"
    );

    let posted = posting.posted.lock().unwrap().len();
    app.dispatch(Action::DismissDecision).unwrap();
    // Nothing else waits, so the window closes itself and the timer's read leaves it closed.
    assert_eq!(app.state().decision_window, None);
    assert_eq!(app.state().result_window, None);
    assert_eq!(
        app.state().effects,
        [Effect::CloseWindow {
            window: AppWindow::Decisions
        }]
    );
    assert_eq!(terminal_state(&fixture, &second), "rejected");
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().decision_window, None);
    assert_eq!(app.state().result_window, None);
    assert_eq!(
        posting.posted.lock().unwrap()[posted..],
        [],
        "the decline posts nothing"
    );
    fixture.stop();
}
