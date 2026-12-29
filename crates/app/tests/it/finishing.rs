//! A run's end, as the app shows it beyond the outcome pair (`spec/design/core-screens.md`; the
//! result window and notifications; `spec/results/result-file.md`, showing and opening links): the
//! finish notification's link, and the links a result reports, drawn as buttons with their hosts
//! and opened only through the operating system after the core checks the address again. Which
//! runs post a finish notification is the settings file's, so the app offers no choice of it.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, AppWindow, Effect, LinkButtonView, WindowAction, strings,
};
use overcoil_protocol::ops::{ResultFileState, RunState, TaskOutcome, TaskStatus};
use serde_json::{Value, json};
use support::{World, core, shared};

#[cfg(test)]
mod helpers {
    use super::*;

    /// Makes the world's first run a finished one whose result is `result`, and returns its ID.
    pub fn finished_run(world: &mut World, result: Value) -> String {
        let mut run = world.runs.values().next().unwrap().clone();
        let mut got = world.results.values().next().unwrap().clone();
        got.task_outcome = Some(TaskOutcome {
            outputs_accepted: None,
            status: Some(TaskStatus::Complete),
            result_file: ResultFileState::Valid,
        });
        got.result = match result {
            Value::Object(result) => Some(result),
            other => panic!("{other} is not a result"),
        };
        run.run_id = got.run_id.clone();
        run.state = RunState::Succeeded;
        got.state = RunState::Succeeded;
        run.process_outcome = got.process_outcome.clone();
        run.task_outcome = got.task_outcome.clone();
        let output = world.outputs.values().next().unwrap().clone();
        world.outputs.insert(run.run_id.clone(), output);
        world.runs.insert(run.run_id.clone(), run);
        world.results.insert(got.run_id.clone(), got.clone());
        world.sample_history(&got.run_id, RunState::Succeeded);
        got.run_id
    }

    pub fn result_with_links(links: Value) -> Value {
        json!({
            "overcoil_result": 2,
            "status": "complete",
            "summary": "Opened a pull request for the reported crash",
            "deliverables": [],
            "checks": [],
            "findings": null,
            "links": links,
        })
    }
}

use helpers::*;

/// The finish notification's link opens the result of the command's last ended run, and decides
/// nothing.
#[test]
fn a_finish_notifications_link_opens_the_last_run() {
    let world = shared();
    let id = world.borrow().commands[0].core.id.clone().unwrap();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/finished.{id}"),
    })
    .unwrap();
    assert!(
        app.state().result_window.is_some(),
        "the last run's result opens"
    );
    for url in [
        "overcoil://item/finished.",
        "overcoil://item/finished.not-a-command",
        "overcoil://item/finished.4B3A2C1D-0E9F-4A8B-9C7D-6E5F4A3B2C1D",
    ] {
        assert_eq!(
            app.dispatch(Action::OpenItem {
                url: url.to_owned()
            }),
            Err(ActionError::UnknownItemUrl),
            "{url}"
        );
    }
    assert!(world.borrow().decisions.is_empty());
}

/// A version 2 result's links are buttons in its result window, in its order, the label as
/// plain text over the host read from the address, announced host first after the label.
/// Pressing one hands the exact address to the operating system; Copy link puts it on the
/// pasteboard.
#[test]
fn a_results_links_are_buttons_that_name_where_they_go() {
    let world = shared();
    let run_id = finished_run(
        &mut world.borrow_mut(),
        result_with_links(json!([
            {"label": "Pull request 100", "url": "https://code.example.com/acme/app/pull/100"},
            {"label": "code.example.com", "url": "https://evil.example.net/Path?q=a#f"},
            {"label": "Not in the form", "url": "http://code.example.com/"},
        ])),
    );
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::from(WindowAction::OpenResult {
        run_id: run_id.clone(),
    }))
    .unwrap();
    let links = app.state().result_window.clone().unwrap().links;
    let button = |label: &str, host: &str, url: &str| LinkButtonView {
        label: label.to_owned(),
        host: host.to_owned(),
        url: url.to_owned(),
        accessibility_label: strings::link_accessibility(label, host),
        open_label: strings::RESULT_OPEN.to_owned(),
        open: Action::OpenLink {
            url: url.to_owned(),
        },
        copy_label: strings::COPY_LINK.to_owned(),
        copy: Action::from(WindowAction::CopyResultLink {
            url: url.to_owned(),
        }),
        copied: false,
    };
    // A label that reads as one site still shows the host the address opens; an address
    // outside the form isn't shown at all.
    assert_eq!(
        links,
        [
            button(
                "Pull request 100",
                "code.example.com",
                "https://code.example.com/acme/app/pull/100"
            ),
            button(
                "code.example.com",
                "evil.example.net",
                "https://evil.example.net/Path?q=a#f"
            ),
        ]
    );
    // Showing opens no link: the window the person asked for only comes forward, in the menu's
    // place.
    assert_eq!(
        app.state().effects,
        [
            Effect::CloseMenu,
            Effect::RaiseWindow {
                window: AppWindow::Result
            }
        ]
    );

    app.dispatch(links[0].open.clone()).unwrap();
    assert_eq!(
        app.state().effects,
        [Effect::OpenUrl {
            url: "https://code.example.com/acme/app/pull/100".to_owned()
        }]
    );

    // Copy link puts the whole address on the pasteboard, and that link alone says "Copied".
    app.dispatch(links[1].copy.clone()).unwrap();
    assert_eq!(
        app.state().effects[0],
        Effect::CopyText {
            text: "https://evil.example.net/Path?q=a#f".to_owned(),
            request: Some(crate::copied::helpers::request(&app)),
        }
    );
    crate::copied::helpers::accepted(&mut app);
    let after = app.state().result_window.clone().unwrap().links;
    assert_eq!(
        after
            .iter()
            .map(|link| (link.copy_label.as_str(), link.copied))
            .collect::<Vec<_>>(),
        [(strings::COPY_LINK, false), (strings::COPIED, true)]
    );
    assert!(
        world.borrow().decisions.is_empty(),
        "opening decides nothing"
    );
}

/// Only an address in the form a link's URL must have reaches the operating system, whatever
/// sent it; the refusal never echoes the address.
#[test]
fn an_address_outside_the_form_is_never_opened() {
    let world = shared();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    for url in [
        "http://code.example.com/",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://github.com@example.org/",
        "https://example.com/?token=[redacted]",
        "overcoil://item/lockdown",
    ] {
        let refused = app.dispatch(Action::OpenLink {
            url: url.to_owned(),
        });
        assert_eq!(refused, Err(ActionError::LinkRefused), "{url}");
        assert!(app.state().effects.is_empty(), "{url}");
        assert!(!ActionError::LinkRefused.to_string().contains("example"));
    }
}

/// A result without links shows none, whatever its version.
#[test]
fn a_result_without_links_shows_none() {
    let world = shared();
    let run_id = finished_run(
        &mut world.borrow_mut(),
        json!({
            "overcoil_result": 1,
            "status": "complete",
            "summary": "Done",
            "deliverables": [],
            "checks": [],
            "findings": null,
        }),
    );
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
        .unwrap();
    assert!(app.state().result_window.clone().unwrap().links.is_empty());

    let run_id = finished_run(&mut world.borrow_mut(), result_with_links(json!([])));
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
        .unwrap();
    assert!(app.state().result_window.clone().unwrap().links.is_empty());
}
