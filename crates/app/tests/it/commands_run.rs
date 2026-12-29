//! A Commands row's icon buttons and Review (`spec/design/core-screens.md`, the Commands window):
//! each row state's Run, Disable or Enable and Archive with its name, its tooltip and whether it
//! can be pressed; Run asks for a run as the app with every input left to its default, asks for
//! Touch ID through the decision window's Run page for a `touch_id` command, opens nothing else,
//! shows a refusal as the window's line and never closes the window; and a version waiting for
//! approval offers Review, which opens its page, in place of Run and Disable.

use crate::support;
use crate::windows::helpers::{act, approved_automatic, refreshed, world};

use overcoil_app::core::{
    Action, ActionError, AppWindow, ApprovalStage, CommandRowView, DecisionPage, Effect, RowIcon,
    WindowAction, strings,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    CatalogueState, CommandSourceResult, OperationName, RaycastRefusal, RaycastRefusalReason,
    ReviewState, RunState,
};
use serde_json::json;
use support::{Core, World};

use std::cell::RefCell;
use std::rc::Rc;

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// The example command's row, with the Commands window open.
    pub fn row(app: &Core) -> CommandRowView {
        app.state()
            .commands_window
            .clone()
            .expect("the Commands window is open")
            .folders[0]
            .rows[0]
            .clone()
    }

    /// A core with the Commands window open.
    pub fn opened(world: &Rc<RefCell<World>>) -> Core {
        let mut app = refreshed(world);
        if app.state().decision_window.is_some() {
            app.dispatch(Action::CloseDecisions).unwrap();
        }
        app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
        app
    }

    /// The windows the last action brought forward.
    pub fn raised(app: &Core) -> Vec<AppWindow> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::RaiseWindow { window } => Some(*window),
                _ => None,
            })
            .collect()
    }

    /// Declares the example's parameter with no default.
    pub fn without_default(world: &Rc<RefCell<World>>) {
        let mut held = world.borrow_mut();
        let (entry, show) = held.command_mut();
        let authored = show.authored.as_mut().unwrap();
        authored.params = vec![
            serde_json::from_value(json!({"name": "message", "type": "text", "max_length": 200}))
                .unwrap(),
        ];
        // A changed file has a new revision, which the window reads again.
        let revision = "1111111111111111111111111111111111111111111111111111111111111111";
        entry.core.full_file_revision = Some(revision.to_owned());
        show.core.full_file_revision = Some(revision.to_owned());
    }

    pub fn command_id(world: &Rc<RefCell<World>>) -> String {
        world.borrow().commands[0].core.id.clone().unwrap()
    }

    /// Presses Run and answers the core's `SendRun`, as the shell does once the loader shows.
    pub fn press_run(app: &mut Core, press: Action) {
        app.dispatch(press).unwrap();
        let command_id = app
            .state()
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::SendRun { command_id } => Some(command_id.clone()),
                _ => None,
            })
            .expect("the press asks the shell to send it");
        app.dispatch(act(WindowAction::CommandsSendRun { command_id }))
            .unwrap();
    }

    /// Run on the example's row, whether or not the row offers it.
    pub fn run_action(app: &Core) -> Action {
        Action::from(WindowAction::CommandsRun {
            command_id: row(app).command_id,
        })
    }
}

use helpers::*;

/// Each row state's buttons: an approved command runs at once, with Touch ID for a `touch_id`
/// one; a command turned off, one that isn't valid and one whose input has no default each have
/// Run off with why; Disable, Enable with Touch ID and Archive each carry their name.
#[test]
fn each_row_state_has_its_buttons() {
    let world = world();
    approved_automatic(&world);
    let mut app = opened(&world);
    let first = row(&app);
    let run = first.run.clone().expect("an approved command has Run");
    assert_eq!(run.icon, RowIcon::Run);
    assert_eq!(run.label, strings::COMMANDS_WINDOW_RUN);
    assert_eq!(run.help, strings::COMMANDS_WINDOW_RUN);
    assert!(run.action.is_some());
    assert!(
        !run.touch_id,
        "a command that runs on its own takes no Touch ID"
    );
    assert_eq!(run.hint, None);
    assert!(first.review.is_none());
    let disable = first.lifecycle.clone().unwrap();
    assert_eq!(
        (disable.icon, disable.label.as_str(), disable.help.as_str()),
        (
            RowIcon::Disable,
            strings::COMMANDS_WINDOW_DISABLE,
            strings::COMMANDS_WINDOW_DISABLE
        )
    );
    let archive = first.archive.clone().unwrap();
    assert_eq!(
        (archive.icon, archive.label.as_str(), archive.help.as_str()),
        (
            RowIcon::Archive,
            strings::COMMANDS_WINDOW_ARCHIVE,
            strings::COMMANDS_WINDOW_ARCHIVE
        )
    );
    assert!(!archive.touch_id);
    for words in [
        strings::COMMANDS_WINDOW_RUN,
        strings::COMMANDS_WINDOW_DISABLE,
        strings::COMMANDS_WINDOW_ENABLE,
        strings::COMMANDS_WINDOW_ARCHIVE,
        strings::REVIEW,
        strings::COMMANDS_WINDOW_NEEDS_INPUTS,
    ] {
        assert!(!words.contains('\u{2026}'), "{words} ends with no ellipsis");
    }

    // The example's run setting is `touch_id`: Run asks for Touch ID, which the screen reader
    // says after its name.
    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.effective_policy = Some(overcoil_protocol::ops::RunPolicy::Confirm);
    }
    app.dispatch(Action::Refresh).unwrap();
    let run = row(&app).run.unwrap();
    assert!(run.touch_id);
    assert_eq!(run.hint.as_deref(), Some(strings::ASKS_FOR_TOUCH_ID));
    assert_eq!(run.help, strings::COMMANDS_WINDOW_RUN);

    // Turned off by the person: Run is off with the row's words, and Enable takes Touch ID.
    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.disabled = true;
        entry.core.disabled_at = Some("2026-09-14T08:00:00.000Z".to_owned());
    }
    app.dispatch(Action::Refresh).unwrap();
    let row_now = row(&app);
    let run = row_now.run.unwrap();
    assert!(run.action.is_none());
    assert_eq!(run.help, strings::COMMANDS_WINDOW_TURNED_OFF);
    assert_eq!(
        run.hint.as_deref(),
        Some(strings::COMMANDS_WINDOW_TURNED_OFF)
    );
    assert!(!run.touch_id);
    let enable = row_now.lifecycle.unwrap();
    assert_eq!(enable.icon, RowIcon::Enable);
    assert_eq!(enable.label, "Enable \u{b7} asks for Touch ID");
    assert_eq!(enable.help, enable.label);
    assert!(enable.touch_id);
    assert_eq!(
        app.dispatch(run_action(&app)).unwrap_err().to_string(),
        ActionError::NotRunnable(command_id(&world)).to_string(),
        "a Run that is off asks for nothing"
    );
    assert!(
        world
            .borrow()
            .calls_of(OperationName::RunRequest)
            .is_empty()
    );

    // A file that isn't valid: Run is off with its state words.
    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.disabled = false;
        entry.core.disabled_at = None;
        entry.core.catalogue_state = CatalogueState::Invalid;
    }
    app.dispatch(Action::Refresh).unwrap();
    let run = row(&app).run.unwrap();
    assert!(run.action.is_none());
    assert_eq!(run.help, strings::WORDS_HAS_ERRORS);

    // An input with no default, which a run from the window can't give.
    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.catalogue_state = CatalogueState::Valid;
    }
    without_default(&world);
    app.dispatch(Action::Refresh).unwrap();
    let run = row(&app).run.unwrap();
    assert!(run.action.is_none());
    // A Stream Deck key gives no input, so only the agent and Raycast are named.
    assert_eq!(run.help, "Needs inputs: run it from your agent or Raycast");
    assert_eq!(
        run.hint.as_deref(),
        Some(strings::COMMANDS_WINDOW_NEEDS_INPUTS)
    );

    // Raycast can't take it either, so only the agent is named.
    {
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.raycast_refusal = Some(RaycastRefusal {
            reason: RaycastRefusalReason::Inputs,
            parameters: vec!["message".to_owned()],
        });
    }
    app.dispatch(Action::Refresh).unwrap();
    let run = row(&app).run.unwrap();
    assert!(run.action.is_none());
    assert_eq!(run.help, "Needs inputs: run it from your agent");
    assert_eq!(
        run.hint.as_deref(),
        Some(strings::COMMANDS_WINDOW_NEEDS_INPUTS_AGENT)
    );
}

/// A file that needs no approval runs from the window with no Touch ID, and a press that waits
/// for Touch ID turns every row's buttons off.
#[test]
fn a_file_without_approval_runs_and_a_waiting_press_turns_the_buttons_off() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, _) = held.command_mut();
        entry.core.needs_approval = Some(false);
        entry.core.approval = None;
    }
    let mut app = opened(&world);
    let row_now = row(&app);
    assert!(row_now.review.is_none());
    let run = row_now.run.unwrap();
    assert!(run.action.is_some());
    assert!(!run.touch_id);
    assert!(row_now.lifecycle.is_some());

    // Disabling and enabling take no Touch ID and Touch ID; Enable's dialog waiting turns the
    // window's buttons off.
    app.dispatch(row_now.lifecycle.unwrap().action.unwrap())
        .unwrap();
    let enable = row(&app).lifecycle.unwrap();
    app.dispatch(enable.action.unwrap()).unwrap();
    let window = app.state().commands_window.clone().unwrap();
    assert_eq!(window.stage, ApprovalStage::Authenticating);
    let waiting = &window.folders[0].rows[0];
    assert!(waiting.run.as_ref().unwrap().off);
    assert!(waiting.lifecycle.as_ref().unwrap().off);
    assert!(waiting.archive.as_ref().unwrap().off);
}

/// A file that needs no approval and sets `run: touch_id` asks for Touch ID on every run, which
/// its line and its Run say, as its source alone tells; its file read with `automatic`, it
/// runs without approval and without Touch ID.
#[test]
fn a_file_without_approval_that_asks_every_run_says_so() {
    let world = world();
    let id = command_id(&world);
    let touch_id = |revision: &str| {
        let mut source: CommandSourceResult =
            world.borrow().examples.result(OperationName::CommandSource);
        source.content = source
            .content
            .replacen("risk: low\n", "risk: low\nrun: touch_id\n", 1);
        source.full_file_revision = revision.to_owned();
        source
    };
    {
        let first = touch_id("sha256:first");
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Proposed);
        let (entry, _) = held.command_mut();
        entry.core.needs_approval = Some(false);
        entry.core.approval = None;
        entry.core.effective_policy = None;
        entry.core.full_file_revision = Some("sha256:first".to_owned());
        held.sources.insert(id.clone(), first);
    }
    let mut app = opened(&world);
    let shown = row(&app);
    assert_eq!(shown.line, strings::COMMANDS_WINDOW_TOUCH_ID);
    assert_eq!(shown.line, "Touch ID on every run");
    let run = shown.run.unwrap();
    assert!(run.action.is_some());
    assert!(run.touch_id, "its Run asks for Touch ID");
    assert_eq!(run.hint.as_deref(), Some(strings::ASKS_FOR_TOUCH_ID));

    // The file read once is not read again while it is unchanged.
    let reads = world.borrow().calls_of(OperationName::CommandSource).len();
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        world.borrow().calls_of(OperationName::CommandSource).len(),
        reads
    );

    // A new version that runs automatically is read again and runs without approval.
    {
        let mut automatic = touch_id("sha256:second");
        automatic.content = automatic.content.replacen("run: touch_id\n", "", 1);
        let mut held = world.borrow_mut();
        let (entry, _) = held.command_mut();
        entry.core.full_file_revision = Some("sha256:second".to_owned());
        held.sources.insert(id.clone(), automatic);
    }
    app.dispatch(Action::Refresh).unwrap();
    let shown = row(&app);
    assert_eq!(shown.line, strings::COMMANDS_WINDOW_WITHOUT_APPROVAL);
    let run = shown.run.unwrap();
    assert!(!run.touch_id);
    assert_eq!(run.hint, None);
}

/// Run asks for a run as the app with no input, so each takes its default, against the schema
/// the window shows. A run that starts at once opens nothing: it shows under Running in the
/// menu, and the Commands window stays open.
#[test]
fn run_asks_for_a_run_with_the_defaults_and_opens_nothing() {
    let world = world();
    approved_automatic(&world);
    world.borrow_mut().request_state = Some(RunState::Queued);
    let mut app = opened(&world);
    let schema = world.borrow().commands[0].core.schema_digest.clone();
    let press = run_action(&app);
    press_run(&mut app, press);
    let calls = world.borrow().calls_of(OperationName::RunRequest);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].params["command"], json!(command_id(&world)));
    assert_eq!(calls[0].params["inputs"], json!({}));
    assert_eq!(calls[0].params["expected_schema_digest"], json!(schema));
    assert!(calls[0].request_id.is_some());
    assert!(raised(&app).is_empty(), "nothing comes forward");
    assert!(app.state().decision_window.is_none());
    assert!(app.state().result_window.is_none());
    assert!(app.state().commands_window.is_some());
    assert!(world.borrow().challenges.is_empty());
}

/// A `touch_id` command's run waits for the person: its page opens in the decision window and
/// asks for Touch ID at once, as a Needs you row does, and the Commands window stays open
/// behind it. Cancelling there declines the run and leaves the Commands window as it was.
#[test]
fn run_of_a_touch_id_command_asks_on_its_page() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.request_state = Some(RunState::AwaitingConfirmation);
        held.request_waits = Some(support::Waits {
            policy: "confirm",
            target: serde_json::Value::Null,
            fingerprint: support::FINGERPRINT.to_owned(),
        });
    }
    let mut app = opened(&world);
    let run = row(&app).run.unwrap();
    assert!(run.touch_id);
    press_run(&mut app, run.action.unwrap());
    let decision = app
        .state()
        .decision_window
        .clone()
        .expect("the run's page opens");
    let run_id = world.borrow().pending.last().unwrap().run_id.clone();
    assert_eq!(decision.page.key, DecisionPage::Run { run_id });
    assert_eq!(raised(&app), [AppWindow::Decisions]);
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. })),
        "Touch ID is asked at once"
    );
    assert!(app.state().commands_window.is_some());
    app.dispatch(Action::CloseDecisions).unwrap();
    assert!(app.state().commands_window.is_some());
}

/// A refusal is the window's line, and the window stays open; the next press clears it.
#[test]
fn a_refused_run_is_the_windows_line() {
    let world = world();
    approved_automatic(&world);
    world.borrow_mut().request_state = Some(RunState::Queued);
    let mut app = opened(&world);
    let message = "Overcoil can\u{2019}t run commands while it is locked.".to_owned();
    world.borrow_mut().refusals.insert(
        "run.request".to_owned(),
        ProtocolError {
            code: "integrity_lockdown".to_owned(),
            message: message.clone(),
            field: None,
            spans: Vec::new(),
            diagnostics: Vec::new(),
            retryable: false,
            next_step: None,
            details: serde_json::Map::new(),
        },
    );
    let press = run_action(&app);
    press_run(&mut app, press);
    let window = app.state().commands_window.clone().expect("it stays open");
    assert_eq!(window.refusal, Some(message));
    assert!(app.state().decision_window.is_none());

    world.borrow_mut().refusals.clear();
    let press = run_action(&app);
    press_run(&mut app, press);
    assert_eq!(app.state().commands_window.clone().unwrap().refusal, None);
}

/// A version waiting for approval has Review and Archive, and neither Run nor Disable; Review
/// opens the decision window at its page, as its Needs you row does, and the Commands window
/// stays open.
#[test]
fn a_waiting_version_offers_review_in_place_of_run_and_disable() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::NeedsReview);
        let (entry, _) = held.command_mut();
        entry.core.needs_approval = Some(true);
    }
    let mut app = opened(&world);
    let row_now = row(&app);
    assert!(row_now.run.is_none());
    assert!(row_now.lifecycle.is_none());
    assert!(row_now.archive.is_some());
    let review = row_now.review.expect("Review");
    assert_eq!(review.label, strings::REVIEW);
    assert!(!review.touch_id);
    let page = DecisionPage::Command {
        command_id: command_id(&world),
    };
    let needs_you = support::waiting(&app)
        .into_iter()
        .find(|row| row.page == page)
        .expect("its Needs you row");
    assert_eq!(review.action, needs_you.open);
    app.dispatch(review.action).unwrap();
    assert_eq!(app.state().decision_window.clone().unwrap().page.key, page);
    assert!(app.state().commands_window.is_some());

    // A proposed version waits the same way.
    world.borrow_mut().set_review_state(ReviewState::Proposed);
    app.dispatch(Action::Refresh).unwrap();
    let row_now = row(&app);
    assert!(row_now.review.is_some());
    assert!(row_now.run.is_none() && row_now.lifecycle.is_none());
}

/// The window reads each file's inputs once and again only when the file changed, and only while
/// it is open.
#[test]
fn inputs_are_read_again_only_for_a_changed_file() {
    let world = world();
    approved_automatic(&world);
    let shows =
        |world: &Rc<RefCell<World>>| world.borrow().calls_of(OperationName::CommandShow).len();
    let mut app = refreshed(&world);
    app.dispatch(Action::Refresh).unwrap();
    let before = shows(&world);
    app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
    let opened_at = shows(&world);
    assert!(opened_at > before, "opening the window reads the inputs");
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        shows(&world),
        opened_at,
        "an unchanged file is not read again"
    );
    without_default(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert!(shows(&world) > opened_at);
    assert!(row(&app).run.unwrap().action.is_none());
}
