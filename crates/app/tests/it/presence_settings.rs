//! The settings file's safety values that decide human presence (`spec/policy/presence.md`, what
//! the settings file changes), as `runtime.status` reports them in `settings.presence`: the app
//! asks for Touch ID exactly where they ask it. Unread, they are today's defaults, so every other
//! module's tests show the defaults unchanged. A decision they no longer ask presence for goes
//! with no challenge, no dialog and no assertion; one they add takes its challenge, the dialog and
//! the assertion the challenge binds; and the dialog offers the account password only while they
//! allow it. It runs against the fake runtime and approval channel of `tests/it/support`.

use crate::support;

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{
    Action, ApprovalStage, CapabilityChoice, Decision, DecisionPage, Effect, EnrollClient,
    LifecycleDecision, RemoveRoot, RevokeClient, SecretSlot, WindowAction, strings,
};
use overcoil_protocol::decisions::{
    AnswerWaitDecision, ScheduleChoice, ScheduleDecision, SkipCleanupDecision, TakeOfferChoice,
    WaitAnswer,
};
use overcoil_protocol::ops::Capability;
use overcoil_protocol::presence::{PresenceAssertion, PresenceDecision, PresenceSettings};
use overcoil_protocol::scheduling::ScheduleState;
use support::{CHALLENGE, Core, FINGERPRINT, World};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// The defaults with `loosened` no longer asked and `tightened` asked too.
    pub fn settings(
        loosened: &[PresenceDecision],
        tightened: &[PresenceDecision],
    ) -> PresenceSettings {
        let mut settings = PresenceSettings::default();
        settings
            .asks_for
            .retain(|decision| !loosened.contains(decision));
        settings.asks_for.extend_from_slice(tightened);
        settings
    }

    /// Puts `settings` in force in the fake runtime's `runtime.status`.
    pub fn in_force(world: &Rc<RefCell<World>>, settings: PresenceSettings) {
        world.borrow_mut().runtime.settings.presence = settings;
    }

    pub fn asks_for_presence(app: &Core) -> bool {
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    }

    /// The assertion the fake's challenge binds, as the core builds it from the dialog's answer.
    pub fn bound(assertion: Option<&PresenceAssertion>) -> bool {
        assertion.is_some_and(|assertion| {
            assertion.challenge == CHALLENGE && assertion.decision_fingerprint == FINGERPRINT
        })
    }

    /// Answers the dialog the core asked for.
    pub fn confirm(app: &mut Core) {
        app.dispatch(Action::ConfirmPresence {
            presence: crate::windows::helpers::presence(),
            token: support::ask(app),
        })
        .unwrap();
    }

    /// The last decision the channel carried and its assertion.
    pub fn last_sent(world: &Rc<RefCell<World>>) -> (Decision, Option<PresenceAssertion>) {
        world
            .borrow()
            .decisions
            .last()
            .cloned()
            .expect("a decision was sent")
    }

    /// The Commands window's row of the one command, open.
    pub fn commands_row(app: &mut Core) -> overcoil_app::core::CommandRowView {
        app.dispatch(crate::windows::helpers::act(
            WindowAction::OpenCommandsWindow,
        ))
        .unwrap();
        app.state().commands_window.clone().unwrap().folders[0].rows[0].clone()
    }
}

use helpers::*;

/// Unread or as the defaults, the settings ask presence where the app always asked it, and
/// loosening or tightening one decision moves only that decision; the fixed ones never move.
#[test]
fn the_defaults_ask_what_was_always_asked_and_each_key_moves_one_decision() {
    let principal = "prn_01j8x3p0a2b4c6d8e0f2g4h6c1".to_owned();
    let command = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned();
    let enroll = |grants: Vec<Capability>| {
        Decision::EnrollClient(EnrollClient {
            enrollment_id: "enr_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            name: "codex".to_owned(),
            capabilities: Vec::new(),
            writable_roots: Vec::new(),
            grants,
        })
    };
    let grant = |capability| {
        Decision::GrantCapability(CapabilityChoice {
            principal_id: principal.clone(),
            capability,
        })
    };
    // Each decision, the key that decides it, and whether today's defaults ask it.
    let cases: Vec<(Decision, Option<PresenceDecision>, bool)> = vec![
        (
            Decision::SecretSet(SecretSlot {
                slot: "token".to_owned(),
            }),
            Some(PresenceDecision::Secrets),
            true,
        ),
        (
            enroll(Vec::new()),
            Some(PresenceDecision::ConnectClient),
            true,
        ),
        (
            Decision::Lifecycle(LifecycleDecision::Restore {
                command_id: command.clone(),
            }),
            Some(PresenceDecision::EnableOrRestore),
            true,
        ),
        (
            grant(Capability::RunsObserveScheduled),
            Some(PresenceDecision::ObserveScheduled),
            true,
        ),
        (
            Decision::Lifecycle(LifecycleDecision::Disable {
                command_id: command.clone(),
                disabled: true,
            }),
            Some(PresenceDecision::Disable),
            false,
        ),
        (
            Decision::Lifecycle(LifecycleDecision::Archive {
                command_id: command.clone(),
                full_file_revision: "0".repeat(64),
            }),
            Some(PresenceDecision::Archive),
            false,
        ),
        (
            Decision::Schedule(ScheduleChoice {
                schedule_id: "sch_01j8x3n1b3c5d7e9f1g3h5j7k1".to_owned(),
                decision: ScheduleDecision::Pause {
                    running_flows: None,
                },
            }),
            Some(PresenceDecision::PauseSchedules),
            false,
        ),
        (
            Decision::RevokeClient(RevokeClient {
                principal_id: principal.clone(),
                running_flows: None,
            }),
            Some(PresenceDecision::Disconnect),
            false,
        ),
        (
            Decision::WithdrawCapability(CapabilityChoice {
                principal_id: principal.clone(),
                capability: Capability::RunsWithoutApproval,
            }),
            Some(PresenceDecision::WithdrawCapability),
            false,
        ),
        (
            Decision::SkipCleanup(SkipCleanupDecision {
                run_id: support::flows::FLOW_RUN.to_owned(),
            }),
            Some(PresenceDecision::SkipCleanup),
            false,
        ),
        (
            Decision::TakeOffer(TakeOfferChoice {
                offer_id: support::flows::OFFER.to_owned(),
            }),
            Some(PresenceDecision::TakeOffer),
            false,
        ),
        (
            Decision::AnswerWait(AnswerWaitDecision {
                run_id: support::flows::FLOW_RUN.to_owned(),
                step: "remove".to_owned(),
                item: None,
                scope_item: None,
                answer: WaitAnswer::Open,
            }),
            Some(PresenceDecision::OpenWaitingStep),
            false,
        ),
        (
            Decision::RemoveRoot(RemoveRoot {
                root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6j8".to_owned(),
            }),
            Some(PresenceDecision::RemoveFolder),
            false,
        ),
        // Fixed whatever the settings say: a grant of anything but scheduled runs' observation,
        // and a connection that grants runs without approval with it.
        (grant(Capability::RunsWithoutApproval), None, true),
        (grant(Capability::RunsObserveAll), None, true),
        (enroll(vec![Capability::RunsWithoutApproval]), None, true),
        (
            Decision::Lifecycle(LifecycleDecision::RevokeApproval {
                command_id: command.clone(),
            }),
            None,
            false,
        ),
    ];
    let defaults = PresenceSettings::default();
    let everything = settings(&[], PresenceDecision::ALL);
    let nothing = settings(PresenceDecision::ALL, &[]);
    for (decision, key, by_default) in &cases {
        assert_eq!(
            decision.asks_presence(&defaults),
            *by_default,
            "{decision:?}"
        );
        let (all, none) = match key {
            Some(_) => (true, false),
            None => (*by_default, *by_default),
        };
        assert_eq!(decision.asks_presence(&everything), all, "{decision:?}");
        assert_eq!(decision.asks_presence(&nothing), none, "{decision:?}");
    }
    // Skipping a waiting step never takes presence, even while opening one does.
    let skip = Decision::AnswerWait(AnswerWaitDecision {
        run_id: support::flows::FLOW_RUN.to_owned(),
        step: "remove".to_owned(),
        item: None,
        scope_item: None,
        answer: WaitAnswer::Skip,
    });
    assert!(!skip.asks_presence(&everything));
    // Granting scheduled runs' observation with a connection keeps presence while its own key
    // asks it, though connecting no longer does.
    let observing = enroll(vec![Capability::RunsObserveScheduled]);
    assert!(observing.asks_presence(&settings(&[PresenceDecision::ConnectClient], &[])));
    assert!(!observing.asks_presence(&settings(
        &[
            PresenceDecision::ConnectClient,
            PresenceDecision::ObserveScheduled
        ],
        &[]
    )));
}

/// With a version's approval no longer asked, Approve goes at once: no challenge, no dialog, no
/// assertion, and its button carries no Touch ID mark.
#[test]
fn a_loosened_approval_goes_without_touch_id() {
    let world = support::shared();
    in_force(&world, settings(&[PresenceDecision::ApproveVersion], &[]));
    let mut app =
        crate::presence::helpers::opened(&world, crate::presence::helpers::Asking::Approval);
    let page = crate::decision_window::helpers::page_of(&app);
    assert!(!page.decide.clone().unwrap().touch_id);
    app.dispatch(Action::Decide).unwrap();
    assert!(world.borrow().challenges.is_empty());
    assert!(!asks_for_presence(&app));
    let (decision, assertion) = last_sent(&world);
    assert!(matches!(decision, Decision::Admission(_)));
    assert_eq!(assertion, None);
}

/// With archiving and disabling asked, each Commands window press takes its challenge, the
/// dialog and the assertion the challenge binds, and its button carries the mark.
#[test]
fn a_tightened_archive_or_disable_asks_for_touch_id() {
    for disable in [false, true] {
        let world = crate::windows::helpers::world();
        in_force(
            &world,
            settings(&[], &[PresenceDecision::Archive, PresenceDecision::Disable]),
        );
        let mut app = crate::windows::helpers::refreshed(&world);
        let row = commands_row(&mut app);
        let button = if disable {
            row.lifecycle
                .clone()
                .expect("an enabled command offers Disable")
        } else {
            row.archive
                .clone()
                .expect("a command with a file offers Archive")
        };
        assert!(button.touch_id, "disable {disable}");
        app.dispatch(button.action.expect("the button can be pressed"))
            .unwrap();
        let challenged = world.borrow().challenges.clone();
        assert!(
            matches!(
                challenged.as_slice(),
                [Decision::Lifecycle(LifecycleDecision::Disable { disabled: true, .. })] if disable
            ) || matches!(
                challenged.as_slice(),
                [Decision::Lifecycle(LifecycleDecision::Archive { .. })] if !disable
            ),
            "{challenged:?}"
        );
        assert!(asks_for_presence(&app));
        assert!(world.borrow().decisions.is_empty());
        confirm(&mut app);
        let (decision, assertion) = last_sent(&world);
        assert!(matches!(decision, Decision::Lifecycle(_)));
        assert!(bound(assertion.as_ref()), "disable {disable}");
    }
}

/// With a waiting step's opening and an offer asked, each page takes its own challenge member,
/// the dialog and the assertion; under the defaults each goes at once with none.
#[test]
fn a_flows_step_and_offer_ask_only_when_tightened() {
    use support::flows;
    for listed in [flows::waiting_step(), flows::offer()] {
        let step = listed.offer_id.is_none();
        for tightened in [false, true] {
            let world = flows::world(vec![listed.clone()]);
            if tightened {
                in_force(
                    &world,
                    settings(
                        &[],
                        &[
                            PresenceDecision::OpenWaitingStep,
                            PresenceDecision::TakeOffer,
                        ],
                    ),
                );
            }
            let mut app = crate::decision_window::helpers::refreshed(&world);
            let page = crate::decision_window::helpers::page_of(&app);
            assert!(
                matches!(
                    page.key,
                    DecisionPage::Step { .. } | DecisionPage::Offer { .. }
                ),
                "{:?}",
                page.key
            );
            assert_eq!(page.decide.clone().unwrap().touch_id, tightened);
            app.dispatch(Action::Decide).unwrap();
            assert_eq!(asks_for_presence(&app), tightened, "step {step}");
            let challenged = world.borrow().challenges.clone();
            if tightened {
                assert!(
                    matches!(challenged.as_slice(), [Decision::AnswerWait(answer)] if step && answer.answer == WaitAnswer::Open)
                        || matches!(challenged.as_slice(), [Decision::TakeOffer(offer)] if !step && offer.offer_id == flows::OFFER),
                    "{challenged:?}"
                );
                confirm(&mut app);
            } else {
                assert!(challenged.is_empty());
            }
            let held = world.borrow();
            let assertion = if step {
                held.answered_waits.last().unwrap().presence.clone()
            } else {
                let (op, assertion) = held.direct_presence.last().unwrap().clone();
                assert_eq!(op, "decision.take_offer");
                assert!(held.taken_offers.last().unwrap().1.is_empty());
                assertion
            };
            assert_eq!(bound(assertion.as_ref()), tightened, "step {step}");
            assert_eq!(assertion.is_some(), tightened, "step {step}");
        }
    }
}

/// With skipping a flow's clean-up asked, Skip clean-up takes its challenge, the dialog and the
/// assertion before the flow stops.
#[test]
fn a_tightened_skip_cleanup_asks_for_touch_id() {
    let world = crate::cleanup::helpers::world();
    in_force(&world, settings(&[], &[PresenceDecision::SkipCleanup]));
    let mut app = crate::cleanup::helpers::refreshed(&world);
    app.dispatch(crate::cleanup::helpers::row(&app).open)
        .unwrap();
    assert!(
        crate::cleanup::helpers::cleanup_page(&app)
            .decide
            .unwrap()
            .touch_id
    );
    app.dispatch(Action::Decide).unwrap();
    assert!(world.borrow().skipped_cleanups.is_empty());
    assert!(matches!(
        world.borrow().challenges.as_slice(),
        [Decision::SkipCleanup(cleanup)] if cleanup.run_id == crate::cleanup::helpers::FLOW_RUN
    ));
    assert!(asks_for_presence(&app));
    confirm(&mut app);
    let held = world.borrow();
    assert_eq!(
        held.skipped_cleanups,
        vec![crate::cleanup::helpers::FLOW_RUN.to_owned()]
    );
    let (op, assertion) = held.direct_presence.last().unwrap().clone();
    assert_eq!(op, "decision.skip_cleanup");
    assert!(bound(assertion.as_ref()));
}

/// With a folder's registration no longer asked, Add folder still takes the challenge that
/// draws the root's ID, then registers the folder with no dialog and no assertion.
#[test]
fn a_loosened_folder_registers_without_touch_id() {
    let world = crate::windows::helpers::world();
    in_force(&world, settings(&[PresenceDecision::AddFolder], &[]));
    let mut app = crate::windows::helpers::refreshed(&world);
    commands_row(&mut app);
    app.dispatch(crate::windows::helpers::act(
        WindowAction::CommandsAddFolder,
    ))
    .unwrap();
    app.dispatch(Action::OnboardingFolderChosen {
        path: "/Users/person/Work/scripts".to_owned(),
    })
    .unwrap();
    assert!(!asks_for_presence(&app));
    let held = world.borrow();
    let (root_id, root, _) = held.registrations.last().cloned().expect("registered");
    assert_eq!(root_id, support::ROOT_ID);
    assert_eq!(root.name, "scripts");
    assert_eq!(
        held.direct_presence.last().cloned(),
        Some(("decision.register_root", None))
    );
}

/// With a secret's save no longer asked, Save waits only for the field's value and saves it with
/// no assertion.
#[test]
fn a_loosened_secret_save_waits_only_for_its_value() {
    let world = crate::windows::helpers::world();
    in_force(&world, settings(&[PresenceDecision::Secrets], &[]));
    let mut app = crate::windows::helpers::refreshed(&world);
    app.dispatch(crate::windows::helpers::act(
        WindowAction::OpenSecretsWindow,
    ))
    .unwrap();
    app.dispatch(crate::windows::helpers::act(WindowAction::SecretsReplace {
        name: "github_token".to_owned(),
    }))
    .unwrap();
    let save = app
        .state()
        .secrets_window
        .clone()
        .unwrap()
        .replacing
        .unwrap()
        .save;
    assert!(!save.touch_id);
    app.dispatch(save.action).unwrap();
    assert!(!asks_for_presence(&app));
    assert!(world.borrow().challenges.is_empty());
    assert!(app.state().effects.contains(&Effect::SendSecretValue));
    app.set_secret(overcoil_app::core::SecretInput::new("value".to_owned()))
        .unwrap();
    let held = world.borrow();
    assert_eq!(held.secret_assertions.last(), Some(&false));
    assert_eq!(
        held.keychain.get("github_token").map(String::as_str),
        Some("value")
    );
}

/// With pausing asked, the Schedules window's Pause all asks for one Touch ID per schedule, each bound to that
/// schedule's own challenge, and sends each pause with its assertion.
#[test]
fn a_tightened_pause_asks_once_for_each_schedule() {
    let world = crate::windows::helpers::world();
    {
        let mut held = world.borrow_mut();
        for schedule in &mut held.schedules {
            schedule.state = ScheduleState::Enabled;
            schedule.enabled = true;
        }
    }
    in_force(&world, settings(&[], &[PresenceDecision::PauseSchedules]));
    let on = world.borrow().schedules.len();
    assert!(on > 0);
    let mut app = crate::windows::helpers::refreshed(&world);
    let row = app.state().menu.clone().unwrap().schedules;
    app.dispatch(row.action).unwrap();
    let pause_all = app
        .state()
        .schedules_window
        .clone()
        .expect("the Schedules window is open")
        .pause_all;
    app.dispatch(pause_all.action).unwrap();
    for paused in 0..on {
        assert!(asks_for_presence(&app), "schedule {paused}");
        assert_eq!(world.borrow().decisions.len(), paused);
        confirm(&mut app);
    }
    assert!(!asks_for_presence(&app));
    let held = world.borrow();
    assert_eq!(held.challenges.len(), on);
    assert_eq!(held.decisions.len(), on);
    for (decision, assertion) in &held.decisions {
        assert!(matches!(
            decision,
            Decision::Schedule(choice)
                if matches!(choice.decision, ScheduleDecision::Pause { .. })
        ));
        assert!(bound(assertion.as_ref()));
    }
}

/// With pausing asked, a Schedules row's Pause asks for Touch ID bound to that schedule's own
/// challenge and sends nothing before the answer, then sends the pause with its assertion.
#[test]
fn a_tightened_row_pause_asks_for_touch_id() {
    use crate::schedules_window::helpers::{CACHES, canvas};
    let world = crate::windows::helpers::world();
    canvas(&world);
    in_force(&world, settings(&[], &[PresenceDecision::PauseSchedules]));
    let mut app = crate::windows::helpers::refreshed(&world);
    let row = app.state().menu.clone().unwrap().schedules;
    app.dispatch(row.action).unwrap();
    let pause = app
        .state()
        .schedules_window
        .clone()
        .expect("the Schedules window is open")
        .rows
        .into_iter()
        .find(|row| row.schedule_id == CACHES)
        .and_then(|row| row.button)
        .expect("the row's Pause");
    app.dispatch(pause.action.unwrap()).unwrap();
    assert!(asks_for_presence(&app));
    assert!(world.borrow().decisions.is_empty());
    confirm(&mut app);
    assert!(!asks_for_presence(&app));
    let held = world.borrow();
    assert_eq!(held.challenges.len(), 1);
    assert_eq!(held.decisions.len(), 1);
    let (decision, assertion) = &held.decisions[0];
    assert!(matches!(
        decision,
        Decision::Schedule(choice)
            if choice.schedule_id == CACHES
                && choice.decision == ScheduleDecision::Pause { running_flows: None }
    ));
    assert!(bound(assertion.as_ref()));
}

/// With the password not allowed, the dialog is asked for biometry alone and its Touch ID area
/// names only Touch ID; a refusal for a password the runtime doesn't take says so.
#[test]
fn without_the_password_the_dialog_offers_only_touch_id() {
    let world = support::shared();
    in_force(
        &world,
        PresenceSettings {
            allow_password: false,
            ..PresenceSettings::default()
        },
    );
    let mut app =
        crate::presence::helpers::opened(&world, crate::presence::helpers::Asking::Recovery);
    app.dispatch(crate::presence::helpers::ask(
        &app,
        crate::presence::helpers::Asking::Recovery,
    ))
    .unwrap();
    assert!(matches!(
        app.state().effects.as_slice(),
        [Effect::AuthenticatePresence {
            password: false,
            ..
        }]
    ));
    let area = crate::presence::helpers::area(app.state()).unwrap();
    assert_eq!(
        area.waiting_detail,
        strings::PRESENCE_WAITING_DETAIL_TOUCH_ID
    );

    // The defaults offer the password, and the area names it.
    let world = support::shared();
    let mut app =
        crate::presence::helpers::opened(&world, crate::presence::helpers::Asking::Recovery);
    app.dispatch(crate::presence::helpers::ask(
        &app,
        crate::presence::helpers::Asking::Recovery,
    ))
    .unwrap();
    assert!(matches!(
        app.state().effects.as_slice(),
        [Effect::AuthenticatePresence { password: true, .. }]
    ));
    let area = crate::presence::helpers::area(app.state()).unwrap();
    assert_eq!(area.waiting_detail, strings::PRESENCE_WAITING_DETAIL);

    // A version approved with the password while only Touch ID counts is refused, and the page
    // says why in the core's own sentence.
    let world = support::shared();
    let mut app =
        crate::presence::helpers::opened(&world, crate::presence::helpers::Asking::Approval);
    app.dispatch(Action::Decide).unwrap();
    world.borrow_mut().channel_refusal = Some(support::presence_refused("password_not_allowed"));
    let token = support::ask(&app);
    let _ = app.dispatch(Action::ConfirmPresence {
        presence: crate::windows::helpers::presence(),
        token,
    });
    let page = crate::decision_window::helpers::page_of(&app);
    let sentence = strings::presence_refused("password_not_allowed").unwrap();
    assert!(
        matches!(&page.stage, ApprovalStage::Failed { message, .. } if message == sentence),
        "{:?}",
        page.stage
    );
    assert!(!sentence.contains('\''));
}
