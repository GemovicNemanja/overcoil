//! Approving unchanged commands again after a re-trust, as the app core carries it
//! (`spec/design/core-screens.md`, approving unchanged commands again): the commands the runtime
//! reports a prior approval for come back on one page of the decision window, first, which lists
//! each with everything its approval repeats, editable in nothing but whether a command is
//! included; Approve asks for one challenge and one presence step for
//! every checked command, and the step sent is exactly the one the challenge was issued for. It
//! runs against the fake runtime and approval channel of `tests/it/support`, which refuses the step
//! without the assertion, as the runtime does.

use crate::support;

use overcoil_app::core::{
    Action, ActionError, ApprovalStage, Decision, DecisionBody, DecisionPage, Effect, FailureCause,
    PresenceResult, PresenceStatus, Reapproval, strings,
};
use overcoil_protocol::decisions::AdmissionDecision;
use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    Integrity, LockdownCause, LockdownStatus, PriorApproval, ProfileUse, ReviewState, RunPolicy,
    SecretGrant,
};
use overcoil_protocol::presence::PresenceMethod;
use serde_json::{Map, Value, json};
use support::{CHALLENGE, FINGERPRINT, World, core, shared, words_of};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// The re-approval page's view, while the decision window shows it.
    pub fn shown(app: &support::Core) -> Option<overcoil_app::core::ReapprovalView> {
        match &app.state().decision_window.as_ref()?.page.body {
            DecisionBody::Reapproval { reapproval } => Some(reapproval.clone()),
            _ => None,
        }
    }

    /// Opens the decision window at the re-approval page.
    pub fn open(app: &mut support::Core) {
        app.dispatch(Action::OpenDecisions {
            page: Some(DecisionPage::Reapproval),
        })
        .unwrap();
    }

    /// Whether the decision window lists the re-approval page.
    pub fn offered(app: &support::Core) -> bool {
        support::waiting(app)
            .iter()
            .any(|row| row.page == DecisionPage::Reapproval)
    }

    pub const PRINT: &str = "8730cfc7-f70a-4e48-b37f-bff7d321c5e0";
    pub const REPORT: &str = "5b0f3c7e-2d4a-4e6b-8f1c-9a7d3e5b1c20";

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-30T08:01:00.000Z".to_owned(),
        }
    }

    pub fn object(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(object) => object,
            other => panic!("{other} is not an object"),
        }
    }

    /// What the replaced chain recorded for the report command: a scope of one exact input, a
    /// profile and a secret grant.
    pub fn report_prior() -> PriorApproval {
        PriorApproval {
            generation: 2,
            recorded_at: "2026-09-12T08:00:00Z".to_owned(),
            policy: RunPolicy::AllowScoped,
            target: None,
            scope: Some(object(
                json!({"kind": "exact", "inputs": {"folder": "reports"}}),
            )),
            profiles: vec![ProfileUse {
                name: "local-bin".to_owned(),
                revision: 1,
            }],
            secret_grants: vec![SecretGrant {
                slot: "report-token".to_owned(),
                variable: "REPORT_TOKEN".to_owned(),
            }],
        }
    }

    pub fn print_prior() -> PriorApproval {
        PriorApproval {
            generation: 1,
            recorded_at: "2026-09-14T09:30:00Z".to_owned(),
            policy: RunPolicy::Confirm,
            target: None,
            scope: None,
            profiles: Vec::new(),
            secret_grants: Vec::new(),
        }
    }

    /// The world after a re-trust: the example command and a second one, the report command,
    /// both unapproved in the new chain and both carrying a prior
    /// approval.
    pub fn retrusted(world: &mut World) {
        let mut report = world.commands[0].clone();
        report.core.id = Some(REPORT.to_owned());
        report.core.name = Some("log-report".to_owned());
        report.core.source.path = "log-report.md".to_owned();
        report.core.prior_approval = Some(report_prior());
        report.core.last_run = None;
        if let Some(authored) = report.authored.as_mut() {
            authored.title = "Log report".to_owned();
        }
        world.commands[0].core.prior_approval = Some(print_prior());
        world.commands.push(report);
        for entry in &mut world.commands {
            entry.core.review_state = Some(ReviewState::Proposed);
            entry.core.effective_policy = None;
        }
    }

    /// The decision that repeats a prior approval for a command of the world.
    pub fn repeating(world: &World, id: &str) -> AdmissionDecision {
        let entry = world
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(id))
            .unwrap();
        let prior = entry.core.prior_approval.clone().unwrap();
        AdmissionDecision {
            command_id: id.to_owned(),
            executable_digest: entry.core.executable_digest.clone().unwrap(),
            schema_digest: entry.core.schema_digest.clone().unwrap(),
            policy: prior.policy,
            scope: prior.scope,
            target: prior.target,
            profiles: prior
                .profiles
                .iter()
                .map(|p| object(serde_json::to_value(p).unwrap()))
                .collect(),
            secret_grants: prior
                .secret_grants
                .iter()
                .map(|g| object(serde_json::to_value(g).unwrap()))
                .collect(),
            examples_override: false,
            children: None,
            step_grants: None,
            approve_children: Vec::new(),
            reacknowledge: Vec::new(),
        }
    }

    pub fn refused(command_id: &str, reason: &str) -> ProtocolError {
        let mut details = Map::new();
        details.insert("command_id".to_owned(), Value::from(command_id));
        details.insert("reason".to_owned(), Value::from(reason));
        ProtocolError {
            code: "readmission_refused".to_owned(),
            message: "The command has no approval from before the lockdown to repeat.".to_owned(),
            field: None,
            spans: Vec::new(),
            diagnostics: Vec::new(),
            retryable: false,
            next_step: None,
            details,
        }
    }
}

use helpers::*;

/// The sheet: Summarize support inbox, with its two exact inputs, its secret and its profile;
/// then Export weekly timesheet, which asks before each run.
#[test]
fn the_canvas_reapproval_sheet_reads_as_the_design_draws_it() {
    let world = shared();
    {
        let mut world = world.borrow_mut();
        retrusted(&mut world);
        let report = world.commands.pop().unwrap();
        world.commands.insert(0, report);
        let titles = [
            ("Summarize support inbox", "summarize-inbox.md"),
            ("Export weekly timesheet", "export-timesheet.md"),
        ];
        for (entry, (title, path)) in world.commands.iter_mut().zip(titles) {
            entry.core.source.path = path.to_owned();
            if let Some(authored) = entry.authored.as_mut() {
                authored.title = title.to_owned();
            }
        }
        let prior = world.commands[0].core.prior_approval.as_mut().unwrap();
        prior.scope = Some(object(json!({
            "kind": "exact",
            "inputs": {"folder": "reports", "mailboxes": "support,billing"}
        })));
        prior.profiles = vec![ProfileUse {
            name: "homebrew".to_owned(),
            revision: 1,
        }];
        prior.secret_grants = vec![SecretGrant {
            slot: "imap_password".to_owned(),
            variable: "IMAP_PASSWORD".to_owned(),
        }];
    }
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    let view = shown(&app).unwrap();
    let rows: Vec<(&str, &str)> = view
        .commands
        .iter()
        .map(|row| (row.title.as_str(), row.detail.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "\u{2611} Summarize support inbox",
                "personal \u{b7} summarize-inbox.md \u{b7} runs on its own with saved inputs"
            ),
            (
                "\u{2611} Export weekly timesheet",
                "personal \u{b7} export-timesheet.md \u{b7} asks before each run"
            ),
        ]
    );
    let approvals: Vec<(&str, String)> = view
        .approvals
        .iter()
        .map(|fact| (fact.label.as_str(), words_of(&fact.value)))
        .collect();
    assert_eq!(
        approvals,
        [
            (
                "Summarize support inbox",
                "folder = reports \u{b7} mailboxes = support,billing".to_owned()
            ),
            (
                "Its grants",
                "imap_password \u{b7} homebrew revision 1".to_owned()
            ),
            (
                "Export weekly timesheet",
                "Confirm every run \u{b7} no secrets".to_owned()
            ),
            (
                "To change a policy",
                "Untick and review separately".to_owned()
            ),
        ]
    );
    assert_eq!(view.approve_label, "Approve 2 commands");
    support::record_screen("engine-reapproval", &app);
}

/// After a re-trust the decision window lists the re-approval page first, ahead of every
/// command's own page, and the page lists each command with everything its approval repeats.
#[test]
fn the_reapproval_page_comes_first_and_lists_the_unchanged_commands() {
    let world = shared();
    retrusted(&mut world.borrow_mut());
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert!(offered(&app));
    assert_eq!(support::waiting(&app)[0].page, DecisionPage::Reapproval);

    open(&mut app);
    let view = shown(&app).unwrap();
    assert_eq!(view.title, strings::REAPPROVAL_TITLE);
    assert_eq!(view.stage, ApprovalStage::Deciding);
    assert!(view.can_approve);
    assert_eq!(view.approve_label, strings::reapproval_approve(2));
    assert_eq!(view.intro, strings::REAPPROVAL_INTRO);
    assert_eq!(view.note, strings::REAPPROVAL_NOTE);
    let ids: Vec<&str> = view
        .commands
        .iter()
        .map(|row| row.command_id.as_str())
        .collect();
    assert_eq!(ids, [PRINT, REPORT]);
    assert!(view.commands.iter().all(|row| row.checked));
    // Everything the report command's approval repeats, as recorded, nothing editable.
    let report = &view.commands[1];
    assert_eq!(report.title, strings::checked_label("Log report", true));
    assert_eq!(
        report.detail,
        format!(
            "personal{sep}log-report.md{sep}{}",
            strings::REAPPROVAL_RUNS_SAVED,
            sep = strings::SOURCE_SEPARATOR
        )
    );
    assert_eq!(
        report.announcement,
        format!("Log report, {}", strings::POLICY_WORDS_ALLOW_SCOPED)
    );
    let print = &view.commands[0];
    assert!(print.detail.ends_with(strings::REAPPROVAL_ASKS));
    // The exact approvals: the scope, the grants, the policy, and how to change one.
    let approvals: Vec<(&str, String)> = view
        .approvals
        .iter()
        .map(|fact| (fact.label.as_str(), words_of(&fact.value)))
        .collect();
    assert_eq!(
        approvals,
        [
            (
                "Print a message",
                format!(
                    "{}{}{}",
                    strings::REAPPROVAL_CONFIRM,
                    strings::SOURCE_SEPARATOR,
                    strings::REAPPROVAL_NO_SECRETS
                )
            ),
            ("Log report", strings::input_value("folder", "reports")),
            (
                strings::REAPPROVAL_GRANTS,
                format!(
                    "report-token{}{}",
                    strings::SOURCE_SEPARATOR,
                    strings::reapproval_profile("local-bin", 1)
                )
            ),
            (
                strings::REAPPROVAL_CHANGE,
                strings::REAPPROVAL_CHANGE_HOW.to_owned()
            ),
        ]
    );

    // Opening the sheet sends nothing, and Review one by one instead closes it.
    assert!(world.borrow().challenges.is_empty());
    app.dispatch(Action::CancelReapproval).unwrap();
    assert!(shown(&app).is_none());
    assert!(world.borrow().decisions.is_empty());
}

#[test]
fn one_presence_step_sends_exactly_the_step_the_sheet_showed() {
    let world = shared();
    retrusted(&mut world.borrow_mut());
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    app.dispatch(Action::ConfirmReapproval).unwrap();
    let step = Decision::Reapproval(Reapproval {
        commands: vec![
            repeating(&world.borrow(), PRINT),
            repeating(&world.borrow(), REPORT),
        ],
    });
    assert_eq!(world.borrow().challenges, std::slice::from_ref(&step));
    assert!(world.borrow().decisions.is_empty());
    assert_eq!(
        app.state().effects,
        [Effect::AuthenticatePresence {
            reason: strings::reapproval_presence_reason(2),
            token: support::ask(&app),
            // The fake challenge expires a minute after the clock's instant.
            seconds: 60,
            password: true,
        }]
    );
    let token = support::ask(&app);
    let view = shown(&app).unwrap();
    assert_eq!(view.stage, ApprovalStage::Authenticating);
    assert!(!view.can_approve);
    assert_eq!(view.presence_area.status, PresenceStatus::Waiting);
    // While the dialog is up nothing on the sheet changes, so what goes out is what was shown.
    assert!(matches!(
        app.dispatch(Action::ToggleReapprovalCommand {
            command_id: PRINT.to_owned()
        }),
        Err(ActionError::DecisionIncomplete(_))
    ));

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    let decisions = world.borrow().decisions.clone();
    assert_eq!(decisions.len(), 1, "one decision for the whole step");
    let (decision, assertion) = &decisions[0];
    assert_eq!(*decision, step);
    let assertion = assertion.clone().unwrap();
    assert_eq!(assertion.challenge, CHALLENGE);
    assert_eq!(assertion.decision_fingerprint, FINGERPRINT);
    // The page closes and nothing is offered any more.
    assert!(shown(&app).is_none());
    app.dispatch(Action::Refresh).unwrap();
    assert!(!offered(&app));
}

#[test]
fn an_unchecked_command_is_left_out_for_its_own_review() {
    let world = shared();
    retrusted(&mut world.borrow_mut());
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    app.dispatch(Action::ToggleReapprovalCommand {
        command_id: PRINT.to_owned(),
    })
    .unwrap();
    let view = shown(&app).unwrap();
    assert!(!view.commands[0].checked && view.commands[1].checked);
    assert_eq!(view.approve_label, strings::reapproval_approve(1));
    app.dispatch(Action::ConfirmReapproval).unwrap();
    assert_eq!(
        world.borrow().challenges,
        [Decision::Reapproval(Reapproval {
            commands: vec![repeating(&world.borrow(), REPORT)],
        })]
    );
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();

    // With nothing checked there is nothing to approve, and nothing is asked.
    app.dispatch(Action::ToggleReapprovalCommand {
        command_id: REPORT.to_owned(),
    })
    .unwrap();
    let view = shown(&app).unwrap();
    assert!(!view.can_approve);
    assert_eq!(
        app.dispatch(Action::ConfirmReapproval),
        Err(ActionError::NothingToReapprove)
    );
    assert_eq!(world.borrow().challenges.len(), 1);
}

#[test]
fn a_cancelled_or_failed_dialog_sends_nothing() {
    let world = shared();
    retrusted(&mut world.borrow_mut());
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    app.dispatch(Action::ConfirmReapproval).unwrap();
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(shown(&app).unwrap().stage, ApprovalStage::Deciding);
    // An answer after the cancel reaches nothing.
    assert_eq!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        }),
        Err(ActionError::NoPresenceAsked)
    );
    app.dispatch(Action::ConfirmReapproval).unwrap();
    app.dispatch(Action::PresenceFailed {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(
        shown(&app).unwrap().stage,
        ApprovalStage::Failed {
            cause: FailureCause::PresenceFailed,
            message: strings::PRESENCE_FAILED.to_owned()
        }
    );
    assert!(world.borrow().decisions.is_empty());
    assert_eq!(
        world.borrow().challenges.len(),
        2,
        "each ask takes a new challenge"
    );
}

#[test]
fn a_refusal_names_the_command_and_the_sheet_reads_the_commands_again() {
    let world = shared();
    retrusted(&mut world.borrow_mut());
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    app.dispatch(Action::ConfirmReapproval).unwrap();
    // Meanwhile the report command stops qualifying, and the runtime refuses the step for it.
    {
        let mut world = world.borrow_mut();
        world.commands[1].core.prior_approval = None;
        world.channel_refusal = Some(refused(REPORT, "no_prior_approval"));
    }
    let error = app
        .dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap_err();
    assert!(matches!(error, ActionError::Channel(_)));
    assert!(world.borrow().decisions.is_empty(), "nothing is approved");
    let view = shown(&app).unwrap();
    assert_eq!(
        view.stage,
        ApprovalStage::Failed {
            cause: FailureCause::Refused,
            message: strings::reapproval_refused(
                "Log report",
                Some("no_prior_approval"),
                "The command has no approval from before the lockdown to repeat."
            )
        }
    );
    // The command that no longer qualifies has left the list.
    let ids: Vec<&str> = view
        .commands
        .iter()
        .map(|row| row.command_id.as_str())
        .collect();
    assert_eq!(ids, [PRINT]);
    assert_eq!(view.approve_label, strings::reapproval_approve(1));
    assert_eq!(
        app.state().notice.as_ref().unwrap().code,
        "readmission_refused"
    );
}

#[test]
fn nothing_is_offered_without_a_prior_approval() {
    let world = shared();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert!(!offered(&app));
    assert_eq!(
        app.dispatch(Action::OpenReapproval),
        Err(ActionError::NothingToReapprove)
    );
    for action in [
        Action::ConfirmReapproval,
        Action::CancelReapproval,
        Action::ToggleReapprovalCommand {
            command_id: PRINT.to_owned(),
        },
    ] {
        assert_eq!(app.dispatch(action), Err(ActionError::NoReapprovalOpen));
    }
    assert!(shown(&app).is_none());

    // A command the sheet doesn't list can't be toggled into the step.
    retrusted(&mut world.borrow_mut());
    app.dispatch(Action::Refresh).unwrap();
    open(&mut app);
    assert!(matches!(
        app.dispatch(Action::ToggleReapprovalCommand {
            command_id: "00000000-0000-4000-8000-000000000009".to_owned(),
        }),
        Err(ActionError::NotOfferedAgain(_))
    ));
    assert!(world.borrow().challenges.is_empty());
}

#[test]
fn the_flow_from_lockdown_ends_with_the_commands_approved_in_one_step() {
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.runtime.integrity = Integrity::Lockdown;
        world.runtime.lockdown = Some(LockdownStatus {
            cause: LockdownCause::HeadBehind,
            since: "2026-09-30T07:59:00Z".to_owned(),
        });
    }
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    // In lockdown nothing is offered again: the runtime reports no prior approval yet.
    assert!(!offered(&app));
    assert_eq!(
        app.dispatch(Action::OpenReapproval),
        Err(ActionError::NothingToReapprove)
    );

    // The person re-trusts the records; the runtime then offers the unchanged commands.
    app.dispatch(Action::OpenDecisions {
        page: Some(DecisionPage::Recovery),
    })
    .unwrap();
    app.dispatch(Action::SelectRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    app.dispatch(Action::ChooseRecovery {
        resolution: RecoveryResolution::Retrust,
    })
    .unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    retrusted(&mut world.borrow_mut());
    app.dispatch(Action::Refresh).unwrap();
    assert!(offered(&app));

    // Approving them together closes the page.
    open(&mut app);
    app.dispatch(Action::ConfirmReapproval).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(shown(&app).is_none());
    // Two decisions in all: the recovery, then one step for both commands.
    assert_eq!(world.borrow().decisions.len(), 2);
}
