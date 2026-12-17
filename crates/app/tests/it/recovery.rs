//! Integrity lockdown and the recovery from it as the app core carries them
//! (`spec/policy/chain.md`, lockdown and recovery; `spec/design/core-screens.md`, lockdown): in
//! lockdown the decision window offers the recovery page alone, with the first mismatch, what the
//! store holds and the two resolutions as a radio list, where selecting decides nothing and
//! Recover asks the channel for a challenge and the shell for presence; the recovery is sent with
//! the assertion only after the person authenticated, and the window's other pages come back
//! once the runtime is out of lockdown. It runs against the fake runtime and the fake approval
//! channel of `tests/it/support`, which refuses a recovery without the assertion, as the runtime
//! does.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, Decision, DecisionBody, DecisionPage, Effect, FailureCause,
    PresenceResult, PresenceStatus, Recovery, RecoveryStage, RecoveryView, labels, strings,
};
use overcoil_fixtures::{enum_matches, pointer, spec_json, variant_strings};
use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::ops::{
    Capability, ClientEntry, ClientKind, EnrollmentState, Integrity, LockdownCause, LockdownStatus,
    OperationName, ReviewState,
};
use overcoil_protocol::presence::PresenceMethod;
use support::{CHALLENGE, FINGERPRINT, World, core, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const SINCE: &str = "2026-09-15T07:59:00Z";

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Password,
            authenticated_at: "2026-09-15T08:01:00.000Z".to_owned(),
        }
    }

    /// The world's runtime in lockdown with `cause`.
    pub fn locked(world: &mut World, cause: LockdownCause) {
        world.runtime.integrity = Integrity::Lockdown;
        world.runtime.lockdown = Some(LockdownStatus {
            cause,
            since: SINCE.to_owned(),
        });
    }

    /// The recovery page's view, while the decision window shows it.
    pub fn shown(app: &support::Core) -> Option<RecoveryView> {
        match &app.state().decision_window.as_ref()?.page.body {
            DecisionBody::Recovery { recovery } => Some(recovery.clone()),
            _ => None,
        }
    }

    /// Opens the decision window at the recovery page.
    pub fn open(app: &mut support::Core) {
        app.dispatch(Action::OpenDecisions {
            page: Some(DecisionPage::Recovery),
        })
        .unwrap();
    }

    /// The pages the decision window lists.
    pub fn pages(app: &support::Core) -> Vec<DecisionPage> {
        support::waiting(app)
            .into_iter()
            .map(|row| row.page)
            .collect()
    }
}

use helpers::*;

#[test]
fn the_recovery_page_shows_the_first_mismatch() {
    let world = shared();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert!(!pages(&app).contains(&DecisionPage::Recovery));

    locked(&mut world.borrow_mut(), LockdownCause::HeadBehind);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(pages(&app), [DecisionPage::Recovery]);
    open(&mut app);
    let view = shown(&app).unwrap();
    assert_eq!(view.title, strings::RECOVERY_TITLE);
    assert_eq!(
        view.intro,
        strings::recovery_intro(strings::RECOVERY_BECAUSE_HEAD_BEHIND)
    );
    assert_eq!(view.stopped_title, strings::LOCKDOWN_BANNER_TITLE);
    assert_eq!(view.stopped_line, strings::RECOVERY_STOPPED_LINE);
    assert_eq!(view.cause, strings::RECOVERY_CAUSE_HEAD_BEHIND);
    // One cause, the first check that failed, when it was observed, and why nothing else is
    // listed, as one paragraph.
    assert_eq!(
        support::phrases(&view.found),
        format!(
            "{}{SINCE}{}",
            strings::recovery_found_cause(strings::RECOVERY_CAUSE_HEAD_BEHIND),
            strings::recovery_found_detail(strings::RECOVERY_DETAIL_HEAD_BEHIND)
        )
    );
    assert_eq!(view.stage, RecoveryStage::Choosing);
    assert_eq!(view.presence_area.status, PresenceStatus::Ready);
    let offered: Vec<RecoveryResolution> = view
        .choices
        .iter()
        .map(|choice| choice.resolution)
        .collect();
    assert_eq!(
        offered,
        [RecoveryResolution::Retrust, RecoveryResolution::Reset]
    );
    assert_eq!(view.choices[0].label, strings::RECOVERY_RETRUST);
    assert_eq!(view.choices[1].label, strings::RECOVERY_RESET);
    support::record_screen("engine-recovery", &app);
    // The one to pick when unsure is marked; nothing is selected for the person, so Recover
    // stays off until they select one.
    assert!(view.choices[0].detail.starts_with(strings::RECOVERY_UNSURE));
    assert_eq!(view.choices[1].detail, strings::RECOVERY_RESET_DETAIL);
    assert!(view.choices.iter().all(|choice| !choice.selected));
    assert!(!view.can_recover);
    assert_eq!(
        view.choices_note.as_deref(),
        Some(strings::RECOVERY_NONE_SELECTED)
    );
    assert_eq!(view.footnote, strings::RECOVERY_SELECT_FIRST);
    assert_eq!(view.recover_label, strings::RECOVERY_RECOVER);
    assert_eq!(view.cancel_label, strings::NOT_NOW);

    // Not now closes the window and sends nothing; the page still waits.
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(shown(&app).is_none());
    assert_eq!(pages(&app), [DecisionPage::Recovery]);
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().decisions.is_empty());
}

/// In lockdown nothing waiting can be decided: the decision window lists the recovery page
/// alone, so neither a waiting run nor a proposal can be confirmed or approved, and their pages
/// come back once the runtime no longer reports the lockdown.
#[test]
fn nothing_new_starts_while_overcoil_is_stopped() {
    let world = shared();
    world.borrow_mut().add_pending(
        "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
        "confirm",
        serde_json::Value::Null,
        serde_json::json!({"message": "hello"}),
        serde_json::json!(["/usr/bin/printf", "%s\n", "hello"]),
    );
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    let run_page = DecisionPage::Run {
        run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k9".to_owned(),
    };
    assert!(pages(&app).contains(&run_page));

    locked(&mut world.borrow_mut(), LockdownCause::RecordAltered);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(pages(&app), [DecisionPage::Recovery]);
    assert!(matches!(
        app.dispatch(Action::OpenDecisions {
            page: Some(run_page.clone())
        }),
        Err(ActionError::UnknownDecision(_))
    ));
    assert!(
        app.dispatch(Action::ShowDecision {
            page: run_page.clone()
        })
        .is_err()
    );
    // The recovery page's own button decides nothing; only the resolutions decide.
    open(&mut app);
    assert!(matches!(
        app.dispatch(Action::Decide),
        Err(ActionError::NoDecisionOpen)
    ));
    assert!(world.borrow().answers.is_empty());
    assert!(world.borrow().challenges.is_empty());
    assert!(world.borrow().decisions.is_empty());

    // Once the runtime no longer reports the lockdown, the run's page waits again.
    world.borrow_mut().runtime.integrity = Integrity::Verified;
    world.borrow_mut().runtime.lockdown = None;
    app.dispatch(Action::Refresh).unwrap();
    assert!(pages(&app).contains(&run_page));
    assert!(!pages(&app).contains(&DecisionPage::Recovery));
}

#[test]
fn selecting_decides_nothing_and_recover_asks_for_the_selected_resolution() {
    let world = shared();
    locked(&mut world.borrow_mut(), LockdownCause::RecordAltered);
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);

    // Selecting a resolution asks for nothing and sends nothing; selecting again moves it.
    app.dispatch(Action::SelectRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    app.dispatch(Action::SelectRecovery {
        resolution: RecoveryResolution::Reset,
    })
    .unwrap();
    let view = shown(&app).unwrap();
    assert!(view.choices[1].selected && !view.choices[0].selected);
    assert!(view.can_recover);
    // With one selected, the note goes and the footnote says what Recover asks.
    assert_eq!(view.choices_note, None);
    assert_eq!(view.footnote, strings::RECOVERY_ASKS);
    assert_eq!(view.stage, RecoveryStage::Choosing);
    assert!(app.state().effects.is_empty());
    assert!(world.borrow().challenges.is_empty());

    // Recover: the challenge binds the recovery with the selected resolution, and the dialog's
    // reason names it. Nothing is sent yet.
    app.dispatch(Action::ChooseRecovery {
        resolution: RecoveryResolution::Reset,
    })
    .unwrap();
    assert_eq!(
        world.borrow().challenges,
        [Decision::Recovery(Recovery {
            resolution: RecoveryResolution::Reset
        })]
    );
    assert!(world.borrow().decisions.is_empty());
    assert_eq!(
        app.state().effects,
        [Effect::AuthenticatePresence {
            reason: strings::RECOVERY_RESET_REASON.to_owned(),
            token: support::ask(&app),
            // The fake challenge expires a minute after the clock's instant.
            seconds: 60,
            password: true,
        }]
    );
    let token = support::ask(&app);
    let view = shown(&app).unwrap();
    assert_eq!(view.stage, RecoveryStage::Authenticating);
    assert_eq!(view.presence_area.status, PresenceStatus::Waiting);
    assert!(!view.can_recover);

    // While the dialog is up the selection holds still and nothing more is asked, so what goes
    // out is what the sheet showed.
    for action in [
        Action::SelectRecovery {
            resolution: RecoveryResolution::Retrust,
        },
        Action::ChooseRecovery {
            resolution: RecoveryResolution::Retrust,
        },
    ] {
        assert!(matches!(
            app.dispatch(action),
            Err(ActionError::DecisionIncomplete(_))
        ));
    }
    assert_eq!(world.borrow().challenges.len(), 1);
    assert!(shown(&app).unwrap().choices[1].selected);

    // The person authenticated: the recovery goes out with the assertion for that challenge,
    // and what waits is read again, out of lockdown.
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    let decisions = world.borrow().decisions.clone();
    assert_eq!(decisions.len(), 1);
    let (decision, assertion) = &decisions[0];
    assert_eq!(
        *decision,
        Decision::Recovery(Recovery {
            resolution: RecoveryResolution::Reset
        })
    );
    let assertion = assertion.clone().unwrap();
    assert_eq!(assertion.challenge, CHALLENGE);
    assert_eq!(assertion.decision_fingerprint, FINGERPRINT);
    assert_eq!(assertion.method, PresenceMethod::Password);
    assert!(shown(&app).is_none());
    assert!(!pages(&app).contains(&DecisionPage::Recovery));
}

#[test]
fn a_failed_authentication_or_refusal_keeps_the_lockdown_and_says_why() {
    let world = shared();
    locked(&mut world.borrow_mut(), LockdownCause::KeyMissing);
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    app.dispatch(Action::SelectRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    app.dispatch(Action::ChooseRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        [Effect::AuthenticatePresence {
            reason: strings::RECOVERY_RETRUST_REASON.to_owned(),
            token: support::ask(&app),
            // The fake challenge expires a minute after the clock's instant.
            seconds: 60,
            password: true,
        }]
    );
    // A cancelled dialog is the ready state again, with the selection kept and nothing sent.
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    let view = shown(&app).unwrap();
    assert_eq!(view.stage, RecoveryStage::Choosing);
    assert!(view.choices[0].selected && view.can_recover);

    app.dispatch(Action::ChooseRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    app.dispatch(Action::PresenceFailed {
        token: support::ask(&app),
    })
    .unwrap();
    let view = shown(&app).unwrap();
    assert_eq!(
        view.stage,
        RecoveryStage::Failed {
            cause: FailureCause::PresenceFailed,
            message: strings::PRESENCE_FAILED.to_owned()
        }
    );
    assert_eq!(
        view.presence_area.status,
        PresenceStatus::Failed {
            message: strings::PRESENCE_FAILED.to_owned()
        }
    );
    assert!(view.can_recover);
    assert!(world.borrow().decisions.is_empty());
    // Presence reported while no challenge waits is not the recovery's, and sends nothing.
    assert!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .is_err()
    );
    assert!(world.borrow().decisions.is_empty());

    // The runtime's refusal is shown on the sheet and as a notice, and the lockdown stays.
    world.borrow_mut().channel_refusal = Some(support::presence_required());
    app.dispatch(Action::ChooseRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    let error = app
        .dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap_err();
    assert!(matches!(error, ActionError::Channel(_)));
    let view = shown(&app).unwrap();
    assert!(matches!(
        view.stage,
        RecoveryStage::Failed {
            cause: FailureCause::Refused,
            ..
        }
    ));
    // The sheet says the runtime's sentence alone, never the refusal's code.
    let refusal = support::presence_required();
    assert_eq!(
        view.presence_area.status,
        PresenceStatus::Refused {
            message: refusal.message.clone()
        }
    );
    assert!(!refusal.message.contains("presence_required"));
    assert_eq!(
        app.state().notice.as_ref().unwrap().code,
        "presence_required"
    );
    assert_eq!(pages(&app), [DecisionPage::Recovery]);
}

#[test]
fn recovery_opens_only_in_lockdown() {
    let world = shared();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert!(!pages(&app).contains(&DecisionPage::Recovery));
    assert_eq!(
        app.dispatch(Action::OpenRecovery),
        Err(ActionError::NotInLockdown)
    );
    for action in [
        Action::SelectRecovery {
            resolution: RecoveryResolution::Retrust,
        },
        Action::ChooseRecovery {
            resolution: RecoveryResolution::Reset,
        },
    ] {
        assert_eq!(app.dispatch(action), Err(ActionError::NoRecoveryOpen));
    }
    assert!(shown(&app).is_none());
    assert!(world.borrow().challenges.is_empty());
}

#[test]
fn every_cause_and_resolution_has_its_text() {
    // The labels are mapped from the record schema's lists, which this walks.
    let record = spec_json("policy/record.schema.json").unwrap();
    enum_matches(
        &variant_strings(LockdownCause::ALL).unwrap(),
        pointer(&record, "/$defs/lockdown_cause/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(RecoveryResolution::ALL).unwrap(),
        pointer(&record, "/$defs/recovery_resolution/enum").unwrap(),
    )
    .unwrap();
    let distinct = |texts: Vec<&str>| {
        let mut sorted = texts.clone();
        sorted.sort_unstable();
        sorted.dedup();
        sorted.len() == texts.len() && texts.iter().all(|text| !text.is_empty())
    };
    let causes = LockdownCause::ALL;
    assert!(
        distinct(
            causes
                .iter()
                .map(|cause| labels::lockdown_cause_text(*cause).0)
                .collect()
        ),
        "each cause reads differently on the sheet"
    );
    for resolution in RecoveryResolution::ALL {
        let (label, detail) = labels::resolution_text(*resolution);
        assert!(!label.is_empty() && !detail.is_empty());
    }
    // The presence dialog names the resolution it is for.
    assert!(distinct(
        RecoveryResolution::ALL
            .iter()
            .map(|resolution| labels::resolution_reason(*resolution))
            .collect()
    ));
    // Exactly one resolution is marked as the one to pick when unsure.
    let marked: Vec<RecoveryResolution> = RecoveryResolution::ALL
        .iter()
        .copied()
        .filter(|resolution| labels::resolution_tag(*resolution).is_some())
        .collect();
    assert_eq!(marked, [RecoveryResolution::Retrust]);
}

#[test]
fn the_recovery_lists_what_the_store_holds() {
    let world = shared();
    locked(&mut world.borrow_mut(), LockdownCause::ChainBroken);
    let enrolled = ClientEntry {
        principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7ma".to_owned(),
        name: "claude-code".to_owned(),
        kind: ClientKind::Mcp,
        display_name: "Claude Code".to_owned(),
        state: EnrollmentState::Enrolled,
        capabilities: vec![Capability::CatalogueRead],
        capability_grants: Vec::new(),
        writable_roots: Vec::new(),
        created_at: "2026-09-15T08:00:00.000Z".to_owned(),
        last_seen_at: None,
        claimed_info: Default::default(),
    };
    let revoked = ClientEntry {
        principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7mb".to_owned(),
        name: "terminal".to_owned(),
        kind: ClientKind::Cli,
        display_name: "Terminal".to_owned(),
        state: EnrollmentState::Revoked,
        ..enrolled.clone()
    };
    // A request still waiting is not in the store, whatever a runtime lists.
    let waiting = ClientEntry {
        principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7mc".to_owned(),
        display_name: "Waiting".to_owned(),
        state: EnrollmentState::Pending,
        ..enrolled.clone()
    };
    world.borrow_mut().clients = Some(vec![enrolled, revoked, waiting]);
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);

    // The clients are read for the recovery page, enrolled and revoked ones alike.
    let reads: Vec<_> = world
        .borrow()
        .calls_of(OperationName::ClientList)
        .into_iter()
        .filter(|call| call.params.contains_key("states"))
        .collect();
    assert!(!reads.is_empty());
    assert!(
        reads
            .iter()
            .all(|call| call.params["states"] == serde_json::json!(["enrolled", "revoked"]))
    );

    let view = shown(&app).unwrap();
    assert_eq!(view.cause_label, strings::RECOVERY_CAUSE_LABEL);
    assert_eq!(view.cause, strings::RECOVERY_CAUSE_CHAIN_BROKEN);
    assert_eq!(view.store_label, strings::RECOVERY_STORE);
    assert_eq!(view.choices_label, strings::RECOVERY_CHOICES);

    let groups: Vec<&str> = view
        .store
        .iter()
        .map(|group| group.label.as_str())
        .collect();
    assert_eq!(
        groups,
        [
            strings::RECOVERY_FOLDERS,
            strings::RECOVERY_CLIENTS,
            strings::RECOVERY_COMMANDS,
            strings::RECOVERY_SCHEDULES
        ]
    );
    assert!(
        view.store
            .iter()
            .all(|group| group.empty == strings::RECOVERY_NONE)
    );
    let world_ref = world.borrow();
    let folders = &view.store[0].entries;
    assert_eq!(folders.len(), world_ref.roots.len());
    for (entry, root) in folders.iter().zip(&world_ref.roots) {
        assert_eq!(entry.name, root.name);
        assert_eq!(entry.detail, root.path);
    }
    let clients: Vec<(&str, &str)> = view.store[1]
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.detail.as_str()))
        .collect();
    assert_eq!(
        clients,
        [
            ("Claude Code", strings::CLIENT_CONNECTED),
            ("terminal", strings::CLIENT_DISCONNECTED)
        ]
    );
    let listed = world_ref
        .commands
        .iter()
        .filter(|entry| entry.core.review_state != Some(ReviewState::Archived))
        .count();
    assert!(listed > 0);
    assert_eq!(view.store[2].entries.len(), listed);
    assert!(
        view.store[2]
            .entries
            .iter()
            .all(|entry| !entry.name.is_empty() && !entry.detail.is_empty())
    );
    assert_eq!(view.store[3].entries.len(), world_ref.schedules.len());

    // Each choice says what it keeps and withdraws, as the resolution's own words, after when
    // to pick it for the one marked.
    for choice in &view.choices {
        let (label, detail) = labels::resolution_text(choice.resolution);
        assert_eq!(
            (choice.label.as_str(), choice.detail.clone()),
            (
                label,
                strings::recovery_choice_detail(labels::resolution_tag(choice.resolution), detail)
            )
        );
    }
}

#[test]
fn an_archived_command_is_not_listed_for_review() {
    let world = shared();
    locked(&mut world.borrow_mut(), LockdownCause::HeadBehind);
    world.borrow_mut().set_review_state(ReviewState::Archived);
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    let view = shown(&app).unwrap();
    let listed = world
        .borrow()
        .commands
        .iter()
        .filter(|entry| entry.core.review_state != Some(ReviewState::Archived))
        .count();
    assert_eq!(view.store[2].entries.len(), listed);
    assert!(listed < world.borrow().commands.len());
}

#[test]
fn the_link_opens_the_same_recovery_page() {
    let world = shared();
    locked(&mut world.borrow_mut(), LockdownCause::KeyUnreadable);
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    let opened = shown(&app).unwrap();
    app.dispatch(Action::CancelRecovery).unwrap();
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/lockdown".to_owned(),
    })
    .unwrap();
    assert_eq!(shown(&app).unwrap(), opened);
}
