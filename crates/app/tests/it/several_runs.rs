//! Several runs of a command at once in the app (`spec/design/core-screens.md`, several runs at
//! once and an offer while its command runs): the Commands row's button, its Run and line while
//! the person allows the command several, and the footer of an offer whose command is already
//! running, with Later and Run both.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use crate::command_runs::helpers::{
    FIRST, SECOND, add, asks_to_end, becomes, changes_in, icon, opened, said, says,
};
use crate::commands_run::helpers::{command_id, row, run_action};
use crate::decision_window::helpers::{decisions, page_of, refreshed};
use crate::support::{self, Core, World, flows};
use crate::windows::helpers::{act, approved_automatic, world};

use overcoil_app::core::{
    Action, ApprovalStage, CommandRunMark, Decision, DecisionBody, DecisionPage, LifecycleDecision,
    RowIcon, RunningSurface, WindowAction, strings,
};
use overcoil_protocol::ops::{OperationName, PendingPerson, ReviewState, RunState};
use overcoil_protocol::presence::PresenceDecision;

const THIRD: &str = "run_01j9t0a0b2c4d6e8f0g2h4j6e3";

#[cfg(test)]
mod helpers {
    use super::*;

    /// The person already allows the example command several runs.
    pub fn allowed(world: &Rc<RefCell<World>>) {
        world.borrow_mut().command_mut().0.core.allow_parallel_runs = true;
    }

    pub fn requested_at(world: &Rc<RefCell<World>>, run_id: &str, at: &str) {
        world
            .borrow_mut()
            .runs
            .get_mut(run_id)
            .unwrap()
            .requested_at = at.to_owned();
    }

    pub fn settings(command_id: &str, several: bool) -> Decision {
        Decision::Lifecycle(LifecycleDecision::Settings {
            command_id: command_id.to_owned(),
            allow_parallel_runs: several,
        })
    }

    /// An offer of the example command, made for an item of its flow, with no sensitive input.
    pub fn offer(world: &Rc<RefCell<World>>) -> PendingPerson {
        let held = world.borrow();
        let core = &held.commands[0].core;
        let mut offer = flows::offer();
        offer.child.id = core.id.clone().unwrap();
        offer.flow.title = Some("Weekly triage".to_owned());
        offer.item_label = Some("Upload previews drop for large files".to_owned());
        offer.inputs = None;
        offer.made_at = "2026-09-15T07:59:00.000Z".to_owned();
        offer
    }

    /// The decision window over that offer, with a run of its command in `state` when given.
    pub fn at_offer(state: Option<RunState>) -> (Rc<RefCell<World>>, Core) {
        let world = flows::world(Vec::new());
        approved_automatic(&world);
        world.borrow_mut().set_review_state(ReviewState::Approved);
        world
            .borrow_mut()
            .command_mut()
            .0
            .authored
            .as_mut()
            .unwrap()
            .title = "Resolve one issue".to_owned();
        let listed = offer(&world);
        world.borrow_mut().offers = vec![listed];
        if let Some(state) = state {
            add(&world, FIRST, state);
        }
        let app = refreshed(&world);
        assert!(matches!(page_of(&app).key, DecisionPage::Offer { .. }));
        (world, app)
    }

    /// The page's footer, whether it is the wide one, and its two buttons.
    pub fn footer(app: &Core) -> (String, bool, String, String) {
        let page = page_of(app);
        let DecisionBody::Offer { offer } = &page.body else {
            panic!("an offer's page: {:?}", page.body);
        };
        (
            page.footer,
            offer.already_running.is_some(),
            page.dismiss.label,
            page.decide.unwrap().label,
        )
    }

    pub fn ordinary() -> (String, bool, String, String) {
        (
            strings::OFFER_FOOTER.to_owned(),
            false,
            "Dismiss".to_owned(),
            "Run".to_owned(),
        )
    }

    pub fn behind() -> (String, bool, String, String) {
        (
            "Resolve one issue is already running.\nRun both to allow several at once.".to_owned(),
            true,
            "Later".to_owned(),
            "Run both".to_owned(),
        )
    }
}

use helpers::*;

/// The button between Run and Disable sends `decision.command_settings` at once with no Touch ID,
/// even where the settings file asks for one on every decision it can, and turns filled.
#[test]
fn the_button_allows_several_runs_and_takes_it_back() {
    let world = world();
    let (mut app, _) = opened(&world);
    let own = row(&app).line;
    crate::presence_settings::helpers::in_force(
        &world,
        crate::presence_settings::helpers::settings(
            &[],
            &[PresenceDecision::Disable, PresenceDecision::Archive],
        ),
    );
    app.dispatch(Action::Refresh).unwrap();
    let id = command_id(&world);
    let button = row(&app).several.expect("a row with Run has it");
    assert_eq!(button.icon, RowIcon::Several);
    assert_eq!(button.label, "Allow several runs at once");
    assert_eq!(button.help, button.label);
    assert!(!button.filled && !button.touch_id && !button.off);
    assert_eq!(button.hint, None);

    app.dispatch(button.action.unwrap()).unwrap();
    assert!(!crate::presence_settings::helpers::asks_for_presence(&app));
    let on = row(&app).several.unwrap();
    assert_eq!(on.label, "Run one at a time");
    assert_eq!(on.help, on.label);
    assert!(on.filled);
    assert_eq!(row(&app).line, own, "at rest the line is as it was");
    assert_eq!(says(&app), None);

    app.dispatch(on.action.unwrap()).unwrap();
    assert!(!row(&app).several.unwrap().filled);
    assert_eq!(row(&app).line, own);
    assert_eq!(
        world.borrow().decisions,
        [(settings(&id, true), None), (settings(&id, false), None)]
    );
}

/// A version waiting for approval has Review and neither Run nor the button; a command turned
/// off keeps both, Run off for the reason it always gives.
#[test]
fn the_button_stands_only_where_run_does() {
    let world = world();
    allowed(&world);
    let (mut app, _) = opened(&world);
    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::NeedsReview);
        held.command_mut().0.core.needs_approval = Some(true);
    }
    add(&world, FIRST, RunState::Running);
    app.dispatch(Action::Refresh).unwrap();
    let waits = row(&app);
    assert!(waits.review.is_some() && waits.run.is_none() && waits.several.is_none());
    assert!(!waits.line.contains("several"), "{}", waits.line);
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 12s")
    );

    {
        let mut held = world.borrow_mut();
        held.set_review_state(ReviewState::Approved);
        held.command_mut().0.core.disabled = true;
    }
    app.dispatch(Action::Refresh).unwrap();
    let off = row(&app);
    assert!(off.run.unwrap().action.is_none());
    assert!(off.several.unwrap().filled);
    assert_eq!(off.line, "Turned off");
}

/// While runs are under way Run stays and starts another, and the line says how the one that
/// runs does or how many run. A count says no time, so nothing ticks for it.
#[test]
fn the_row_counts_its_runs_and_keeps_run() {
    let world = world();
    allowed(&world);
    let (mut app, now) = opened(&world);
    add(&world, FIRST, RunState::Queued);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(
            CommandRunMark::Waiting,
            "Waiting to start \u{b7} several at once"
        )
    );
    assert_eq!(icon(&app), RowIcon::Run);

    add(&world, SECOND, RunState::Running);
    add(&world, THIRD, RunState::Queued);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(
            CommandRunMark::Running,
            "Running \u{b7} 12s \u{b7} several at once"
        ),
        "one that waits for a free place isn\u{2019}t counted"
    );
    assert!(
        changes_in(&app, &now)
            .iter()
            .any(|(surface, _)| *surface == RunningSurface::Commands)
    );

    world.borrow_mut().runs.get_mut(THIRD).unwrap().started_at =
        Some(crate::command_runs::helpers::STARTED.to_owned());
    becomes(&world, THIRD, RunState::Running, None);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "2 running \u{b7} several at once")
    );
    assert!(
        changes_in(&app, &now)
            .iter()
            .all(|(surface, _)| *surface != RunningSurface::Commands)
    );
    assert_eq!(row(&app).stop_question, None);

    world.borrow_mut().request_state = Some(RunState::Queued);
    app.dispatch(run_action(&app)).unwrap();
    assert_eq!(icon(&app), RowIcon::Starting);
    let id = command_id(&world);
    app.dispatch(act(WindowAction::CommandsSendRun { command_id: id }))
        .unwrap();
    assert_eq!(icon(&app), RowIcon::Run);
    assert_eq!(
        world.borrow().calls_of(OperationName::RunRequest).len(),
        1,
        "Run asked for another run"
    );
}

/// "several at once" leaves the line for good at the time it would stop fitting beside, and never
/// the time.
#[test]
fn a_long_runs_line_keeps_its_time_and_drops_several() {
    let world = world();
    allowed(&world);
    let (mut app, now) = opened(&world);
    add(&world, FIRST, RunState::Running);
    let start = now.load(Ordering::SeqCst) - 12_000;
    let mut said_at = |seconds: i64| {
        now.store(start + seconds * 1000, Ordering::SeqCst);
        app.dispatch(Action::RefreshPending).unwrap();
        says(&app).unwrap().1
    };
    assert_eq!(said_at(599), "Running \u{b7} 9m 59s \u{b7} several at once");
    assert_eq!(said_at(600), "Running \u{b7} 10m");
    assert_eq!(said_at(601), "Running \u{b7} 10m 1s");
    assert_eq!(said_at(78_540), "Running \u{b7} 21h 49m");
    world.borrow_mut().runs.get_mut(FIRST).unwrap().cancellation =
        Some(overcoil_protocol::ops::Cancellation {
            requested_at: "2026-09-15T08:01:00.000Z".to_owned(),
            principal_id: None,
            before_dispatch: false,
        });
    assert_eq!(said_at(59), "Stopping \u{b7} 59s \u{b7} several at once");
    assert_eq!(said_at(60), "Stopping \u{b7} 1m");
}

/// An end is said for six seconds over the runs still under way, then the line is about them
/// again; a run asked for after it takes the line at once.
#[test]
fn an_end_is_said_beside_the_runs_still_under_way() {
    let ended = "2026-09-15T08:00:55.000Z";
    let world = world();
    allowed(&world);
    let (mut app, now) = opened(&world);
    add(&world, FIRST, RunState::Running);
    add(&world, SECOND, RunState::Running);
    for run_id in [FIRST, SECOND] {
        requested_at(&world, run_id, "2026-09-15T08:00:47.000Z");
    }
    app.dispatch(Action::RefreshPending).unwrap();
    becomes(&world, SECOND, RunState::Failed, Some(ended));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(says(&app), said(CommandRunMark::Failed, "Failed"));
    assert!(asks_to_end(&app));
    assert_eq!(icon(&app), RowIcon::Run);
    assert!(row(&app).run_line.unwrap().open.is_some());
    now.fetch_add(6000, Ordering::SeqCst);
    app.dispatch(Action::RunEndShown).unwrap();
    assert_eq!(
        says(&app),
        said(
            CommandRunMark::Running,
            "Running \u{b7} 18s \u{b7} several at once"
        )
    );

    becomes(
        &world,
        FIRST,
        RunState::Succeeded,
        Some("2026-09-15T08:01:06.000Z"),
    );
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app).map(|(mark, _)| mark),
        Some(CommandRunMark::Finished)
    );
    add(&world, THIRD, RunState::Queued);
    requested_at(&world, THIRD, "2026-09-15T08:01:07.000Z");
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        says(&app).map(|(mark, _)| mark),
        Some(CommandRunMark::Waiting)
    );
}

/// Allowing several while a run is under way brings Run back in Stop's place and drops the
/// question Stop asked; the run goes on.
#[test]
fn allowing_several_drops_the_stop_question() {
    let world = world();
    let (mut app, _) = opened(&world);
    add(&world, FIRST, RunState::Running);
    app.dispatch(Action::RefreshPending).unwrap();
    app.dispatch(row(&app).run.unwrap().action.unwrap())
        .unwrap();
    assert!(row(&app).stop_question.is_some());
    app.dispatch(row(&app).several.unwrap().action.unwrap())
        .unwrap();
    assert_eq!(row(&app).stop_question, None);
    assert_eq!(icon(&app), RowIcon::Run);
    assert_eq!(
        says(&app),
        said(
            CommandRunMark::Running,
            "Running \u{b7} 12s \u{b7} several at once"
        )
    );
    app.dispatch(row(&app).several.unwrap().action.unwrap())
        .unwrap();
    assert_eq!(icon(&app), RowIcon::Stop);
    assert_eq!(row(&app).stop_question, None, "it does not come back");
    assert!(world.borrow().calls_of(OperationName::RunCancel).is_empty());
}

/// A command that runs one at a time keeps Stop in Run's place and its line's words.
#[test]
fn one_at_a_time_is_unchanged() {
    let world = world();
    let (mut app, _) = opened(&world);
    add(&world, FIRST, RunState::Running);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(icon(&app), RowIcon::Stop);
    assert_eq!(
        says(&app),
        said(CommandRunMark::Running, "Running \u{b7} 12s")
    );
    assert!(!row(&app).line.contains("several"));
}

/// The page is named by the item the offer was made for, as its Needs you row is.
#[test]
fn an_offers_page_is_named_by_its_item() {
    let (_, app) = at_offer(None);
    let page = page_of(&app);
    assert_eq!(page.title, "Upload previews drop for large files");
    let asked: String = support::words_of(&page.asked[..1]);
    assert_eq!(asked, "Resolve one issue \u{b7} Weekly triage offers it");
    assert_eq!(footer(&app), ordinary());
}

/// The footer from the start while the app reads a run of the command under way, whatever its
/// state, and the ordinary one once that run ended or while the command allows several.
#[test]
fn the_page_opens_saying_the_command_already_runs() {
    for state in [RunState::Queued, RunState::Starting, RunState::Running] {
        let (world, mut app) = at_offer(Some(state));
        assert_eq!(footer(&app), behind(), "{state:?}");
        assert!(!page_of(&app).decide.unwrap().touch_id);
        becomes(
            &world,
            FIRST,
            RunState::Succeeded,
            Some("2026-09-15T08:00:55.000Z"),
        );
        app.dispatch(Action::Refresh).unwrap();
        assert_eq!(footer(&app), ordinary(), "{state:?}");
    }
    let (world, mut app) = at_offer(Some(RunState::Running));
    allowed(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(footer(&app), ordinary());
}

/// `already_running` keeps the page and turns its footer, in no danger ink, for a run the app
/// had not read; Later then closes the window and dismisses nothing.
#[test]
fn a_take_behind_a_run_keeps_the_page_and_later_keeps_the_offer() {
    let (world, mut app) = at_offer(None);
    add(&world, FIRST, RunState::Running);
    // The listing the windows read does not hold it, so only the answer says it runs.
    world.borrow_mut().history.remove(0);
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(footer(&app), behind());
    assert_eq!(page_of(&app).stage, ApprovalStage::Deciding);
    assert!(decisions(&world).is_empty(), "nothing was allowed");
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(footer(&app), behind(), "it stays while the run does");

    app.dispatch(page_of(&app).dismiss.action).unwrap();
    assert!(app.state().decision_window.is_none());
    assert!(world.borrow().dismissed_offers.is_empty());
    assert_eq!(world.borrow().offers.len(), 1);

    app.dispatch(Action::OpenDecisions { page: None }).unwrap();
    assert_eq!(footer(&app), ordinary(), "the page is read again");
    app.dispatch(Action::Decide).unwrap();
    assert_eq!(footer(&app), behind());
    becomes(
        &world,
        FIRST,
        RunState::Succeeded,
        Some("2026-09-15T08:00:55.000Z"),
    );
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(footer(&app), ordinary(), "the run ended");
}

/// Offer Already Running, as the canvas draws it, for the snapshots.
#[test]
fn the_offers_page_as_the_canvas_draws_it() {
    let (world, mut app) = at_offer(Some(RunState::Running));
    let text = |value: &str| overcoil_protocol::ops::BoundValue::Text(value.to_owned());
    world.borrow_mut().offers[0].inputs = Some(
        [
            ("repository".to_owned(), text("harbor-client")),
            ("kind".to_owned(), text("bug")),
            (
                "budget".to_owned(),
                overcoil_protocol::ops::BoundValue::Integer(75),
            ),
        ]
        .into_iter()
        .collect(),
    );
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(footer(&app), behind());
    support::record_screen("engine-offer-already-running", &app);
    let long = "Resolve one issue from the weekly triage in its own worktree";
    world
        .borrow_mut()
        .command_mut()
        .0
        .authored
        .as_mut()
        .unwrap()
        .title = long.to_owned();
    app.dispatch(Action::Refresh).unwrap();
    assert!(footer(&app).0.starts_with(long), "only the shell cuts it");
    support::record_screen("engine-offer-already-running-long", &app);
}

/// Run both allows the command several runs, then takes the offer. The ordinary Run never
/// allows anything, even pressed as the run began.
#[test]
fn run_both_allows_several_and_takes_the_offer() {
    let (world, mut app) = at_offer(Some(RunState::Running));
    let id = command_id(&world);
    app.dispatch(page_of(&app).decide.unwrap().action).unwrap();
    assert_eq!(decisions(&world), [settings(&id, true)]);
    let held = world.borrow();
    assert_eq!(held.taken_offers.len(), 1);
    assert!(held.offers.is_empty(), "taken");
    drop(held);
    assert!(app.state().decision_window.is_none(), "nothing else waits");
}

/// Run both on a page that shows no offer decides nothing.
#[test]
fn run_both_is_an_offers_alone() {
    let world = flows::world(vec![flows::waiting_step()]);
    let mut app = refreshed(&world);
    app.dispatch(Action::RunOfferBoth).unwrap_err();
    assert!(decisions(&world).is_empty());
    assert!(world.borrow().answered_waits.is_empty());
}

/// With taking an offer asked, Run both carries the mark and asks first: a cancelled dialog
/// allows nothing, and the confirmed one goes with the taking alone.
#[test]
fn run_both_asks_for_touch_id_before_it_allows_anything() {
    use crate::presence_settings::helpers::{asks_for_presence, bound, confirm, in_force};
    let (world, mut app) = at_offer(Some(RunState::Running));
    in_force(
        &world,
        crate::presence_settings::helpers::settings(&[], &[PresenceDecision::TakeOffer]),
    );
    app.dispatch(Action::Refresh).unwrap();
    let both = page_of(&app).decide.unwrap();
    assert_eq!(both.label, "Run both");
    assert!(both.touch_id);
    app.dispatch(both.action).unwrap();
    assert!(asks_for_presence(&app));
    assert!(
        decisions(&world).is_empty(),
        "asked before anything is sent"
    );
    confirm(&mut app);
    let id = command_id(&world);
    assert_eq!(
        world.borrow().decisions,
        [(settings(&id, true), None)],
        "the setting carries no assertion"
    );
    let taking = world.borrow().direct_presence.last().unwrap().clone();
    assert_eq!(taking.0, "decision.take_offer");
    assert!(bound(taking.1.as_ref()));
}

/// A refusal after the command was allowed several runs is said as any refused decision, and the
/// setting stays, so the page then has its ordinary footer's buttons.
#[test]
fn a_refused_second_decision_is_said_in_its_words() {
    let (world, mut app) = at_offer(Some(RunState::Running));
    let offer_id = world.borrow().offers[0].offer_id.clone().unwrap();
    world
        .borrow_mut()
        .closed_offers
        .insert(offer_id, "expired".to_owned());
    app.dispatch(page_of(&app).decide.unwrap().action)
        .unwrap_err();
    let page = page_of(&app);
    assert!(
        matches!(&page.stage, ApprovalStage::Failed { message, .. }
            if message == "The offer is no longer open."),
        "{:?}",
        page.stage
    );
    assert_eq!(page.decide.unwrap().label, "Run");
    assert!(world.borrow().commands[0].core.allow_parallel_runs);
}

/// An offer that holds a sensitive input can't be run both ways from the page, so its footer
/// stays the ordinary one.
#[test]
fn an_offer_with_a_sensitive_input_keeps_its_footer() {
    let (world, mut app) = at_offer(Some(RunState::Running));
    world.borrow_mut().offers[0].inputs = Some(
        [(
            "token".to_owned(),
            overcoil_protocol::ops::BoundValue::Masked(overcoil_protocol::ops::Masked {
                masked: true,
                param: None,
            }),
        )]
        .into_iter()
        .collect(),
    );
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(footer(&app), ordinary());
}
