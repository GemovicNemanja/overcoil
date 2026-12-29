//! Runs made for one item of a list, named by the item (`spec/design/core-screens.md`, a run made
//! for one item), against the fake runtime: the menu's Running and Recent, the result and what it
//! copies, a long label, one with characters that would hide, and a run with none.

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{Action, Effect, MenuView, WindowAction, strings};
use overcoil_protocol::ops::{ClientKind, RunOffer, RunState};
use serde_json::json;

use crate::cleanup::helpers as cleanup;
use crate::support::{self, Core, World};
use crate::windows::helpers::words_of;
use crate::windows::refusals::asked_by;

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FLOW: &str = cleanup::FLOW_RUN;

    /// A run of Recent, by its place: an item's, another command's, an item's that never
    /// started, and one whose names are long.
    pub fn recent(at: usize) -> String {
        format!("run_01j8x9a0b2c4d6e8f0g2h4j{at:03}")
    }

    pub fn label(world: &Rc<RefCell<World>>, run_id: &str, label: &str) {
        let mut held = world.borrow_mut();
        let run = held.runs.get_mut(run_id).unwrap();
        run.requested_by = asked_by(ClientKind::App, "app", support::APP_PRINCIPAL);
        run.offer = Some(RunOffer {
            offer_id: "ofr_01j8x3p0a2b4c6d8e0f2g4h6o1".to_owned(),
            run_id: "run_01j9t0a0b2c4d6e8f0g2h4j6f9".to_owned(),
            step: "fix".to_owned(),
            items: vec![0],
        });
        run.item_label = Some(label.to_owned());
    }

    /// "Resolve one issue" running for one issue, and Recent as the canvas's Menu Named Runs has
    /// it: one for an issue, two that weren't, and one for an issue that never started.
    pub fn world() -> Rc<RefCell<World>> {
        let world = cleanup::world();
        cleanup::no_stop(&world);
        let running = world.borrow().history.clone();
        crate::canvas_engine::samples::canvas_recent(&world);
        {
            let mut held = world.borrow_mut();
            let mut history = running
                .into_iter()
                .filter(|entry| entry.run_id.as_deref() == Some(FLOW))
                .collect::<Vec<_>>();
            history.append(&mut held.history);
            held.history = history;
            if let Some(authored) = held
                .commands
                .last_mut()
                .and_then(|flow| flow.authored.as_mut())
            {
                authored.title = "Resolve one issue".to_owned();
            }
            let run = held.runs.get_mut(FLOW).unwrap();
            run.command.title = Some("Resolve one issue".to_owned());
            run.started_at = Some("2026-09-15T08:00:12.000Z".to_owned());
            for at in [0, 2] {
                let run = held.runs.get_mut(&recent(at)).unwrap();
                run.command.title = Some("Resolve one issue".to_owned());
            }
            let run = held.runs.get_mut(&recent(2)).unwrap();
            run.state = RunState::Rejected;
            run.started_at = None;
            run.rejection = Some(
                serde_json::from_value(json!({
                    "code": "already_running", "message": "Another run of it is going.",
                    "field": null, "spans": [], "retryable": true, "details": {}, "diagnostics": [],
                    "next_step": null
                }))
                .unwrap(),
            );
            for entry in &mut held.history {
                if entry.run_id.as_deref() == Some(&recent(2)) {
                    entry.state = "rejected".to_owned();
                    entry.rejection_code = Some("already_running".to_owned());
                }
            }
        }
        label(&world, FLOW, "Invoice emails arrive too late");
        label(&world, &recent(0), "Exports stall after 2,000 orders");
        label(&world, &recent(2), "Upload previews drop");
        world
    }

    pub fn menu(world: &Rc<RefCell<World>>) -> (Core, MenuView) {
        let mut app = cleanup::refreshed(world);
        app.dispatch(Action::CloseDecisions).ok();
        let menu = app.state().menu.clone().unwrap();
        (app, menu)
    }

    pub fn open(app: &mut Core, run_id: &str) -> overcoil_app::core::ResultWindowView {
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: run_id.to_owned(),
        }))
        .unwrap();
        app.state().result_window.clone().unwrap()
    }
}

use helpers::*;

/// A running row is titled by its item, its command first in its line apart from the step and the
/// time, which are never the part cut short.
#[test]
fn a_running_row_is_titled_by_its_item() {
    let world = world();
    let (mut app, menu) = menu(&world);
    let row = &menu.running[0];
    assert_eq!(row.title, "Invoice emails arrive too late");
    assert_eq!(row.command.as_deref(), Some("Resolve one issue"));
    assert_eq!(row.line.as_deref(), Some(" \u{b7} Step 3 of 5 \u{b7} 48s"));
    assert_eq!(
        row.help,
        "Invoice emails arrive too late \u{b7} Resolve one issue"
    );
    assert_eq!(
        row.accessibility_label,
        format!("{}, Step 3 of 5 \u{b7} 48s", row.help)
    );
    support::record_screen("engine-menu-named-runs", &app);

    // Its Stop asks about the run by the same name.
    app.dispatch(row.stop.clone().unwrap().action.unwrap())
        .unwrap();
    let asked = app.state().menu.clone().unwrap().running[0].clone();
    assert_eq!(
        asked.stop_question.unwrap().title,
        "Stop Invoice emails arrive too late?"
    );

    // Without a label the row is its command's, as ever.
    world.borrow_mut().runs.get_mut(FLOW).unwrap().item_label = None;
    let (_, menu) = helpers::menu(&world);
    let row = &menu.running[0];
    assert_eq!(
        (row.title.as_str(), row.help.as_str()),
        ("Resolve one issue", "Resolve one issue")
    );
    assert_eq!(row.command, None);
    assert_eq!(row.line.as_deref(), Some("Step 3 of 5 \u{b7} 48s"));
}

/// Recent titles a run by its item and leaves its end as it was, and a run that didn't start says
/// that and no more, labelled or not.
#[test]
fn recent_titles_a_run_by_its_item() {
    let world = world();
    let (_, menu) = menu(&world);
    let rows: Vec<(&str, String)> = menu
        .recent
        .iter()
        .map(|row| (row.title.as_str(), words_of(&row.line)))
        .collect();
    let didnt = format!("<time> \u{b7} {}", strings::RECENT_DIDNT_START);
    assert_eq!(
        rows,
        [
            (
                "Exports stall after 2,000 orders",
                "<time> \u{b7} manually".to_owned()
            ),
            ("Morning cleanup", "<time> \u{b7} Codex".to_owned()),
            ("Upload previews drop", didnt.clone()),
            (
                "Mark Slack messages as read",
                "<time> \u{b7} manually".to_owned()
            ),
        ]
    );
    assert_eq!(
        menu.recent[0].help,
        "Exports stall after 2,000 orders \u{b7} Resolve one issue"
    );
    assert_eq!(menu.recent[1].help, "Morning cleanup");

    world
        .borrow_mut()
        .runs
        .get_mut(&recent(2))
        .unwrap()
        .item_label = None;
    let (_, menu) = helpers::menu(&world);
    assert_eq!(menu.recent[2].title, "Resolve one issue");
    assert_eq!(words_of(&menu.recent[2].line), didnt);
}

/// A result is headed by the item, its command first in its facts, and Copy details starts with
/// both; the refusal Recent leaves out is there. A run with no label reads as before.
#[test]
fn a_result_is_headed_by_its_item() {
    let world = world();
    let (mut app, _) = menu(&world);
    let window = open(&mut app, &recent(0));
    assert_eq!(window.title, "Exports stall after 2,000 orders");
    assert_eq!(
        words_of(&window.line),
        "Resolve one issue \u{b7} <time> \u{b7} manually \u{b7} took 20s"
    );
    support::record_screen("engine-result-named-run", &app);
    app.dispatch(Action::from(WindowAction::CopyResultDetails))
        .unwrap();
    let copied = app
        .state()
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::CopyText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        copied.starts_with("Exports stall after 2,000 orders\nResolve one issue\nFinished \u{b7} "),
        "{copied}"
    );

    let refused = open(&mut app, &recent(2));
    assert_eq!(refused.title, "Upload previews drop");
    assert!(words_of(&refused.line).starts_with("Resolve one issue"));
    assert_eq!(
        refused.didnt_start.as_deref(),
        Some("Another run of it is going.")
    );

    let plain = open(&mut app, &recent(1));
    assert_eq!(plain.title, "Morning cleanup");
    assert!(words_of(&plain.line).starts_with("<time>"));
}

/// A label as long as the runtime serves one is whole in the title and the help, and a character
/// that would hide or reorder it is written as its escape everywhere.
#[test]
fn a_long_or_hiding_label_is_shown_as_it_is() {
    let world = world();
    let long = format!("{}\u{2026}", "Search times out ".repeat(5)[..79].trim_end());
    label(&world, FLOW, &long);
    label(&world, &recent(0), &long);
    label(&world, &recent(2), "Sync stalls\u{202e} on\u{200b} files");
    let (mut app, menu) = menu(&world);
    assert_eq!(menu.running[0].title, long);
    assert_eq!(
        menu.recent[0].help,
        format!("{long} \u{b7} Resolve one issue")
    );
    let shown = "Sync stalls\\u{202e} on\\u{200b} files";
    assert_eq!(menu.recent[2].title, shown);
    support::record_screen("engine-menu-named-runs-long", &app);
    assert_eq!(open(&mut app, &recent(2)).title, shown);
}
