//! The decision window (`spec/design/core-screens.md`, the decision window; `flows.md`) against
//! the fake runtime and approval channel: it opens by itself when something new waits only while
//! the settings file lets it, which the fake world does and the default doesn't, pages
//! through everything waiting in its order (`needs_you_order.rs`), and each page's decision goes out on the approval
//! channel with the presence it needs. A command that needs no approval waits on no page;
//! closing the window decides nothing; a secret a waiting command names is asked for first, and
//! its value travels only in `set_secret`; a version's one tap records the run setting its file
//! says and every secret it names; Decline sends a note, the person's or the core's.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, ApprovalStage, DecisionBody, DecisionPage, DecisionWindowView, Effect,
    FactIcon, PresenceResult, RequestAnswer, RowTone, SecretInput, SettingsPane, StatusPart,
    TimeStyle, Timestamp, WaitingIcon, strings,
};
use overcoil_protocol::decisions::{PendingRequest, Requester, RunAnswer};
use overcoil_protocol::ops::{
    AuthoredEnv, ClientRequestKind, CommandSourceResult, EnvKind, FullDiskAccess, ReviewState,
    RunPolicy,
};
use overcoil_protocol::presence::PresenceMethod;
use serde_json::{Map, Value, json};
use support::{Core, ROOT_ID, World, core, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;
    use overcoil_app::core::Decision;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub const COMMAND: &str = "8730cfc7-f70a-4e48-b37f-bff7d321c5e0";
    pub const AGENT: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6d1";

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
        }
    }

    /// The example command, proposed and needing approval.
    pub fn proposed(world: &Rc<RefCell<World>>) {
        let mut world = world.borrow_mut();
        world.set_review_state(ReviewState::Proposed);
        let (entry, show) = world.command_mut();
        entry.core.needs_approval = Some(true);
        entry.core.approval = None;
        show.core.needs_approval = Some(true);
        show.core.approval = None;
    }

    /// The example command's file names a secret through `TOKEN`.
    pub fn naming_secret(world: &Rc<RefCell<World>>, slot: &str) {
        let mut world = world.borrow_mut();
        let (_, show) = world.command_mut();
        if let Some(authored) = show.authored.as_mut() {
            authored.env.push(AuthoredEnv {
                name: "TOKEN".to_owned(),
                kind: EnvKind::Secret,
                slot: Some(slot.to_owned()),
            });
        }
    }

    /// The example command's file names `profile` and declares `kinds`, a required parameter with
    /// no default, so the runtime refuses a preview that binds no inputs with `missing_input`.
    pub fn naming_profile_with_required_input(
        world: &std::rc::Rc<std::cell::RefCell<support::World>>,
        profile: &str,
    ) {
        let mut world = world.borrow_mut();
        world.refusals.insert(
            "run.preview".to_owned(),
            support::refusal("missing_input", "The input kinds is required."),
        );
        let (_, show) = world.command_mut();
        let authored = show.authored.as_mut().expect("the example is authored");
        authored.profiles.push(profile.to_owned());
        authored
            .params
            .push(serde_json::from_value(json!({"name": "kinds", "type": "text"})).unwrap());
    }

    /// The example command's file holds a daily schedule at 9:00, which the runtime lists with its
    /// next due instant.
    pub fn scheduled_daily(world: &Rc<RefCell<World>>) {
        source(world, |content| {
            content.replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nschedule:\n  - timing: {kind: daily, times: [\"09:00\"], time_zone: Europe/Belgrade}\n",
            )
        });
        let mut held = world.borrow_mut();
        let core = &mut held.schedules[0];
        core.command_id = COMMAND.to_owned();
        core.next_due_at = Some("2026-09-16T07:00:00.000Z".to_owned());
        let id = core.schedule_id.clone();
        let core = core.clone();
        let detail = held.schedule_details.get_mut(&id).unwrap();
        detail.core = core;
        detail.schedule.command_id = COMMAND.to_owned();
    }

    /// The example command's file with `edit` applied to its served source.
    pub fn source(world: &Rc<RefCell<World>>, edit: impl Fn(&str) -> String) {
        let mut world = world.borrow_mut();
        let example: CommandSourceResult = world
            .examples
            .result(overcoil_protocol::ops::OperationName::CommandSource);
        let content = edit(&example.content);
        world.sources.insert(
            COMMAND.to_owned(),
            CommandSourceResult { content, ..example },
        );
    }

    pub fn pending_request(id: &str, kind: ClientRequestKind, decision: Value) -> PendingRequest {
        PendingRequest {
            request_id: id.to_owned(),
            requester: Requester {
                principal_id: AGENT.to_owned(),
                name: "claude-code".to_owned(),
            },
            kind,
            decision: decision.as_object().cloned().unwrap_or_default(),
            created_at: "2026-09-13T07:30:00.000Z".to_owned(),
        }
    }

    /// A secret the store holds, by name.
    pub fn saved_secret(slot: &str) -> overcoil_protocol::ops::SecretEntry {
        overcoil_protocol::ops::SecretEntry {
            slot: slot.to_owned(),
            created_at: "2026-11-18T09:00:00.000Z".to_owned(),
            value_set_at: "2026-11-18T09:00:00.000Z".to_owned(),
            grants: Vec::new(),
            referenced_by: Vec::new(),
        }
    }

    /// Whether the window is closed.
    pub fn window_closed(app: &Core) -> bool {
        app.state().decision_window.is_none()
    }

    /// Whether the window closed itself in this snapshot, once nothing waited: no view, and the
    /// core's `CloseWindow` for it, which the shell closes it on.
    pub fn closed_itself(app: &Core) -> bool {
        window_closed(app)
            && app.state().effects.contains(&Effect::CloseWindow {
                window: overcoil_app::core::AppWindow::Decisions,
            })
    }

    pub fn window(app: &Core) -> DecisionWindowView {
        app.state()
            .decision_window
            .clone()
            .expect("the decision window is open")
    }

    pub fn page_of(app: &Core) -> overcoil_app::core::DecisionPageView {
        window(app).page
    }

    /// Sets the settings file's `app.decision_window_opens_itself` the runtime reports.
    pub fn opens_itself(world: &Rc<RefCell<World>>, on: bool) {
        world
            .borrow_mut()
            .runtime
            .settings
            .app
            .decision_window_opens_itself = on;
    }

    /// Whether the last action brought any window forward with the keyboard.
    pub fn raised_any(app: &Core) -> bool {
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RaiseWindow { .. }))
    }

    pub fn refreshed(world: &Rc<RefCell<World>>) -> Core {
        let mut app = core(world);
        app.dispatch(Action::Refresh).unwrap();
        app
    }

    pub fn decisions(world: &Rc<RefCell<World>>) -> Vec<Decision> {
        world
            .borrow()
            .decisions
            .iter()
            .map(|(decision, _)| decision.clone())
            .collect()
    }

    /// A run waiting for its confirmation, a second page beside the proposal.
    pub fn waiting_run(world: &Rc<RefCell<World>>) {
        world.borrow_mut().add_pending(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "confirm",
            Value::Null,
            json!({"message": "hello"}),
            json!(["/usr/bin/printf", "%s\n", "hello"]),
        );
    }

    /// Decides the page shown with no Touch ID: Decline with the core's note on a proposal, Cancel
    /// on a run.
    pub fn dismiss_shown(app: &mut Core) {
        let key = page_of(app).key;
        app.dispatch(Action::DismissDecision).unwrap();
        if matches!(key, DecisionPage::Command { .. }) {
            app.dispatch(Action::SendDecline).unwrap();
        }
    }

    pub fn no_straight_apostrophes(app: &Core) {
        let state = serde_json::to_value(app.state()).unwrap();
        let mut found = Vec::new();
        support::straight_apostrophes(&state["decision_window"], &mut found);
        assert!(found.is_empty(), "{found:?}");
    }
}

use helpers::*;
use overcoil_app::core::Decision;

fn page_stage(app: &Core) -> ApprovalStage {
    page_of(app).stage
}

/// A proposal that needs approval opens the window by itself at its review, and one tap with
/// Touch ID approves it with the run setting its file says, as `policies.json` records it.
#[test]
fn a_proposal_opens_the_window_and_one_tap_approves_its_run_setting() {
    let world = shared();
    proposed(&world);
    let mut app = refreshed(&world);
    let shown = window(&app);
    assert_eq!(shown.title, strings::NEEDS_YOU);
    // One page waits, so the pager shows nothing and the page is announced by its title.
    assert_eq!(shown.position, None);
    assert_eq!(shown.previous, None);
    assert_eq!(shown.next, None);
    let page = page_of(&app);
    assert_eq!(
        page.key,
        DecisionPage::Command {
            command_id: COMMAND.to_owned()
        }
    );
    assert_eq!(page.title, "Print a message");
    assert_eq!(page.announcement, "Print a message");
    assert_eq!(page.dismiss.label, strings::DECLINE);
    let decide = page.decide.clone().unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        (strings::APPROVE, true)
    );
    assert_eq!(
        decide.touch_id_label.as_deref(),
        Some(strings::ASKS_FOR_TOUCH_ID)
    );
    assert_eq!(page.footer, strings::APPROVE_FOOTER);
    let DecisionBody::Review { review } = &page.body else {
        panic!("a review page: {:?}", page.body);
    };
    let labels: Vec<&str> = review.facts.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            strings::FACT_RUNS,
            strings::FACT_FOLDER,
            strings::FACT_SCHEDULE,
            strings::FACT_EXAMPLES,
            strings::FACT_FILE
        ]
    );
    // Each fact the design marks leads with its glyph.
    let icons: Vec<Option<FactIcon>> = review.facts.iter().map(|row| row.icon).collect();
    assert_eq!(
        icons,
        [
            Some(FactIcon::Runs),
            Some(FactIcon::Folder),
            Some(FactIcon::Schedule),
            Some(FactIcon::Examples),
            Some(FactIcon::File)
        ]
    );
    // The menu's row for it shows a new version waiting, added with no client's name.
    assert_eq!(support::waiting(&app)[0].icon, WaitingIcon::New);
    assert_eq!(
        support::waiting(&app)[0].words,
        strings::ITEM_ADDED_TO_FOLDER
    );
    assert_eq!(
        page.asked[0],
        overcoil_app::core::StatusPart::Words {
            text: strings::proposed_new_command(None),
            tone: None
        }
    );
    assert_eq!(
        review.facts[0].values[0].text,
        strings::RUN_SETTING_AUTOMATIC_REVIEW
    );
    assert!(review.facts[0].values[0].chip);
    assert_eq!(review.facts[2].values[0].text, strings::SCHEDULE_NONE);
    // The home folder's top is a path, as the person writes it.
    assert_eq!(review.facts[1].values[0].text, "~");
    assert_eq!(review.facts_label, strings::DETAILS);
    assert!(review.run_block.is_some());
    no_straight_apostrophes(&app);

    app.dispatch(Action::Decide).unwrap();
    assert_eq!(page_stage(&app), ApprovalStage::Authenticating);
    assert_eq!(
        page_of(&app).waiting.as_deref(),
        Some(strings::WAITING_FOR_TOUCH_ID)
    );
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );
    let challenged = world.borrow().challenges.last().cloned().unwrap();
    let Decision::Admission(admission) = challenged else {
        panic!("an admission was challenged: {challenged:?}");
    };
    // `automatic` is recorded as `allow_scoped` with an `any_valid` scope.
    assert_eq!(admission.policy, RunPolicy::AllowScoped);
    assert_eq!(admission.scope, Some(overcoil_app::core::Scope::AnyValid));

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert!(matches!(sent, Decision::Admission(_)));
    assert!(assertion.is_some());
    // Nothing waits any more: the window closes itself.
    assert!(closed_itself(&app));
}

/// With two pages waiting, deciding one moves the window on to the other and leaves it open;
/// deciding the last closes it by itself, the one window that closes without the person
/// (`spec/design/visual-system.md`, the windows), and the timer's next read leaves it closed.
#[test]
fn deciding_one_of_two_moves_on_and_deciding_the_last_closes_the_window() {
    let world = shared();
    proposed(&world);
    waiting_run(&world);
    let mut app = refreshed(&world);
    assert_eq!(support::waiting(&app).len(), 2);
    let first = page_of(&app).key;

    dismiss_shown(&mut app);
    let second = page_of(&app).key;
    assert_ne!(second, first, "the window moves on to the other page");
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CloseWindow { .. })),
        "the window stays open while a page waits"
    );

    dismiss_shown(&mut app);
    assert!(closed_itself(&app), "the last decision closes the window");
    assert!(support::waiting(&app).is_empty());
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(window_closed(&app));
    assert!(app.state().effects.is_empty(), "{:?}", app.state().effects);
}

/// A page decided elsewhere, here approved while the window shows it, leaves the window: it moves
/// on to the page still waiting, and once the last page goes, here a run the runtime expired, the
/// window closes by itself on the timer's read. A request rejected in the Connections window does
/// the same (`connecting.rs`).
#[test]
fn a_page_resolved_elsewhere_closes_the_window_when_it_was_the_last() {
    let world = shared();
    proposed(&world);
    waiting_run(&world);
    let mut app = refreshed(&world);
    assert!(matches!(page_of(&app).key, DecisionPage::Command { .. }));
    world.borrow_mut().set_review_state(ReviewState::Approved);
    app.dispatch(Action::Refresh).unwrap();
    assert!(matches!(page_of(&app).key, DecisionPage::Run { .. }));

    world.borrow_mut().expire("run_01j8x4a0b2c4d6e8f0g2h4j6k9");
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(closed_itself(&app), "the runtime ended the last page");
}

/// Under the settings file's defaults, `app.decision_window_opens_itself` false with the menu bar
/// icon shown, nothing opens the window but the person: neither the launch's read nor the timer's
/// finds a page that opens it, however many join, and the menu lists each. A Needs you row opens
/// it, and a page that joins while it is open joins its pager without moving it.
#[test]
fn by_default_only_the_persons_click_opens_the_window() {
    let world = shared();
    opens_itself(&world, false);
    proposed(&world);
    let mut app = refreshed(&world);
    assert!(window_closed(&app), "the launch's read opens nothing");
    assert_eq!(support::waiting(&app).len(), 1);

    waiting_run(&world);
    for refresh in [Action::RefreshPending, Action::Refresh] {
        app.dispatch(refresh).unwrap();
        assert!(window_closed(&app));
        assert!(!raised_any(&app));
    }
    assert_eq!(support::waiting(&app).len(), 2);

    let row = support::waiting(&app)[0].clone();
    app.dispatch(row.open).unwrap();
    assert_eq!(page_of(&app).key, row.page);
    assert_eq!(window(&app).position.as_deref(), Some("1 of 2"));

    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k6",
        ClientRequestKind::StateReset,
        json!({"command_id": COMMAND}),
    )];
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(page_of(&app).key, row.page, "the page shown stays");
    assert!(
        window(&app)
            .position
            .is_some_and(|position| position.ends_with(" of 3"))
    );
    assert!(!raised_any(&app));
}

/// With `app.decision_window_opens_itself` true, each page no read listed before opens the window
/// by itself at that page, without the keyboard, once: closing it and reading again doesn't bring
/// it back, a page that waited before the setting was turned on never opens it, and a page that
/// joins while it is open joins the pager.
#[test]
fn with_the_setting_on_each_new_page_opens_the_window_once() {
    let world = shared();
    opens_itself(&world, false);
    proposed(&world);
    let mut app = refreshed(&world);
    assert!(window_closed(&app));

    // Turned on, the proposal already listed opens nothing.
    opens_itself(&world, true);
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(window_closed(&app), "a page seen before opens nothing");

    // A new run waiting opens it at its page, quietly.
    waiting_run(&world);
    app.dispatch(Action::RefreshPending).unwrap();
    let run = DecisionPage::Run {
        run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k9".to_owned(),
    };
    assert_eq!(page_of(&app).key, run);
    assert!(!raised_any(&app));

    // Closed, it stays closed while nothing new waits.
    app.dispatch(Action::CloseDecisions).unwrap();
    for refresh in [Action::RefreshPending, Action::Refresh] {
        app.dispatch(refresh).unwrap();
        assert!(window_closed(&app), "a page dismissed opens nothing again");
    }

    // Another new page opens it at that page, and one more while it is open joins the pager.
    let first = "req_01j8x3n1b3c5d7e9f1g3h5j7k6";
    world.borrow_mut().requests = vec![pending_request(
        first,
        ClientRequestKind::StateReset,
        json!({"command_id": COMMAND}),
    )];
    app.dispatch(Action::RefreshPending).unwrap();
    let request = DecisionPage::Request {
        request_id: first.to_owned(),
    };
    assert_eq!(page_of(&app).key, request);
    assert!(!raised_any(&app));
    world.borrow_mut().requests.push(pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k7",
        ClientRequestKind::GrantCapability,
        json!({"principal_id": AGENT, "capability": "runs.observe_scheduled"}),
    ));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(page_of(&app).key, request, "the page shown stays");
    assert!(
        window(&app)
            .position
            .is_some_and(|position| position.ends_with(" of 4"))
    );
}

/// With the menu bar icon hidden, nothing else shows that something waits, so a new page opens
/// the window by itself, quietly, whatever `app.decision_window_opens_itself` says.
#[test]
fn with_the_menu_bar_icon_hidden_a_new_page_always_opens_the_window() {
    let world = shared();
    opens_itself(&world, false);
    world.borrow_mut().runtime.settings.menu_bar.show = false;
    let mut app = refreshed(&world);
    assert!(window_closed(&app));
    proposed(&world);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        page_of(&app).key,
        DecisionPage::Command {
            command_id: COMMAND.to_owned()
        }
    );
    assert!(!raised_any(&app));
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(window_closed(&app), "a page seen opens nothing again");
}

/// With nothing waiting, Needs you opens no window, so the window never shows an empty state, and
/// a link to something answered meanwhile opens nothing either.
#[test]
fn opening_needs_you_with_nothing_waiting_opens_no_window() {
    let world = shared();
    let mut app = refreshed(&world);
    assert!(support::waiting(&app).is_empty());
    app.dispatch(Action::OpenDecisions { page: None }).unwrap();
    assert!(window_closed(&app));
    assert!(
        !app.state().effects.iter().any(|effect| matches!(
            effect,
            Effect::RaiseWindow { .. } | Effect::CloseWindow { .. }
        )),
        "{:?}",
        app.state().effects
    );
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/req_01j8x3n1b3c5d7e9f1g3h5j7k1".to_owned(),
    })
    .unwrap();
    assert!(window_closed(&app));
}

/// A command whose file works in a protected folder is one the runtime reports as needing
/// approval (`spec/policy/approval.md`, what the file fixes), so it waits under Needs you with its
/// folder on its page, the Commands window says its version waits, and one Touch ID approves it,
/// through the same paths as any proposal.
#[test]
fn a_command_working_in_a_protected_folder_waits_and_one_tap_approves_it() {
    let world = shared();
    proposed(&world);
    {
        let mut held = world.borrow_mut();
        let (_, show) = held.command_mut();
        if let Some(authored) = show.authored.as_mut() {
            authored.cwd = Some(overcoil_format::Cwd::Workspace {
                workspace: "home".to_owned(),
                path: "Documents/reports".to_owned(),
            });
        }
    }
    let mut app = refreshed(&world);
    assert_eq!(support::waiting(&app).len(), 1);
    let page = page_of(&app);
    assert_eq!(
        page.key,
        DecisionPage::Command {
            command_id: COMMAND.to_owned()
        }
    );
    let DecisionBody::Review { review } = &page.body else {
        panic!("a review page: {:?}", page.body);
    };
    let folder = review
        .facts
        .iter()
        .find(|row| row.label == strings::FACT_FOLDER)
        .expect("the folder is shown");
    assert_eq!(folder.values[0].text, "~/Documents/reports");

    app.dispatch(Action::from(
        overcoil_app::core::WindowAction::OpenCommandsWindow,
    ))
    .unwrap();
    let row = app.state().commands_window.clone().unwrap().folders[0].rows[0].clone();
    assert_eq!(row.line, strings::commands_window_waiting(1));
    assert!(row.attention);

    app.dispatch(Action::Decide).unwrap();
    assert_eq!(page_stage(&app), ApprovalStage::Authenticating);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    let Decision::Admission(admission) = sent else {
        panic!("an admission was sent: {sent:?}");
    };
    assert_eq!(admission.command_id, COMMAND);
    assert!(assertion.is_some(), "the tap carries presence");
}

/// A command that needs no approval waits on no page, and neither does a version the person
/// declined: the window stays closed.
#[test]
fn a_command_that_needs_no_approval_waits_on_no_page() {
    let world = shared();
    proposed(&world);
    world.borrow_mut().command_mut().0.core.needs_approval = Some(false);
    let app = refreshed(&world);
    assert_eq!(app.state().decision_window, None);
    assert!(support::waiting(&app).is_empty());

    let world = shared();
    proposed(&world);
    world.borrow_mut().set_review_state(ReviewState::Rejected);
    let app = refreshed(&world);
    assert_eq!(app.state().decision_window, None);
}

/// A file that schedules a command that asks for Touch ID on every run can't be approved: the
/// page says why in place of Approve, and pressing nothing sends anything.
#[test]
fn a_scheduled_touch_id_command_says_why_in_place_of_approve() {
    let world = shared();
    proposed(&world);
    source(&world, |text| {
        text.replace(
            "risk: low\n",
            "risk: low\nrun: touch_id\nschedule:\n  - timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}\n",
        )
    });
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.decide, None);
    assert_eq!(page.refusal.as_deref(), Some(strings::TOUCH_ID_SCHEDULED));
    let DecisionBody::Review { review } = &page.body else {
        panic!("a review page");
    };
    assert_eq!(
        review.facts[0].values[0].text,
        strings::RUN_SETTING_TOUCH_ID_REVIEW
    );
    assert!(app.dispatch(Action::Decide).is_err());
    assert!(world.borrow().challenges.is_empty());
}

/// A secret the waiting command names with nothing saved under it is asked for first; Save
/// takes Touch ID, and the value reaches the channel only through `set_secret`, with the
/// assertion. Then the command's review shows it saved, and the tap grants it.
#[test]
fn a_missing_secret_is_asked_for_before_the_review_and_saved_with_touch_id() {
    let world = shared();
    proposed(&world);
    naming_secret(&world, "slack_token");
    let mut app = refreshed(&world);
    let shown = window(&app);
    assert_eq!(shown.position.as_deref(), Some("1 of 2"));
    let page = page_of(&app);
    assert_eq!(
        page.key,
        DecisionPage::Secret {
            name: "slack_token".to_owned()
        }
    );
    assert_eq!(page.title, "Save a secret named slack_token");
    assert_eq!(page.dismiss.label, strings::NOT_NOW);
    let decide = page.decide.unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        (strings::SAVE, true)
    );
    let DecisionBody::Secret { secret } = &page.body else {
        panic!("a secret page");
    };
    assert_eq!(secret.note, strings::secret_note("slack_token"));
    assert_eq!(
        support::waiting(&app)[0].words,
        strings::item_needs_secret("slack_token")
    );
    assert_eq!(support::waiting(&app)[0].words, "Needs secret slack_token");

    app.dispatch(Action::Decide).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::SecretSet(slot)) if slot.slot == "slack_token"
    ));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(app.state().effects.contains(&Effect::SendSecretValue));
    assert!(
        world.borrow().keychain.is_empty(),
        "no value before set_secret"
    );
    app.set_secret(SecretInput::new("xoxb-fake-0e7a".to_owned()))
        .unwrap();
    assert_eq!(
        world
            .borrow()
            .keychain
            .get("slack_token")
            .map(String::as_str),
        Some("xoxb-fake-0e7a")
    );
    assert_eq!(world.borrow().secret_assertions, [true]);
    // The value is in no state.
    let state = serde_json::to_string(app.state()).unwrap();
    assert!(!state.contains("xoxb-fake-0e7a"));

    // The command's review is next, and the tap grants the secret by name.
    let page = page_of(&app);
    assert!(matches!(page.key, DecisionPage::Command { .. }));
    let DecisionBody::Review { review } = &page.body else {
        panic!("a review page");
    };
    let secret = review
        .facts
        .iter()
        .find(|row| row.label == strings::FACT_USES_SECRET)
        .unwrap();
    assert_eq!(secret.values[0].text, "slack_token");
    assert_eq!(
        secret.values[0].note.as_deref(),
        Some(strings::SECRET_SAVED)
    );
    assert_eq!(secret.values[0].note_tone, Some(RowTone::Done));
    app.dispatch(Action::Decide).unwrap();
    let Some(Decision::Admission(admission)) = world.borrow().challenges.last().cloned() else {
        panic!("an admission");
    };
    assert_eq!(admission.secret_grants.len(), 1);
    assert_eq!(admission.secret_grants[0].slot, "slack_token");
    assert_eq!(admission.secret_grants[0].variable, "TOKEN");
}

/// Not now sets a secret's page aside for this session: the review shows the name as not saved
/// yet, and the tap still grants it, so its runs end `secret_unavailable` until it is saved.
#[test]
fn not_now_sets_the_secret_aside_and_the_version_can_still_be_approved() {
    let world = shared();
    proposed(&world);
    naming_secret(&world, "slack_token");
    let mut app = refreshed(&world);
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(world.borrow().decisions.is_empty());
    let page = page_of(&app);
    assert!(matches!(page.key, DecisionPage::Command { .. }));
    assert_eq!(window(&app).position, None);
    let DecisionBody::Review { review } = &page.body else {
        panic!("a review page");
    };
    let secret = review
        .facts
        .iter()
        .find(|row| row.label == strings::FACT_USES_SECRET)
        .unwrap();
    assert_eq!(
        secret.values[0].note.as_deref(),
        Some(strings::SECRET_NOT_SAVED)
    );
    assert_eq!(secret.values[0].note_tone, Some(RowTone::Attention));
    app.dispatch(Action::Decide).unwrap();
    let Some(Decision::Admission(admission)) = world.borrow().challenges.last().cloned() else {
        panic!("an admission");
    };
    assert_eq!(admission.secret_grants[0].slot, "slack_token");
}

/// Decline asks for an optional note: one the person writes goes to the agent, and with none
/// the core says so, since the runtime takes no empty note. Back declines nothing.
#[test]
fn decline_sends_the_persons_note_or_the_cores() {
    for (written, sent) in [
        ("Use the staging token.", "Use the staging token."),
        ("   ", strings::DECLINE_NOTE_DEFAULT),
    ] {
        let world = shared();
        proposed(&world);
        let mut app = refreshed(&world);
        app.dispatch(Action::DismissDecision).unwrap();
        let note = page_of(&app).note.unwrap();
        assert_eq!(note.prompt, strings::DECLINE_NOTE_PROMPT);
        app.dispatch(Action::CancelDecline).unwrap();
        assert_eq!(page_of(&app).note, None);
        app.dispatch(Action::DismissDecision).unwrap();
        app.dispatch(Action::EditDeclineNote {
            text: written.to_owned(),
        })
        .unwrap();
        app.dispatch(Action::SendDecline).unwrap();
        let Some(Decision::Rejection(rejection)) = decisions(&world).last().cloned() else {
            panic!("a rejection");
        };
        assert_eq!(rejection.note, sent);
        assert_eq!(rejection.command_id, COMMAND);
        assert!(closed_itself(&app));
    }
}

/// A changed command names the version the tap records, and its footer says so.
#[test]
fn a_changed_command_names_the_version_its_tap_records() {
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.set_review_state(ReviewState::NeedsReview);
        let (entry, show) = world.command_mut();
        entry.core.needs_approval = Some(true);
        show.core.needs_approval = Some(true);
    }
    let app = refreshed(&world);
    let page = page_of(&app);
    let generation = world.borrow().shows[0]
        .core
        .approval
        .clone()
        .unwrap()
        .generation;
    assert_eq!(page.footer, strings::approve_version_footer(generation + 1));
    assert_eq!(support::waiting(&app)[0].icon, WaitingIcon::Changed);
    assert_eq!(
        support::waiting(&app)[0].words,
        strings::ITEM_CHANGED_IN_FOLDER
    );
    let DecisionBody::Changed { changed } = &page.body else {
        panic!("a changed page: {:?}", page.body);
    };
    assert_eq!(changed.changes_label, strings::WHAT_CHANGED);
    assert_eq!(
        (changed.removed_label.as_str(), changed.added_label.as_str()),
        (strings::DIFF_REMOVED, strings::DIFF_ADDED)
    );
    assert!(support::words_of(&changed.line).contains(&strings::until_approved(generation + 1)));
    no_straight_apostrophes(&app);
}

/// A grant request the window has no page for, such as one for running commands without
/// approval, which no client may ask for, is never shown on another grant's page, which would say
/// less than it allows: it waits, unanswered, and opens no page.
#[test]
fn a_grant_request_with_no_page_of_its_own_isnt_shown() {
    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k3",
        ClientRequestKind::GrantCapability,
        json!({"principal_id": AGENT, "capability": "runs.without_approval"}),
    )];
    let app = refreshed(&world);
    assert!(window_closed(&app), "no page opened");
}

/// A client's request for scheduled-runs access is a page that grants exactly that capability
/// with Touch ID, answering the request by its ID; Decline answers it with no note when the
/// person wrote none.
#[test]
fn a_scheduled_runs_request_is_allowed_with_touch_id_or_declined() {
    let world = shared();
    let grant = json!({"principal_id": AGENT, "capability": "runs.observe_scheduled"});
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k1",
        ClientRequestKind::GrantCapability,
        grant.clone(),
    )];
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.title, "Let Claude Code see scheduled runs?");
    let DecisionBody::Access { access } = &page.body else {
        panic!("an access page");
    };
    assert_eq!(access.can, [strings::ACCESS_CAN]);
    assert_eq!(access.cannot.len(), 3);
    let decide = page.decide.unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        (strings::ALLOW, true)
    );
    no_straight_apostrophes(&app);

    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert_eq!(
        sent,
        Decision::AnswerRequest(RequestAnswer {
            request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k1".to_owned(),
            kind: ClientRequestKind::GrantCapability,
            decision: grant.as_object().cloned().unwrap(),
            root_id: None,
        })
    );
    assert!(assertion.is_some());
    assert!(closed_itself(&app));

    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k2",
        ClientRequestKind::GrantCapability,
        grant,
    )];
    let mut app = refreshed(&world);
    app.dispatch(Action::DismissDecision).unwrap();
    app.dispatch(Action::SendDecline).unwrap();
    let Some(Decision::DeclineRequest(decline)) = decisions(&world).last().cloned() else {
        panic!("a decline");
    };
    assert_eq!(decline.note, None);
}

/// A state reset's request takes no Touch ID: its button sends at once.
#[test]
fn a_state_reset_request_needs_no_touch_id() {
    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k3",
        ClientRequestKind::StateReset,
        json!({"command_id": COMMAND}),
    )];
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.title, "Empty the saved state of Print a message?");
    assert!(!page.decide.unwrap().touch_id);
    app.dispatch(Action::Decide).unwrap();
    assert!(world.borrow().challenges.is_empty());
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert!(matches!(sent, Decision::AnswerRequest(_)));
    assert_eq!(assertion, None);
}

/// A folder request registers the folder with Touch ID, carrying back the root ID its challenge
/// drew; a retention request lists each limit it sets.
#[test]
fn folder_and_retention_requests_say_what_they_change() {
    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k4",
        ClientRequestKind::RegisterRoot,
        json!({"name": "scripts", "path": "/Users/person/Projects/scripts", "create": true}),
    )];
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(
        page.title,
        strings::folder_request_title("/Users/person/Projects/scripts")
    );
    let DecisionBody::Request { request } = &page.body else {
        panic!("a request page");
    };
    assert_eq!(request.facts[0].label, strings::FACT_FOLDER);
    assert_eq!(
        request.facts[0].values[0].note.as_deref(),
        Some(strings::FOLDER_CREATES_IT)
    );
    assert_eq!(request.facts[1].values[0].text, "scripts");
    let decide = page.decide.unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        (strings::ADD_FOLDER_DECIDE, true)
    );
    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let Some(Decision::AnswerRequest(answer)) = decisions(&world).last().cloned() else {
        panic!("an answer");
    };
    assert_eq!(answer.root_id.as_deref(), Some(ROOT_ID));

    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k5",
        ClientRequestKind::Retention,
        json!({"artifact_budget_bytes": null, "artifact_max_age_ms": null, "command_id": null,
               "metadata_only": false, "run_max_age_ms": 2_592_000_000_u64,
               "run_max_count": 50, "run_max_output_bytes": null}),
    )];
    let app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.title, strings::RETENTION_REQUEST_TITLE);
    let DecisionBody::Request { request } = &page.body else {
        panic!("a request page");
    };
    let rows: Vec<(String, String)> = request
        .facts
        .iter()
        .map(|row| (row.label.clone(), row.values[0].text.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                strings::RETENTION_RUNS_KEPT.to_owned(),
                "the last 50 runs".to_owned()
            ),
            (strings::RETENTION_KEPT_FOR.to_owned(), "30 days".to_owned()),
        ]
    );
    assert_eq!(
        request.facts_label.as_deref(),
        Some(strings::RETENTION_NEW_LIMITS)
    );
    assert_eq!(page.footer, strings::RETENTION_REQUEST_FOOTER);
    assert!(page.decide.unwrap().touch_id);
    no_straight_apostrophes(&app);
}

/// A waiting run's page shows its inputs and what will run, and Run takes Touch ID bound to that
/// run and fingerprint; Cancel declines it with none.
#[test]
fn a_run_page_confirms_with_touch_id_and_cancel_declines() {
    let world = shared();
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "confirm",
        Value::Null,
        json!({"message": "hello"}),
        json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(
        page.asked[0],
        overcoil_app::core::StatusPart::Words {
            text: strings::run_asked_by("Claude Code"),
            tone: None
        }
    );
    assert_eq!(page.footer, strings::RUN_ONCE_MENU);
    let DecisionBody::Run { run } = &page.body else {
        panic!("a run page");
    };
    assert_eq!(run.line, strings::RUN_ASKS_EVERY_TIME);
    assert_eq!(run.inputs[0].values[0].text, "hello");
    assert_eq!(run.inputs_label, strings::RUN_INPUTS);
    // The program once, though the argument list begins with it, and the line feed escaped.
    assert_eq!(run.will_run, "/usr/bin/printf %s\\x0a hello");
    app.dispatch(Action::Decide).unwrap();
    assert!(matches!(
        world.borrow().challenges.last(),
        Some(Decision::ConfirmRun(choice)) if choice.run_id == "run_01j8x4a0b2c4d6e8f0g2h4j6k9"
    ));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let answer = world.borrow().answers.last().cloned().unwrap();
    assert_eq!(answer.answer, RunAnswer::Confirm);
    assert!(answer.presence.is_some());

    let world = shared();
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6m0",
        "confirm",
        Value::Null,
        json!({"message": "hello"}),
        json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    let mut app = refreshed(&world);
    assert_eq!(page_of(&app).dismiss.label, strings::CANCEL);
    app.dispatch(Action::DismissDecision).unwrap();
    let answer = world.borrow().answers.last().cloned().unwrap();
    assert_eq!(answer.answer, RunAnswer::Decline);
    assert_eq!(answer.presence, None);
}

/// A run whose confirmation expired, or whose invocation changed after its page showed it, runs
/// nothing: the runtime refuses the answer, the page says it won't run, and Run sends nothing more.
#[test]
fn an_expired_or_changed_confirmation_runs_nothing() {
    const RUN: &str = "run_01j8x4a0b2c4d6e8f0g2h4j6k9";
    for change in ["expired", "changed"] {
        let world = shared();
        world.borrow_mut().add_pending(
            RUN,
            "confirm",
            Value::Null,
            json!({"message": "hello"}),
            json!(["/usr/bin/printf", "%s\n", "hello"]),
        );
        let mut app = refreshed(&world);
        assert!(matches!(page_of(&app).body, DecisionBody::Run { .. }));
        {
            let mut held = world.borrow_mut();
            match change {
                // The runtime ended it after the page showed it.
                "expired" => held.expire(RUN),
                // What it would run changed after the page showed it.
                _ => {
                    held.pending[0].invocation_fingerprint =
                        "1111111111111111111111111111111111111111111111111111111111111111"
                            .to_owned();
                }
            }
        }
        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        let DecisionBody::Run { run } = page_of(&app).body else {
            panic!("{change}: the run's page stays to say why");
        };
        assert_eq!(run.ended.as_deref(), Some(strings::RUN_EXPIRED), "{change}");
        assert_eq!(
            world.borrow().runs[RUN].state,
            overcoil_protocol::ops::RunState::Rejected,
            "{change}: nothing runs"
        );
        let answers = world.borrow().answers.len();
        assert!(app.dispatch(Action::Decide).is_err(), "{change}");
        assert_eq!(world.borrow().answers.len(), answers, "{change}");
    }
}

/// An opened waiting step's run inside its step's grant is answered under `automatic`, as
/// `run.pending` reports it: its page says it runs automatically, and Run confirms it with no
/// Touch ID and no assertion.
#[test]
fn an_automatic_step_run_is_confirmed_without_touch_id() {
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.add_flow_pending("run_01j8x4a0b2c4d6e8f0g2h4j6k9", false);
        world.pending[0].run_setting = overcoil_format::RunSetting::Automatic;
    }
    let mut app = refreshed(&world);
    let page = page_of(&app);
    let DecisionBody::Run { run } = &page.body else {
        panic!("a run page");
    };
    assert_eq!(run.line, strings::RUNS_AUTOMATICALLY);
    let decide = page.decide.clone().unwrap();
    assert!(!decide.touch_id);
    assert_eq!(decide.touch_id_label, None);
    app.dispatch(Action::Decide).unwrap();
    assert!(world.borrow().challenges.is_empty());
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );
    let answer = world.borrow().answers.last().cloned().unwrap();
    assert_eq!(answer.run_id, "run_01j8x4a0b2c4d6e8f0g2h4j6k9");
    assert_eq!(answer.answer, RunAnswer::Confirm);
    assert_eq!(answer.presence, None);

    // The same step run under `touch_id` still asks.
    let world = shared();
    world
        .borrow_mut()
        .add_flow_pending("run_01j8x4a0b2c4d6e8f0g2h4j6m0", false);
    let mut app = refreshed(&world);
    assert!(page_of(&app).decide.unwrap().touch_id);
    app.dispatch(Action::Decide).unwrap();
    assert!(world.borrow().answers.is_empty());
    assert_eq!(world.borrow().challenges.len(), 1);
}

/// The pager moves between pages oldest first; closing the window decides nothing, and only a
/// page that wasn't waiting before opens it again.
#[test]
fn the_pager_moves_oldest_first_and_closing_decides_nothing() {
    let world = shared();
    proposed(&world);
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k6",
        ClientRequestKind::StateReset,
        json!({"command_id": COMMAND}),
    )];
    let mut app = refreshed(&world);
    let shown = window(&app);
    assert_eq!(shown.position.as_deref(), Some("1 of 2"));
    // The request was made before the command's file was written.
    assert!(matches!(page_of(&app).key, DecisionPage::Request { .. }));
    let next = shown.next.clone().unwrap();
    app.dispatch(next).unwrap();
    let shown = window(&app);
    assert_eq!(shown.position.as_deref(), Some("2 of 2"));
    assert!(shown.next.is_none());
    assert!(matches!(page_of(&app).key, DecisionPage::Command { .. }));
    assert_eq!(
        page_of(&app).announcement,
        strings::decision_announcement(Some("2 of 2"), "Print a message")
    );

    app.dispatch(Action::CloseDecisions).unwrap();
    assert_eq!(app.state().decision_window, None);
    assert!(world.borrow().decisions.is_empty());
    assert_eq!(support::waiting(&app).len(), 2);
    // A refresh with nothing new leaves it closed.
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(app.state().decision_window, None);
    // A new page opens it at that page.
    world.borrow_mut().requests.push(pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k7",
        ClientRequestKind::GrantCapability,
        json!({"principal_id": AGENT, "capability": "runs.observe_scheduled"}),
    ));
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        page_of(&app).key,
        DecisionPage::Request {
            request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k7".to_owned()
        }
    );
    // A Needs you row opens the window at its page.
    app.dispatch(Action::CloseDecisions).unwrap();
    let row = support::waiting(&app)[0].clone();
    app.dispatch(row.open).unwrap();
    assert_eq!(page_of(&app).key, row.page);
    // A page that doesn't wait can't be shown.
    assert!(matches!(
        app.dispatch(Action::ShowDecision {
            page: DecisionPage::Secret {
                name: "absent".to_owned()
            }
        }),
        Err(ActionError::UnknownDecision(_))
    ));
}

/// A cancelled dialog sends nothing and leaves the page waiting; the pager holds still while the
/// dialog is up.
#[test]
fn a_cancelled_dialog_sends_nothing() {
    let world = shared();
    proposed(&world);
    let mut app = refreshed(&world);
    app.dispatch(Action::Decide).unwrap();
    let token = support::ask(&app);
    assert!(matches!(
        app.dispatch(Action::DismissDecision),
        Err(ActionError::ApprovalInProgress)
    ));
    app.dispatch(Action::PresenceCancelled { token }).unwrap();
    assert_eq!(page_stage(&app), ApprovalStage::Deciding);
    assert!(world.borrow().decisions.is_empty());
    assert!(page_of(&app).decide.unwrap().enabled);
}

/// A client asking to connect is a page: Connect takes Touch ID and enrolls it with its kind's
/// set; Decline rejects the request.
#[test]
fn a_connection_is_a_page() {
    let world = shared();
    let mut enrollment: overcoil_protocol::decisions::PendingEnrollment =
        serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7k9",
            "principal_id": AGENT,
            "name": "claude-code",
            "kind": "mcp",
            "display_name": "Claude Code",
            "client_version": "1.0",
            "claimed_info": {},
            "pairing_code": "123-456",
            "proposed_capabilities": ["catalogue.read", "proposals.write", "runs.request"],
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap();
    enrollment.claimed_info = Map::new();
    world.borrow_mut().pending_enrollments = vec![enrollment];
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.title, strings::connect_title("Claude Code"));
    let DecisionBody::Connect { connect } = &page.body else {
        panic!("a connect page");
    };
    assert_eq!(connect.line, strings::CONNECT_GIVES_AGENT);
    // The client began the request, so the person matches its pairing code
    // (`spec/protocol/principals.md`, enrollment).
    let code = connect
        .code
        .as_ref()
        .expect("a client-begun request shows its code");
    assert_eq!(code.line, "Check that Claude Code shows this code.");
    assert_eq!(code.code, "123-456");
    assert!(
        connect
            .can
            .iter()
            .any(|line| line == strings::CAPABILITY_RUNS_REQUEST)
    );
    assert_eq!(connect.cannot.len(), 2);
    no_straight_apostrophes(&app);
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some(Decision::RejectClient(reject)) if reject.enrollment_id == "enr_01j8x3n1b3c5d7e9f1g3h5j7k9"
    ));
}

/// Raycast reaches only the commands on its button, so its connect page says so of
/// `runs.request` rather than offering every approved command.
#[test]
fn a_raycast_connection_reads_runs_request_as_its_button() {
    let world = shared();
    let enrollment: overcoil_protocol::decisions::PendingEnrollment =
        serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7m0",
            "principal_id": AGENT,
            "name": "raycast",
            "kind": "raycast",
            "display_name": "Raycast",
            "client_version": "1.0",
            "claimed_info": {},
            "pairing_code": "123-456",
            "proposed_capabilities": ["catalogue.read", "runs.request", "runs.observe_own"],
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap();
    world.borrow_mut().pending_enrollments = vec![enrollment];
    let app = refreshed(&world);
    let DecisionBody::Connect { connect } = &page_of(&app).body else {
        panic!("a connect page");
    };
    assert!(
        connect
            .can
            .contains(&strings::CAPABILITY_RUNS_REQUEST_BUTTON.to_owned())
    );
    assert!(
        !connect
            .can
            .contains(&strings::CAPABILITY_RUNS_REQUEST.to_owned())
    );
}

/// A link's item opens the surface for it: a waiting run its decision page, a run that ended its
/// result, missing Full Disk Access System Settings at that pane with the panel to drag Overcoil
/// in; a link that names no item is refused and opens nothing.
#[test]
fn a_link_opens_the_surface_its_item_names() {
    let world = shared();
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "confirm",
        Value::Null,
        json!({"message": "hello"}),
        json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    let mut app = refreshed(&world);
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6k9".to_owned(),
    })
    .unwrap();
    assert!(matches!(page_of(&app).body, DecisionBody::Run { .. }));
    assert!(app.state().result_window.is_none());

    let world = shared();
    let ended = world.borrow().runs.keys().next().unwrap().clone();
    let mut app = refreshed(&world);
    app.dispatch(Action::OpenItem {
        url: format!("overcoil://item/{ended}"),
    })
    .unwrap();
    let result = app.state().result_window.clone().expect("the result opens");
    assert_eq!(result.run_id, ended);

    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Missing;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/full-disk-access".to_owned(),
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::OpenSystemSettings {
            pane: SettingsPane::FullDiskAccess
        }]
    );
    assert!(app.state().disk_access_helper.is_some());
    assert_eq!(app.state().setup, None, "setup stays closed");

    let before = app.state().clone();
    assert!(matches!(
        app.dispatch(Action::OpenItem {
            url: "overcoil://approve/everything".to_owned(),
        }),
        Err(ActionError::UnknownItemUrl)
    ));
    assert_eq!(app.state().result_window, before.result_window);
}

/// A flow's link opens that flow's own page: its waiting step, or its offer, even with another
/// page waiting before it.
#[test]
fn a_flows_link_opens_its_own_waiting_step_or_offer() {
    use support::flows;
    for listed in [flows::waiting_step(), flows::offer()] {
        let world = flows::world(vec![listed.clone()]);
        {
            let mut held = world.borrow_mut();
            flows::list_flow(&mut held);
            held.add_pending(
                "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
                "confirm",
                Value::Null,
                json!({"message": "hello"}),
                json!(["/usr/bin/printf", "%s\n", "hello"]),
            );
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).unwrap();
        app.dispatch(Action::OpenDecisions { page: None }).unwrap();
        let first = page_of(&app).key;
        assert!(
            matches!(first, DecisionPage::Run { .. }),
            "another page waits first: {first:?}"
        );
        app.dispatch(Action::CloseDecisions).unwrap();

        app.dispatch(Action::OpenItem {
            url: format!("overcoil://item/flow.{}", flows::FLOW_RUN),
        })
        .unwrap();
        let key = page_of(&app).key;
        match &listed.offer_id {
            Some(offer_id) => assert!(
                matches!(&key, DecisionPage::Offer { offer_id: shown } if shown == offer_id),
                "{key:?}"
            ),
            None => assert!(
                matches!(&key, DecisionPage::Step { run_id, .. } if run_id == flows::FLOW_RUN),
                "{key:?}"
            ),
        }
        assert!(
            world.borrow().decisions.is_empty(),
            "a link decides nothing"
        );
    }
}

/// A request to import secrets as the canvas's "Decision Secret Import" draws it: who asked,
/// the title naming the count and the file, the file under the home folder, each name with its
/// key or the whole file, and the replace marker for a name already saved; Save takes Touch ID
/// and answers the request with exactly its decision, and Decline opens the note.
#[test]
fn an_import_is_a_page_saved_with_touch_id() {
    let world = shared();
    let home = support::SAMPLE_HOME;
    let import = json!({"file": format!("{home}/Documents/Code/wonder-core/secrets.yaml"), "entries": [
        {"slot": "langfuse_public_key", "key": "LANGFUSE_PUBLIC_KEY"},
        {"slot": "langfuse_secret_key", "key": "LANGFUSE_SECRET_KEY"},
        {"slot": "posthog_personal_api_key", "whole_file": true},
    ]});
    {
        let mut world = world.borrow_mut();
        world.requests = vec![pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k9",
            ClientRequestKind::SecretImport,
            import.clone(),
        )];
        world.secrets = vec![saved_secret("posthog_personal_api_key")];
    }
    let mut app = support::core_at_home(&world);
    app.dispatch(Action::Refresh).unwrap();
    let page = page_of(&app);
    assert_eq!(page.title, "Save 3 secrets from secrets.yaml?");
    assert_eq!(support::words_of(&page.asked), "Claude Code asked · ");
    let DecisionBody::Secrets { secrets } = &page.body else {
        panic!("a secrets page");
    };
    assert_eq!(
        secrets.line,
        "Overcoil copies each value into your Keychain and doesn\u{2019}t show them to Claude Code. Low-risk commands can use them without asking you."
    );
    assert_eq!(
        (
            secrets.from_label.as_str(),
            secrets.from.as_str(),
            secrets.from_code
        ),
        ("From", "~/Documents/Code/wonder-core/secrets.yaml", true)
    );
    assert_eq!(secrets.copied_from_label.as_deref(), Some("Copied from"));
    let rows: Vec<(&str, Option<&str>, bool, Option<&str>)> = secrets
        .rows
        .iter()
        .map(|row| {
            (
                row.slot.as_str(),
                row.key.as_deref(),
                row.key_code,
                row.note.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "langfuse_public_key",
                Some("LANGFUSE_PUBLIC_KEY"),
                true,
                None
            ),
            (
                "langfuse_secret_key",
                Some("LANGFUSE_SECRET_KEY"),
                true,
                None
            ),
            (
                "posthog_personal_api_key",
                Some("whole file"),
                false,
                Some("Replaces the saved value")
            ),
        ]
    );
    assert!(!secrets.done);
    assert!(secrets.rows.iter().all(|row| row.saved.is_none()));
    assert_eq!(page.footer, strings::SECRETS_FOOTER);
    let decide = page.decide.clone().unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        ("Save secrets", true)
    );
    assert_eq!(page.dismiss.label, strings::DECLINE);
    no_straight_apostrophes(&app);

    app.dispatch(Action::Decide).unwrap();
    assert_eq!(world.borrow().challenges.len(), 1);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert_eq!(
        sent,
        overcoil_app::core::Decision::AnswerRequest(RequestAnswer {
            request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            kind: ClientRequestKind::SecretImport,
            decision: import.as_object().cloned().unwrap(),
            root_id: None,
        })
    );
    assert!(assertion.is_some());
    assert!(closed_itself(&app));

    // Decline opens the note and sends it.
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7ka",
        ClientRequestKind::SecretImport,
        json!({"file": "/tmp/fake.env", "entries": [{"slot": "fake_slot", "key": "FAKE"}]}),
    )];
    let mut app = refreshed(&world);
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(page_of(&app).note.is_some());
    app.dispatch(Action::SendDecline).unwrap();
    assert!(matches!(
        decisions(&world).last(),
        Some(overcoil_app::core::Decision::DeclineRequest(_))
    ));
}

/// One entry takes the singular words: "Save 1 secret from …?", its value and "Save secret".
#[test]
fn an_import_of_one_secret_says_it_once() {
    let world = shared();
    world.borrow_mut().requests = vec![pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k9",
        ClientRequestKind::SecretImport,
        json!({"file": "/tmp/token.env", "entries": [{"slot": "fake_token", "key": "TOKEN"}]}),
    )];
    let app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.title, "Save 1 secret from token.env?");
    let DecisionBody::Secrets { secrets } = &page.body else {
        panic!("a secrets page");
    };
    assert_eq!(
        secrets.line,
        "Overcoil copies the value into your Keychain and doesn\u{2019}t show it to Claude Code. Low-risk commands can use it without asking you."
    );
    assert_eq!(page.footer, strings::SECRET_SAVE_FOOTER);
    assert_eq!(page.decide.unwrap().label, "Save secret");
}

/// After the touch, an import that left an entry unsaved stays as the canvas's "Decision Secret
/// Import Partly Saved" draws it: what was saved of how many, each entry not saved with why in
/// the failure tone, and Done alone, which closes it and decides nothing more.
#[test]
fn an_import_that_saved_some_entries_says_which_until_done() {
    use overcoil_protocol::decisions::{SecretImportFailure, SecretImportReason};
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.requests = vec![pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k9",
            ClientRequestKind::SecretImport,
            json!({"file": "/tmp/secrets.yaml", "entries": [
                {"slot": "langfuse_public_key", "key": "LANGFUSE_PUBLIC_KEY"},
                {"slot": "langfuse_secret_key", "key": "LANGFUSE_SECRET_KEY"},
                {"slot": "posthog_personal_api_key", "key": "POSTHOG_API_KEY"},
            ]}),
        )];
        world.import_failures = vec![SecretImportFailure {
            entry: 2,
            slot: "posthog_personal_api_key".to_owned(),
            reason: SecretImportReason::KeyNotFound,
        }];
    }
    let mut app = refreshed(&world);
    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let sent = decisions(&world).len();
    let page = page_of(&app);
    assert_eq!(page.title, "Saved 2 of 3 secrets from secrets.yaml");
    let DecisionBody::Secrets { secrets } = &page.body else {
        panic!("a secrets page");
    };
    assert_eq!(
        secrets.line,
        "One couldn\u{2019}t be saved. Fix the file and ask again to add it; the other two are ready for your commands."
    );
    assert!(secrets.done);
    let last = &secrets.rows[2];
    assert_eq!(
        last.note.as_deref(),
        Some("Not saved: the key isn\u{2019}t in the file")
    );
    assert_eq!(last.note_tone, Some(overcoil_app::core::RowTone::Failing));
    assert!(secrets.rows[..2].iter().all(|row| row.note.is_none()));
    let saved: Vec<Option<bool>> = secrets.rows.iter().map(|row| row.saved).collect();
    assert_eq!(saved, [Some(true), Some(true), Some(false)]);
    assert_eq!(page.dismiss.label, strings::DONE);
    assert!(page.decide.is_none());
    no_straight_apostrophes(&app);

    app.dispatch(Action::DismissDecision).unwrap();
    assert!(closed_itself(&app));
    assert_eq!(decisions(&world).len(), sent, "Done decides nothing");
}

/// Every reason an entry isn't saved has its own plain words, none quoting a value.
#[test]
fn every_unsaved_reason_has_its_words() {
    use overcoil_protocol::decisions::SecretImportReason;
    let mut seen = std::collections::BTreeSet::new();
    for reason in SecretImportReason::ALL {
        let words = strings::secret_not_saved(*reason);
        assert!(words.starts_with("Not saved: "), "{words}");
        assert!(!words.contains('\''), "{words}");
        assert!(seen.insert(words), "{reason:?}");
    }
    assert_eq!(
        strings::secret_import_saved_line(2, 1),
        "Two couldn\u{2019}t be saved. Fix the file and ask again to add them; the other one is ready for your commands."
    );
}

/// A value typed into the command line as the canvas's "Decision Secret Typed" draws it:
/// "Terminal asked", where it comes from, the one name with no key, and Save secret with Touch
/// ID, which answers the request and never carries a value.
#[test]
fn a_typed_value_is_a_page_saved_with_touch_id() {
    let world = shared();
    let mut typed = pending_request(
        "req_01j8x3n1b3c5d7e9f1g3h5j7k9",
        ClientRequestKind::SecretAdd,
        json!({"slot": "openai_api_key"}),
    );
    typed.requester.name = "cli".to_owned();
    world.borrow_mut().requests = vec![typed];
    let app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(support::words_of(&page.asked), "Terminal asked · ");
    assert_eq!(page.title, "Save 1 secret from the command line?");
    let DecisionBody::Secrets { secrets } = &page.body else {
        panic!("a secrets page");
    };
    assert_eq!(
        secrets.line,
        "Overcoil saves the value into your Keychain. Nothing else keeps it. Low-risk commands can use it without asking you."
    );
    assert_eq!(
        (secrets.from.as_str(), secrets.from_code),
        ("Entered on the command line", false)
    );
    assert_eq!(secrets.copied_from_label, None);
    assert_eq!(secrets.rows.len(), 1);
    assert_eq!(secrets.rows[0].slot, "openai_api_key");
    assert_eq!(secrets.rows[0].key, None);
    assert_eq!(page.footer, strings::SECRET_SAVE_FOOTER);
    let decide = page.decide.clone().unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        ("Save secret", true)
    );

    // A name already saved says it is replaced.
    world.borrow_mut().secrets = vec![saved_secret("openai_api_key")];
    let mut app = refreshed(&world);
    let DecisionBody::Secrets { secrets } = page_of(&app).body else {
        panic!("a secrets page");
    };
    assert_eq!(
        secrets.rows[0].note.as_deref(),
        Some("Replaces the saved value")
    );
    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert_eq!(
        sent,
        overcoil_app::core::Decision::AnswerRequest(RequestAnswer {
            request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            kind: ClientRequestKind::SecretAdd,
            decision: json!({"slot": "openai_api_key"})
                .as_object()
                .cloned()
                .unwrap(),
            root_id: None,
        })
    );
    assert!(assertion.is_some());
    drop(app);
}

/// An instant less than a minute past reads "just now", as the typed value's page says who
/// asked; later and earlier ones keep their spans.
#[test]
fn a_moment_ago_reads_just_now() {
    assert_eq!(strings::relative_words(0), "just now");
    assert_eq!(strings::relative_words(-59), "just now");
    assert_eq!(strings::relative_words(-60), "1 min ago");
    assert_eq!(strings::relative_words(30), "in 30 s");
}

/// Whether the last action asked the shell for Touch ID.
fn asks_touch_id(app: &Core) -> bool {
    app.state()
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
}

/// A proposal that names a profile and has a required parameter with no default asks for Touch
/// ID, and its approval names the profile at the revision the page read with `profile.show`,
/// never a preview's: the review binds no inputs, so the runtime refuses that preview.
#[test]
fn a_command_with_a_profile_and_a_required_input_is_approved_with_its_profile_revision() {
    let world = shared();
    proposed(&world);
    naming_profile_with_required_input(&world, "node-tools");
    world
        .borrow_mut()
        .store_profile("node-tools", 3, json!({"path": ["~/.local/bin"]}), &[]);
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.refusal, None);
    assert!(page.decide.as_ref().is_some_and(|decide| decide.enabled));
    assert!(
        world
            .borrow()
            .calls_of(overcoil_protocol::ops::OperationName::RunPreview)
            .is_empty(),
        "the review reads no preview"
    );

    app.dispatch(Action::Decide).unwrap();
    assert_eq!(page_stage(&app), ApprovalStage::Authenticating);
    assert!(asks_touch_id(&app));
    let read = vec![overcoil_protocol::ops::ProfileUse {
        name: "node-tools".to_owned(),
        revision: 3,
    }];
    let Some(Decision::Admission(challenged)) = world.borrow().challenges.last().cloned() else {
        panic!("an admission was challenged");
    };
    assert_eq!(challenged.profiles, read);

    // A profile changed after the page was read changes nothing the tap sends: the runtime
    // refuses a revision no longer in force, so the approval never names one the page didn't.
    world
        .borrow_mut()
        .store_profile("node-tools", 4, json!({"path": ["~/bin"]}), &[]);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    let Decision::Admission(sent) = sent else {
        panic!("an admission was sent: {sent:?}");
    };
    assert_eq!(sent.profiles, read);
    assert_eq!(sent, challenged);
    assert!(assertion.is_some());
}

/// A file that names a profile neither saved nor shipped has no revision to approve: the page
/// offers no Approve and says why, and a press anyway asks for no Touch ID and leaves the page
/// refused with that sentence, never silent.
#[test]
fn a_command_whose_admission_cant_be_built_says_why_in_place_of_approve() {
    let world = shared();
    proposed(&world);
    naming_profile_with_required_input(&world, "nowhere");
    let mut app = refreshed(&world);
    let sentence = strings::profile_missing("nowhere");
    let page = page_of(&app);
    assert_eq!(page.decide, None);
    assert_eq!(page.refusal.as_deref(), Some(sentence.as_str()));
    assert_eq!(page.stage, ApprovalStage::Deciding);
    no_straight_apostrophes(&app);

    assert!(matches!(
        app.dispatch(Action::Decide),
        Err(ActionError::DecisionIncomplete(_))
    ));
    assert!(!asks_touch_id(&app));
    assert!(world.borrow().challenges.is_empty());
    let page = page_of(&app);
    assert_eq!(
        page.stage,
        ApprovalStage::Failed {
            cause: overcoil_app::core::FailureCause::NoChallenge,
            message: sentence.clone(),
        }
    );
    assert_eq!(page.decide, None);
    assert_eq!(page.refusal.as_deref(), Some(sentence.as_str()));
    assert!(page.dismiss.enabled, "Decline stays offered");

    // A runtime that doesn't serve `profile.show` leaves no revision to name either.
    world
        .borrow_mut()
        .unserved
        .insert("profile.show".to_owned());
    let app = refreshed(&world);
    assert_eq!(page_of(&app).decide, None);
    assert_eq!(
        page_of(&app).refusal.as_deref(),
        Some(strings::PROFILES_UNREAD)
    );
}

/// A refused `decision.challenge` leaves the page refused, in its box, with no dialog, and
/// Approve still asks for Touch ID on the next press.
#[test]
fn a_refused_challenge_leaves_approve_usable() {
    let world = shared();
    proposed(&world);
    let mut app = refreshed(&world);
    world.borrow_mut().challenge_refusal = Some(support::refusal(
        "revision_conflict",
        "The file changed since it was read.",
    ));
    assert!(app.dispatch(Action::Decide).is_err());
    assert!(!asks_touch_id(&app));
    let page = page_of(&app);
    // The box says it in place of the footer's failure line.
    assert_eq!(page.stage, ApprovalStage::Deciding);
    let refused = page.refused.clone().expect("the refusal's box");
    assert_eq!(refused.title, strings::REFUSED_APPROVAL_TITLE);
    let decide = page.decide.expect("Approve stays");
    assert!(decide.enabled);

    world.borrow_mut().challenge_refusal = None;
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(page_of(&app).refused, None, "a new press leaves the box");
    assert_eq!(page_stage(&app), ApprovalStage::Authenticating);
    assert!(asks_touch_id(&app));
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(matches!(
        world.borrow().decisions.last(),
        Some((Decision::Admission(_), Some(_)))
    ));
}

/// The owner's sequence: a command with a profile and a required input, a value typed on the
/// command line and another command, decided in a row. Each next page's press asks for Touch ID,
/// and each answer sends its decision.
#[test]
fn three_decisions_in_a_row_each_ask_for_touch_id() {
    const SECOND: &str = "5d1c3a0e-7f62-4b8e-9a41-2c6f0b9d8e17";
    let world = shared();
    proposed(&world);
    naming_profile_with_required_input(&world, "node-tools");
    {
        let mut held = world.borrow_mut();
        held.store_profile("node-tools", 3, json!({"path": ["~/.local/bin"]}), &[]);
        let mut entry = held.commands[0].clone();
        entry.core.id = Some(SECOND.to_owned());
        entry.core.name = Some("cleanup-scan".to_owned());
        entry.core.source.path = "cleanup-scan.md".to_owned();
        if let Some(authored) = entry.authored.as_mut() {
            authored.title = "Scan for clean-up".to_owned();
        }
        let mut show = held.shows[0].clone();
        show.core = entry.core.clone();
        if let Some(authored) = show.authored.as_mut() {
            authored.profiles.clear();
            authored.params.clear();
        }
        held.commands.push(entry);
        held.shows.push(show);
        let mut typed = pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k9",
            ClientRequestKind::SecretAdd,
            json!({"slot": "openai_api_key"}),
        );
        typed.requester.name = "cli".to_owned();
        held.requests = vec![typed];
    }
    let mut app = refreshed(&world);
    let mut decided = Vec::new();
    for _ in 0..3 {
        let page = page_of(&app);
        assert!(
            page.decide.as_ref().is_some_and(|decide| decide.enabled),
            "{:?} offers its decision",
            page.key
        );
        app.dispatch(Action::Decide).unwrap();
        assert!(asks_touch_id(&app), "{:?} asks for Touch ID", page.key);
        assert_eq!(page_stage(&app), ApprovalStage::Authenticating);
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
        assert!(assertion.is_some());
        decided.push(sent);
    }
    assert_eq!(decided.len(), 3);
    assert_eq!(
        decided
            .iter()
            .filter(|sent| matches!(sent, Decision::Admission(_)))
            .count(),
        2
    );
    assert!(
        decided
            .iter()
            .any(|sent| matches!(sent, Decision::AnswerRequest(_)))
    );
    assert!(closed_itself(&app));
}

/// A dismissal the channel refuses leaves the page refused in the refusal's words, as a
/// decision's press does, so no press of the window passes unanswered.
#[test]
fn a_refused_dismissal_says_why_on_its_page() {
    let world = shared();
    let enrollment: overcoil_protocol::decisions::PendingEnrollment =
        serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7k9",
            "principal_id": AGENT,
            "name": "claude-code",
            "kind": "mcp",
            "display_name": "Claude Code",
            "client_version": "1.0",
            "claimed_info": {},
            "pairing_code": "123-456",
            "proposed_capabilities": ["catalogue.read"],
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap();
    world.borrow_mut().pending_enrollments = vec![enrollment];
    let mut app = refreshed(&world);
    world.borrow_mut().channel_refusal = Some(support::refusal(
        "enrollment_expired",
        "The request expired before it was answered.",
    ));
    assert!(app.dispatch(Action::DismissDecision).is_err());
    assert_eq!(
        page_stage(&app),
        ApprovalStage::Failed {
            cause: overcoil_app::core::FailureCause::Refused,
            message: "The request expired before it was answered.".to_owned(),
        }
    );
    assert!(page_of(&app).dismiss.enabled);
}

/// The Run block's code is hidden each time a page is shown: its toggle names the lines it
/// would show, shows them and hides them again, deciding nothing, and the code is hidden again
/// when the window opens at the page anew or the pager shows it again.
#[test]
fn the_run_blocks_code_is_hidden_each_time_a_page_is_shown() {
    let world = shared();
    proposed(&world);
    let mut app = refreshed(&world);
    let block = |app: &Core| {
        let DecisionBody::Review { review } = page_of(app).body else {
            panic!("a review page");
        };
        review.run_block.expect("the Run block shows")
    };
    let hidden = block(&app);
    assert!(!hidden.shown);
    assert_eq!(hidden.toggle, Action::ToggleRunCode);
    assert_eq!(hidden.toggle_label, strings::show_code(hidden.lines.len()));
    assert!(!hidden.lines.is_empty());

    app.dispatch(Action::ToggleRunCode).unwrap();
    let shown = block(&app);
    assert!(shown.shown);
    assert_eq!(shown.toggle_label, strings::HIDE_CODE);
    assert_eq!(shown.lines, hidden.lines);
    assert!(world.borrow().decisions.is_empty());
    assert!(world.borrow().challenges.is_empty());
    assert_eq!(page_stage(&app), ApprovalStage::Deciding);

    app.dispatch(Action::ToggleRunCode).unwrap();
    assert!(!block(&app).shown);

    // Shown again by the pager, or by the window opening anew, the page starts hidden.
    app.dispatch(Action::ToggleRunCode).unwrap();
    let page = page_of(&app).key;
    app.dispatch(Action::ShowDecision { page: page.clone() })
        .unwrap();
    assert!(!block(&app).shown);
    app.dispatch(Action::ToggleRunCode).unwrap();
    app.dispatch(Action::CloseDecisions).unwrap();
    app.dispatch(Action::OpenDecisions { page: Some(page) })
        .unwrap();
    assert!(!block(&app).shown);

    // With no command's page open, there is no code to show.
    app.dispatch(Action::CloseDecisions).unwrap();
    assert!(matches!(
        app.dispatch(Action::ToggleRunCode),
        Err(ActionError::NoDecisionOpen)
    ));
}

/// The toggle counts one line as one.
#[test]
fn the_run_blocks_toggle_counts_its_lines() {
    assert_eq!(strings::show_code(1), "Show code \u{b7} 1 line");
    assert_eq!(strings::show_code(5), "Show code \u{b7} 5 lines");
}

/// A schedule's next run on a review page is a line of its own under the timing and its
/// missed-run note, an instant the shell formats in the Day and time form after "next" ("next
/// tomorrow at 9:00"), never the runtime's RFC 3339 string.
#[test]
fn a_review_gives_a_schedules_next_run_as_an_instant() {
    let world = shared();
    proposed(&world);
    scheduled_daily(&world);
    let app = refreshed(&world);
    let DecisionBody::Review { review } = &page_of(&app).body else {
        panic!("a review page");
    };
    let row = review
        .facts
        .iter()
        .find(|row| row.label == strings::FACT_SCHEDULE)
        .unwrap();
    let value = &row.values[0];
    assert_eq!(value.text, "Every day at 9:00");
    // The missed-run policy is the note beside the timing; the next run a line of its own under
    // them.
    assert_eq!(value.note.as_deref(), Some(strings::MISSED_SKIP));
    assert_eq!(
        value.next_line,
        [
            StatusPart::Words {
                text: strings::SCHEDULE_NEXT.to_owned(),
                tone: None
            },
            StatusPart::Time {
                at: Timestamp("2026-09-16T07:00:00.000Z".to_owned()),
                style: TimeStyle::DayAndClock,
                tone: None,
                on_date: None
            },
        ]
    );
    let shown = serde_json::to_string(&row).unwrap();
    assert!(
        !shown.contains(&format!("{}2026", strings::SCHEDULE_NEXT)),
        "{shown}"
    );

    // Without a next due instant there is no second line.
    world.borrow_mut().schedules[0].next_due_at = None;
    world.borrow_mut().schedules[0].due_if_enabled_at = None;
    let app = refreshed(&world);
    let DecisionBody::Review { review } = &page_of(&app).body else {
        panic!("a review page");
    };
    let row = review
        .facts
        .iter()
        .find(|row| row.label == strings::FACT_SCHEDULE)
        .unwrap();
    assert_eq!(row.values[0].note.as_deref(), Some(strings::MISSED_SKIP));
    assert!(row.values[0].next_line.is_empty());
}

/// A schedule whose missed run runs once, as the owner's weekly report and their five-minute
/// check do: the timing and the long missed-run note beside it, with the next run under them,
/// recorded for `make snapshots`, where the timing stays whole on its line whatever its length
/// and the note wraps beside it.
#[test]
fn a_schedule_carries_its_catch_up_note() {
    let cases = [
        (
            "{kind: weekly, days: [monday], times: [\"07:00\"], time_zone: Europe/Belgrade}",
            json!({"kind": "weekly", "days": ["monday"], "times": ["07:00"], "time_zone": "Europe/Belgrade"}),
            86400,
            "Mondays at 7:00",
            "review-weekly-catch-up",
        ),
        (
            "{kind: interval, anchor: \"2026-09-15T08:00:00Z\", every_seconds: 300}",
            json!({"kind": "interval", "anchor": "2026-09-15T08:00:00Z", "every_seconds": 300}),
            1800,
            "Every 5 minutes",
            "review-interval-catch-up",
        ),
    ];
    for (timing, parsed, lateness, words, screen) in cases {
        let world = shared();
        proposed(&world);
        source(&world, |content| {
            content.replace(
                "timeout_seconds: 10\n",
                &format!(
                    "timeout_seconds: 10\nschedule:\n  - timing: {timing}\n    missed: {{policy: run_latest, max_lateness_seconds: {lateness}}}\n"
                ),
            )
        });
        {
            let mut held = world.borrow_mut();
            let core = &mut held.schedules[0];
            core.command_id = COMMAND.to_owned();
            core.next_due_at = Some("2026-09-21T05:00:00.000Z".to_owned());
            let id = core.schedule_id.clone();
            let core = core.clone();
            let detail = held.schedule_details.get_mut(&id).unwrap();
            detail.core = core;
            detail.schedule.command_id = COMMAND.to_owned();
            detail.schedule.timing = serde_json::from_value(parsed).unwrap();
        }
        let app = refreshed(&world);
        let DecisionBody::Review { review } = &page_of(&app).body else {
            panic!("a review page");
        };
        let row = review
            .facts
            .iter()
            .find(|row| row.label == strings::FACT_SCHEDULE)
            .unwrap();
        let value = &row.values[0];
        assert_eq!(value.text, words);
        assert_eq!(value.note.as_deref(), Some(strings::MISSED_RUN_ONCE));
        assert!(value.note_tone.is_none());
        assert!(!value.next_line.is_empty(), "{screen}");
        support::record_screen(screen, &app);
    }
}

/// Every profile the file names is a row of what the approval covers, after its secrets: the
/// name in the monospaced face, once each, with no badge; a file that names none has no row.
#[test]
fn a_review_shows_the_profiles_a_version_uses() {
    let world = shared();
    proposed(&world);
    let app = refreshed(&world);
    let DecisionBody::Review { review } = &page_of(&app).body else {
        panic!("a review page");
    };
    assert!(
        review
            .facts
            .iter()
            .all(|row| row.label != strings::FACT_USES_PROFILE)
    );

    naming_secret(&world, "slack_token");
    {
        let mut held = world.borrow_mut();
        held.secrets = vec![crate::windows::helpers::secret("slack_token", None)];
        let (_, show) = held.command_mut();
        let authored = show.authored.as_mut().unwrap();
        authored.profiles = vec!["claude-code".to_owned(), "node-tools".to_owned()];
    }
    let app = refreshed(&world);
    let DecisionBody::Review { review } = &page_of(&app).body else {
        panic!("a review page");
    };
    let labels: Vec<&str> = review.facts.iter().map(|row| row.label.as_str()).collect();
    let secret = labels
        .iter()
        .position(|label| *label == strings::FACT_USES_SECRET)
        .unwrap();
    assert_eq!(labels[secret + 1], strings::FACT_USES_PROFILE, "{labels:?}");
    let row = &review.facts[secret + 1];
    assert_eq!(row.icon, Some(FactIcon::Profile));
    let names: Vec<(&str, bool, Option<&str>)> = row
        .values
        .iter()
        .map(|value| (value.text.as_str(), value.code, value.note.as_deref()))
        .collect();
    assert_eq!(
        names,
        [("claude-code", true, None), ("node-tools", true, None)]
    );
    assert!(row.values.iter().all(|value| value.note_tone.is_none()));

    // The page as the owner reviews it: its profiles beside its secret, and its schedule's next
    // run as the shell formats it.
    scheduled_daily(&world);
    for name in ["claude-code", "node-tools"] {
        world.borrow_mut().store_profile(name, 1, json!({}), &[]);
    }
    let app = refreshed(&world);
    assert!(page_of(&app).decide.is_some(), "both profiles are saved");
    support::record_screen("review-profiles-and-next-run", &app);
}
