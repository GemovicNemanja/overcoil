//! The presence dialog's answer for every kind of decision the core asks it for
//! (`spec/policy/presence.md`, `ARCHITECTURE.md` section 4.7), on the surfaces that make them: a version's
//! approval, a client's connection and a client's request in the decision window, a recovery from
//! integrity lockdown on its page, and Enable in the Commands window. A dialog the person cancels
//! returns the decision to its choices without a message, and a failed one shows the core's own
//! sentence; either sends nothing and spends the challenge, so an answer arriving afterwards sends
//! nothing either, and asking again takes a new challenge. A challenge the runtime refuses asks
//! for no presence. Decisions that need no presence ask for none. It runs against the fake
//! runtime and approval channel of `tests/it/support`.

use crate::support;

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{
    Action, ActionError, ApprovalStage, Decision, DecisionBody, Effect, FailureCause,
    LifecycleDecision, PresenceArea, PresenceResult, PresenceStatus, RecoveryStage, RecoveryView,
    State, WindowAction, strings,
};
use overcoil_protocol::decisions::{PendingEnrollment, RecoveryResolution};
use overcoil_protocol::ops::{
    ClientKind, ClientRequestKind, Integrity, LockdownCause, LockdownStatus, ReviewState,
};
use overcoil_protocol::presence::PresenceMethod;
use serde_json::json;
use support::{CHALLENGE, Core, FINGERPRINT, World, core, presence_required, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const ENROLLMENT_ID: &str = "enr_01j8x3m0a2b4c6d8e0f2g4h6j8";
    pub const REQUEST_ID: &str = "req_01j8x3n1b3c5d7e9f1g3h5j7k1";
    pub const AGENT: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6d1";

    /// Every kind of decision the core asks the presence dialog for.
    #[derive(Debug, Clone, Copy)]
    pub enum Asking {
        /// A proposed version's one tap, on its page.
        Approval,
        /// A client asking to connect, on its page.
        Enrollment,
        /// A client asking to see scheduled runs, on its page.
        Request,
        /// Recovering from integrity lockdown, on its page.
        Recovery,
        /// Enable, in the Commands window.
        Enable,
    }

    pub const ALL: [Asking; 5] = [
        Asking::Approval,
        Asking::Enrollment,
        Asking::Request,
        Asking::Recovery,
        Asking::Enable,
    ];

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:01:00.000Z".to_owned(),
        }
    }

    pub fn enrollment_request() -> PendingEnrollment {
        PendingEnrollment {
            enrollment_id: ENROLLMENT_ID.to_owned(),
            principal_id: AGENT.to_owned(),
            name: "claude-code".to_owned(),
            kind: ClientKind::Mcp,
            display_name: "Claude Code".to_owned(),
            client_version: "0.1.0".to_owned(),
            claimed_info: serde_json::Map::new(),
            pairing_code: "K7F3-QX9M".to_owned(),
            proposed_capabilities: overcoil_protocol::capabilities::proposed(ClientKind::Mcp)
                .unwrap(),
            begun_at: "2026-09-15T07:59:00.000Z".to_owned(),
            expires_at: "2026-09-15T08:09:00.000Z".to_owned(),
        }
    }

    /// The world a decision of this kind is made in.
    fn prepare(world: &mut World, asking: Asking) {
        match asking {
            Asking::Approval => {
                world.set_review_state(ReviewState::Proposed);
                let (entry, show) = world.command_mut();
                entry.core.needs_approval = Some(true);
                entry.core.approval = None;
                show.core.needs_approval = Some(true);
                show.core.approval = None;
            }
            Asking::Enrollment => world.pending_enrollments.push(enrollment_request()),
            Asking::Request => {
                world.requests = vec![crate::decision_window::helpers::pending_request(
                    REQUEST_ID,
                    ClientRequestKind::GrantCapability,
                    json!({"principal_id": AGENT, "capability": "runs.observe_scheduled"}),
                )];
            }
            Asking::Recovery => {
                world.runtime.integrity = Integrity::Lockdown;
                world.runtime.lockdown = Some(LockdownStatus {
                    cause: LockdownCause::RecordAltered,
                    since: "2026-09-15T07:59:00Z".to_owned(),
                });
            }
            Asking::Enable => {
                world.set_review_state(ReviewState::Approved);
                let (entry, show) = world.command_mut();
                entry.core.disabled = true;
                entry.core.disabled_at = Some("2026-09-15T07:00:00.000Z".to_owned());
                show.core.disabled = true;
                show.core.disabled_at = Some("2026-09-15T07:00:00.000Z".to_owned());
            }
        }
    }

    /// A core with the decision on screen, just before the person asks for it.
    pub fn opened(world: &Rc<RefCell<World>>, asking: Asking) -> Core {
        prepare(&mut world.borrow_mut(), asking);
        let mut app = core(world);
        app.dispatch(Action::Refresh).unwrap();
        match asking {
            Asking::Recovery => app.dispatch(Action::OpenDecisions { page: None }).unwrap(),
            Asking::Enable => app
                .dispatch(Action::Window {
                    act: WindowAction::OpenCommandsWindow,
                })
                .unwrap(),
            Asking::Approval | Asking::Enrollment | Asking::Request => {}
        }
        app
    }

    /// The action with which the person asks for the decision: it takes a challenge and asks
    /// the shell for presence.
    pub fn ask(app: &Core, asking: Asking) -> Action {
        match asking {
            Asking::Approval | Asking::Enrollment | Asking::Request => Action::Decide,
            Asking::Recovery => Action::ChooseRecovery {
                resolution: RecoveryResolution::Retrust,
            },
            Asking::Enable => {
                let enable = app.state().commands_window.clone().unwrap().folders[0].rows[0]
                    .lifecycle
                    .clone()
                    .expect("a command the person disabled offers Enable");
                assert!(enable.touch_id);
                enable.action.expect("Enable can be pressed")
            }
        }
    }

    fn approval(stage: &ApprovalStage) -> String {
        match stage {
            ApprovalStage::Deciding => "choosing".to_owned(),
            ApprovalStage::Authenticating => "authenticating".to_owned(),
            ApprovalStage::Sending => "sending".to_owned(),
            ApprovalStage::Failed { message, .. } => format!("failed: {message}"),
        }
    }

    /// The recovery page's view, while it shows.
    pub fn recovery(state: &State) -> Option<RecoveryView> {
        match &state.decision_window.as_ref()?.page.body {
            DecisionBody::Recovery { recovery } => Some(recovery.clone()),
            _ => None,
        }
    }

    /// Where the decision stands, as its surface shows it: at its choices, waiting for the
    /// dialog, on its way, or failed with a message. None once its page closed, and for Enable,
    /// whose row shows no stage.
    pub fn stage(state: &State, asking: Asking) -> Option<String> {
        match asking {
            Asking::Approval | Asking::Enrollment | Asking::Request => state
                .decision_window
                .as_ref()
                .map(|window| approval(&window.page.stage)),
            Asking::Recovery => recovery(state).map(|recovery| match &recovery.stage {
                RecoveryStage::Choosing => "choosing".to_owned(),
                RecoveryStage::Authenticating => "authenticating".to_owned(),
                RecoveryStage::Sending => "sending".to_owned(),
                RecoveryStage::Failed { message, .. } => format!("failed: {message}"),
            }),
            Asking::Enable => None,
        }
    }

    /// Whether the surface shows where the decision stands.
    pub fn staged(asking: Asking) -> bool {
        !matches!(asking, Asking::Enable)
    }

    /// Why the decision stopped short, from where it happened.
    pub fn cause(state: &State, asking: Asking) -> Option<FailureCause> {
        match asking {
            Asking::Approval | Asking::Enrollment | Asking::Request => {
                match &state.decision_window.as_ref()?.page.stage {
                    ApprovalStage::Failed { cause, .. } => Some(*cause),
                    _ => None,
                }
            }
            Asking::Recovery => match recovery(state)?.stage {
                RecoveryStage::Failed { cause, .. } => Some(cause),
                _ => None,
            },
            Asking::Enable => None,
        }
    }

    /// What the recovery page's Touch ID area shows.
    pub fn area(state: &State) -> Option<PresenceArea> {
        recovery(state).map(|recovery| recovery.presence_area)
    }

    /// Asserts the channel's refusal reached the person: as an error from a page, or in the
    /// Commands window's own words, which it shows in place of one.
    pub fn refused(app: &Core, asking: Asking, result: Result<(), ActionError>) {
        if staged(asking) {
            assert!(
                matches!(result, Err(ActionError::Channel(_))),
                "{asking:?}: {result:?}"
            );
        } else {
            assert_eq!(result, Ok(()), "{asking:?}");
            let window = app.state().commands_window.clone().unwrap();
            assert!(window.refusal.is_some(), "{asking:?}");
        }
    }

    pub fn asks_for_presence(state: &State) -> bool {
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    }
}

use helpers::*;

#[test]
fn a_cancelled_or_failed_dialog_sends_nothing_for_every_decision_that_asks() {
    // A cancelled dialog returns the decision to its choices with no message; a failed one
    // returns it there with the core's sentence, never the platform's text.
    let failed = format!("failed: {}", strings::PRESENCE_FAILED);
    for asking in ALL {
        let cancelled = |token| Action::PresenceCancelled { token };
        let failure = |token| Action::PresenceFailed { token };
        for (answer, after) in [
            (&cancelled as &dyn Fn(u64) -> Action, "choosing"),
            (&failure, failed.as_str()),
        ] {
            let world = shared();
            let mut app = opened(&world, asking);
            app.dispatch(ask(&app, asking)).unwrap();
            assert!(asks_for_presence(app.state()), "{asking:?}");
            assert_eq!(world.borrow().challenges.len(), 1, "{asking:?}");
            if staged(asking) {
                assert_eq!(
                    stage(app.state(), asking).as_deref(),
                    Some("authenticating"),
                    "{asking:?}"
                );
            }

            let token = support::ask(&app);
            app.dispatch(answer(token)).unwrap();
            if staged(asking) {
                assert_eq!(
                    stage(app.state(), asking).as_deref(),
                    Some(after),
                    "{asking:?} {after}"
                );
            }
            assert_eq!(app.state().notice, None, "{asking:?} {after}");
            assert!(!asks_for_presence(app.state()), "{asking:?}");
            assert!(world.borrow().decisions.is_empty(), "{asking:?}");

            // The challenge is spent: an answer arriving afterwards, or a second cancel or
            // failure, reaches no decision and sends nothing.
            for late in [
                Action::ConfirmPresence {
                    presence: presence(),
                    token,
                },
                Action::PresenceCancelled { token },
                Action::PresenceFailed { token },
            ] {
                assert_eq!(
                    app.dispatch(late),
                    Err(ActionError::NoPresenceAsked),
                    "{asking:?}"
                );
            }
            if staged(asking) {
                assert_eq!(
                    stage(app.state(), asking).as_deref(),
                    Some(after),
                    "{asking:?}: a late answer leaves the choices as they were"
                );
            }
            assert!(world.borrow().decisions.is_empty(), "{asking:?}");

            // Asking again takes a new challenge, and the person's presence sends the decision
            // once, with the assertion that answers that challenge.
            app.dispatch(ask(&app, asking)).unwrap();
            assert!(asks_for_presence(app.state()), "{asking:?}");
            assert_eq!(world.borrow().challenges.len(), 2, "{asking:?}");
            app.dispatch(Action::ConfirmPresence {
                presence: presence(),
                token: support::ask(&app),
            })
            .unwrap();
            let decisions = world.borrow().decisions.clone();
            assert_eq!(decisions.len(), 1, "{asking:?}");
            let assertion = decisions[0].1.clone().expect("sent with its assertion");
            assert_eq!(
                (
                    assertion.challenge.as_str(),
                    assertion.decision_fingerprint.as_str()
                ),
                (CHALLENGE, FINGERPRINT)
            );
            assert_eq!(
                app.dispatch(Action::ConfirmPresence {
                    presence: presence(),
                    token: support::ask(&app),
                }),
                Err(ActionError::NoPresenceAsked),
                "{asking:?}: a second answer sends nothing"
            );
            assert_eq!(world.borrow().decisions.len(), 1, "{asking:?}");
        }
    }
}

#[test]
fn the_recovery_pages_touch_id_area_says_where_the_decision_stands() {
    // Ready, waiting while the dialog is up, ready again after a cancel, the core's sentence
    // after a failure, and the refusal's own sentence when the channel refuses after presence
    // or refuses the challenge.
    let status = |state: &State| area(state).map(|area| area.status);
    let world = shared();
    let mut app = opened(&world, Asking::Recovery);
    assert_eq!(status(app.state()), Some(PresenceStatus::Ready));

    app.dispatch(ask(&app, Asking::Recovery)).unwrap();
    assert_eq!(
        area(app.state()),
        Some(PresenceArea {
            status: PresenceStatus::Waiting,
            waiting_title: strings::PRESENCE_WAITING.to_owned(),
            waiting_detail: strings::PRESENCE_WAITING_DETAIL.to_owned(),
        })
    );
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(status(app.state()), Some(PresenceStatus::Ready));

    app.dispatch(ask(&app, Asking::Recovery)).unwrap();
    app.dispatch(Action::PresenceFailed {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(
        status(app.state()),
        Some(PresenceStatus::Failed {
            message: strings::PRESENCE_FAILED.to_owned()
        })
    );

    world.borrow_mut().channel_refusal = Some(presence_required());
    app.dispatch(ask(&app, Asking::Recovery)).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap_err();
    let refused = presence_required().message;
    assert!(
        matches!(
            status(app.state()),
            Some(PresenceStatus::Refused { ref message }) if message.contains(&refused)
        ),
        "the refusal's sentence"
    );

    let world = shared();
    world.borrow_mut().challenge_refusal = Some(presence_required());
    let mut app = opened(&world, Asking::Recovery);
    app.dispatch(ask(&app, Asking::Recovery)).unwrap_err();
    assert!(
        matches!(status(app.state()), Some(PresenceStatus::Refused { .. })),
        "no challenge is a refusal, not a failed dialog"
    );
}

#[test]
fn every_failure_carries_its_cause_from_where_it_happened() {
    for asking in ALL.into_iter().filter(|asking| staged(*asking)) {
        // The dialog failed.
        let world = shared();
        let mut app = opened(&world, asking);
        app.dispatch(ask(&app, asking)).unwrap();
        app.dispatch(Action::PresenceFailed {
            token: support::ask(&app),
        })
        .unwrap();
        assert_eq!(
            cause(app.state(), asking),
            Some(FailureCause::PresenceFailed),
            "{asking:?}"
        );

        // The channel refused the decision sent with presence.
        world.borrow_mut().channel_refusal = Some(presence_required());
        app.dispatch(ask(&app, asking)).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap_err();
        assert_eq!(
            cause(app.state(), asking),
            Some(FailureCause::Refused),
            "{asking:?}"
        );

        // No challenge could be had.
        let world = shared();
        world.borrow_mut().challenge_refusal = Some(presence_required());
        let mut app = opened(&world, asking);
        app.dispatch(ask(&app, asking)).unwrap_err();
        assert_eq!(
            cause(app.state(), asking),
            Some(FailureCause::NoChallenge),
            "{asking:?}"
        );
    }
}

#[test]
fn the_presence_answers_have_a_json_form_without_the_platforms_text() {
    let world = shared();
    let mut app = opened(&world, Asking::Approval);
    app.dispatch(Action::Decide).unwrap();
    let token = support::ask(&app);
    app.dispatch_json(&format!(
        r#"{{"action": "presence_cancelled", "token": {token}}}"#
    ))
    .unwrap();
    assert_eq!(
        stage(app.state(), Asking::Approval).as_deref(),
        Some("choosing")
    );
    app.dispatch(Action::Decide).unwrap();
    let token = support::ask(&app);
    app.dispatch_json(&format!(
        r#"{{"action": "presence_failed", "token": {token}}}"#
    ))
    .unwrap();
    assert_eq!(
        stage(app.state(), Asking::Approval),
        Some(format!("failed: {}", strings::PRESENCE_FAILED))
    );
}

#[test]
fn a_refusal_after_presence_spends_the_challenge_for_every_decision_that_asks() {
    for asking in ALL {
        let world = shared();
        world.borrow_mut().channel_refusal = Some(presence_required());
        let mut app = opened(&world, asking);
        app.dispatch(ask(&app, asking)).unwrap();
        let sent = app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        });
        refused(&app, asking, sent);
        if staged(asking) {
            assert!(
                stage(app.state(), asking).is_some_and(|stage| stage.starts_with("failed")),
                "{asking:?}"
            );
        }
        // The same presence can't be sent a second time with the spent challenge.
        world.borrow_mut().channel_refusal = None;
        assert_eq!(
            app.dispatch(Action::ConfirmPresence {
                presence: presence(),
                token: support::ask(&app),
            }),
            Err(ActionError::NoPresenceAsked),
            "{asking:?}"
        );
        assert!(world.borrow().decisions.is_empty(), "{asking:?}");
    }
}

#[test]
fn a_refused_challenge_asks_for_no_presence_for_every_decision_that_asks() {
    for asking in ALL {
        let world = shared();
        world.borrow_mut().challenge_refusal = Some(presence_required());
        let mut app = opened(&world, asking);
        let asked = app.dispatch(ask(&app, asking));
        refused(&app, asking, asked);
        assert!(!asks_for_presence(app.state()), "{asking:?}");
        if staged(asking) {
            assert!(
                stage(app.state(), asking).is_some_and(|stage| stage.starts_with("failed")),
                "{asking:?}"
            );
        }
        assert_eq!(
            app.dispatch(Action::ConfirmPresence {
                presence: presence(),
                token: support::ask(&app),
            }),
            Err(ActionError::NoPresenceAsked),
            "{asking:?}"
        );
        assert!(world.borrow().challenges.is_empty(), "{asking:?}");
        assert!(world.borrow().decisions.is_empty(), "{asking:?}");
    }
}

#[test]
fn decisions_that_need_no_presence_ask_for_none() {
    // Declining a client's connection.
    let world = shared();
    world
        .borrow_mut()
        .pending_enrollments
        .push(enrollment_request());
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(!asks_for_presence(app.state()));
    assert_eq!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        }),
        Err(ActionError::NoPresenceAsked)
    );
    for answer in [
        Action::PresenceCancelled { token: 0 },
        Action::PresenceFailed { token: 0 },
    ] {
        assert_eq!(app.dispatch(answer), Err(ActionError::NoPresenceAsked));
    }

    // Disabling a command in the Commands window.
    world.borrow_mut().set_review_state(ReviewState::Approved);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::Window {
        act: WindowAction::OpenCommandsWindow,
    })
    .unwrap();
    let disable = app.state().commands_window.clone().unwrap().folders[0].rows[0]
        .lifecycle
        .clone()
        .expect("an enabled command offers Disable");
    assert!(!disable.touch_id);
    app.dispatch(disable.action.unwrap()).unwrap();
    assert!(!asks_for_presence(app.state()));

    assert!(world.borrow().challenges.is_empty());
    let decisions = world.borrow().decisions.clone();
    let sent: Vec<(&str, bool)> = decisions
        .iter()
        .map(|(decision, assertion)| {
            let kind = match decision {
                Decision::RejectClient(_) => "reject_client",
                Decision::Lifecycle(LifecycleDecision::Disable { disabled: true, .. }) => "disable",
                _ => "other",
            };
            (kind, assertion.is_some())
        })
        .collect();
    assert_eq!(sent, [("reject_client", false), ("disable", false)]);
}

/// The reasons `spec/policy/presence.md` gives a `presence_required` refusal that the person can
/// answer again, each with the sentence the decision then shows.
const REASONS: [(&str, &str); 5] = [
    (
        "missing",
        "Your Touch ID didn\u{2019}t reach Overcoil.\nTry again.",
    ),
    (
        "expired",
        "Your Touch ID came too late to count.\nTry again.",
    ),
    (
        "used",
        "That Touch ID was already used for an answer.\nTry again.",
    ),
    (
        "unknown_challenge",
        "Overcoil restarted while you answered.\nTry again.",
    ),
    (
        "decision_mismatch",
        "This changed after you looked.\nCheck it again, then answer.",
    ),
];

#[test]
fn a_presence_refusal_says_its_reason_on_every_decision_that_asks() {
    for asking in ALL {
        for (reason, sentence) in REASONS {
            let world = shared();
            world.borrow_mut().channel_refusal = Some(support::presence_refused(reason));
            let mut app = opened(&world, asking);
            app.dispatch(ask(&app, asking)).unwrap();
            let sent = app.dispatch(Action::ConfirmPresence {
                presence: presence(),
                token: support::ask(&app),
            });
            refused(&app, asking, sent);
            let shown = match asking {
                Asking::Enable => app.state().commands_window.clone().unwrap().refusal,
                _ => stage(app.state(), asking),
            };
            let expected = match asking {
                Asking::Enable => sentence.to_owned(),
                _ => format!("failed: {sentence}"),
            };
            assert_eq!(shown, Some(expected), "{asking:?}, {reason}");
            if let Asking::Recovery = asking {
                assert_eq!(
                    area(app.state()).map(|area| area.status),
                    Some(PresenceStatus::Refused {
                        message: sentence.to_owned()
                    }),
                    "{reason}"
                );
            }
        }
    }
}

#[test]
fn a_presence_refusal_says_its_reason_on_a_run_and_a_secret() {
    use crate::decision_window::helpers::{naming_secret, page_of, proposed, refreshed};
    use overcoil_app::core::SecretInput;
    use serde_json::Value;

    for (reason, sentence) in REASONS {
        let failed = |app: &Core| match page_of(app).stage {
            ApprovalStage::Failed { cause, message } => Some((cause, message)),
            _ => None,
        };

        // A `touch_id` run's confirmation.
        let world = shared();
        world.borrow_mut().add_pending(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "confirm",
            Value::Null,
            json!({"message": "hello"}),
            json!(["/usr/bin/printf", "%s\n", "hello"]),
        );
        let mut app = refreshed(&world);
        app.dispatch(Action::Decide).unwrap();
        world.borrow_mut().channel_refusal = Some(support::presence_refused(reason));
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap_err();
        assert_eq!(
            failed(&app),
            Some((FailureCause::Refused, sentence.to_owned())),
            "run, {reason}"
        );

        // A secret's value.
        let world = shared();
        proposed(&world);
        naming_secret(&world, "slack_token");
        let mut app = refreshed(&world);
        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        world.borrow_mut().channel_refusal = Some(support::presence_refused(reason));
        app.set_secret(SecretInput::new("xoxb-fake-0e7a".to_owned()))
            .unwrap_err();
        assert_eq!(
            failed(&app),
            Some((FailureCause::Refused, sentence.to_owned())),
            "secret, {reason}"
        );
        assert!(world.borrow().keychain.is_empty(), "{reason}");
    }
}

#[test]
fn a_refusal_the_core_doesnt_name_keeps_the_runtimes_sentence() {
    // `malformed` arrives as `invalid_params`, so a `presence_required` naming it, a reason the
    // core doesn't know, one with no reason, and another code with a named reason all keep the
    // runtime's own sentence.
    let mut other_code = support::refusal("invalid_params", "The params aren\u{2019}t valid.");
    other_code
        .details
        .insert("reason".to_owned(), json!("missing"));
    let mut not_text = presence_required();
    not_text.details.insert("reason".to_owned(), json!(7));
    for refusal in [
        support::presence_refused("malformed"),
        support::presence_refused("a_reason_from_a_later_runtime"),
        presence_required(),
        not_text,
        other_code,
    ] {
        for asking in ALL {
            let world = shared();
            world.borrow_mut().channel_refusal = Some(refusal.clone());
            let mut app = opened(&world, asking);
            app.dispatch(ask(&app, asking)).unwrap();
            let sent = app.dispatch(Action::ConfirmPresence {
                presence: presence(),
                token: support::ask(&app),
            });
            refused(&app, asking, sent);
            // A version's approval refused for anything but presence says it in its box.
            let boxed = matches!(asking, Asking::Approval) && refusal.code != "presence_required";
            let shown = match asking {
                Asking::Enable => app.state().commands_window.clone().unwrap().refusal,
                Asking::Approval if boxed => app
                    .state()
                    .decision_window
                    .clone()
                    .map(|window| window.page)
                    .and_then(|page| page.refused)
                    .map(|refused| refused.text),
                _ => stage(app.state(), asking)
                    .and_then(|stage| stage.strip_prefix("failed: ").map(str::to_owned)),
            };
            assert_eq!(
                shown.as_deref(),
                Some(refusal.message.as_str()),
                "{asking:?}, {:?}",
                refusal.details
            );
        }
    }
}
