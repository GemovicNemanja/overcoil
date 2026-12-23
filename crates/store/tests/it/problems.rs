//! The problem log through a real store (`spec/storage/transactions.md`, problems): each
//! transaction that ends a run or blocks an occurrence records its problem in its own commit, or
//! none where the contract says none; a refused decision is kept in a commit of its own; the
//! commits that resolve a problem resolve it once, in the contract's order of precedence; the
//! reads filter and page; and the retention job deletes a problem its lifetime after it was
//! recorded. Which refusal records a problem and what a problem says when it is served are the
//! runtime's tests (`crates/runtime/tests/it/problems.rs`).

use crate::support;

use overcoil_fixtures::Manifest;
use overcoil_protocol::ops::{ClientKind, Source};
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::invocation::{ConfirmationPolicy, ConfirmationState};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{Admission, Payload, Policy, RootRegistration};
use overcoil_store::problems::{
    Deciding, ProblemQuery, ProblemRow, ProblemState, RefusedDecision, kind,
};
use overcoil_store::runs::{
    Dispatch, DispatchDecision, Finish, NewConfirmation, NewRun, PrincipalRow, Request,
    RequestDecision, never,
};
use overcoil_store::schedules::{Claim, never as never_scheduled};
use overcoil_store::tombstones::{Archive, Tombstone};
use serde_json::json;
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const ROOT: &str = "root_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const COMMAND: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const OTHER: &str = "5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d";
    pub const SCHEDULE: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    /// A schedule's definition as the claim reads it back.
    pub const DEFINITION: &str = r#"{"overcoil_schedule":1,"timing":{"kind":"daily","times":["09:00"],"time_zone":"UTC"},"inputs":{}}"#;
    pub const FINGERPRINT: &str =
        "fb1509f433e0a386096248b2266fccb57cabbce5b3fb2697c4f41349d92deb2f";

    /// A store with the principal's row and the root registered.
    pub fn prepared(name: &str) -> (TempSupport, Store) {
        let temp = TempSupport::new(name);
        let mut store =
            Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PRINCIPAL.to_owned(),
                name: "local".to_owned(),
                kind: ClientKind::Cli,
                display_name: "Local".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [7; 32],
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::RootRegistration(RootRegistration {
                    name: "fixtures".to_owned(),
                    path: "/tmp/fixtures".to_owned(),
                    root_id: ROOT.to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
        (temp, store)
    }

    pub fn rejected(code: &str) -> String {
        json!({
            "code": code,
            "message": "refused",
            "field": null,
            "spans": [],
            "diagnostics": [],
            "retryable": false,
            "next_step": null,
            "details": {}
        })
        .to_string()
    }

    /// Requests a run of `command`, requested at `at`, and decides it as `decision` says.
    pub fn request(
        store: &mut Store,
        run_id: &str,
        command: &str,
        at: i64,
        decision: RequestDecision,
    ) {
        let request_id = format!("req-{run_id}");
        store
            .request_run(
                &Request {
                    principal_id: PRINCIPAL.to_owned(),
                    request_id: request_id.clone(),
                    op: "run.request".to_owned(),
                    params_digest: "0".repeat(64),
                    submitted_at: at,
                },
                &NewRun {
                    run_id: run_id.to_owned(),
                    command_id: command.to_owned(),
                    root_id: ROOT.to_owned(),
                    path: "base.md".to_owned(),
                    name: "base-command".to_owned(),
                    title: None,
                    principal_id: PRINCIPAL.to_owned(),
                    request_id,
                    requested_at: at,
                    full_file_revision: "1".repeat(64),
                    executable_digest: "2".repeat(64),
                    schema_digest: "3".repeat(64),
                    inputs_json: "{}".to_owned(),
                    flow: false,
                },
                |_| decision,
                &mut never,
            )
            .unwrap();
    }

    pub fn awaiting(confirmation_id: &str, at: i64) -> RequestDecision {
        RequestDecision::AwaitingConfirmation(NewConfirmation {
            confirmation_id: confirmation_id.to_owned(),
            fingerprint: FINGERPRINT.to_owned(),
            policy: ConfirmationPolicy::Confirm,
            target_json: "null".to_owned(),
            created_at: at,
            expires_at: at + 300_000,
        })
    }

    /// Takes a run of `command`, requested at `at`, to `starting`, through its confirmation and
    /// the dispatch of `spec/policy/fixtures/invocations.json`'s invocation.
    pub fn starting(store: &mut Store, run_id: &str, command: &str, at: i64) {
        let confirmation = format!("cfm_{}", &run_id[4..]);
        request(store, run_id, command, at, awaiting(&confirmation, at));
        store.confirm_run(run_id, at, &mut never).unwrap();
        let manifest = Manifest::load("policy", "invocations").unwrap();
        let invocation = &manifest.document["invocations"]["report"];
        store
            .dispatch_run(
                run_id,
                at + 1,
                |_| {
                    DispatchDecision::Dispatch(Dispatch {
                        fingerprint: FINGERPRINT.to_owned(),
                        decided_at: at + 1,
                        basis_json: invocation["basis"].to_string(),
                        confirmation_id: Some(confirmation.clone()),
                        invocation_json: invocation.to_string(),
                    })
                },
                &mut never,
            )
            .unwrap();
    }

    /// The finish of a process at `at`: `succeeded` with exit 0, or `failed` with exit 2.
    pub fn finish(state: &str, at: i64) -> Finish {
        Finish {
            state: state.to_owned(),
            ended_at: at,
            exit_code: Some(if state == "succeeded" { 0 } else { 2 }),
            signal: None,
            spawn_error: None,
            duration_ms: Some(1),
            stdout: None,
            stderr: None,
            result_file: None,
            result_status: None,
            result: None,
            rejection_json: None,
            artifacts: Vec::new(),
            metadata_only: false,
            outputs_accepted: None,
            reported: None,
        }
    }

    /// Runs `command` from its request at `requested_at` to its finish in `state` at `ended_at`.
    pub fn ran(
        store: &mut Store,
        run_id: &str,
        command: &str,
        (requested_at, ended_at): (i64, i64),
        state: &str,
    ) {
        starting(store, run_id, command, requested_at);
        assert!(
            store
                .finish_run(run_id, &finish(state, ended_at), &mut never)
                .unwrap()
        );
    }

    pub fn all(store: &Store) -> Vec<ProblemRow> {
        store
            .problems(&ProblemQuery {
                kinds: [
                    kind::DECISION_REFUSED,
                    kind::RUN_REJECTED,
                    kind::RUN_FAILED,
                    kind::OCCURRENCE_BLOCKED,
                ]
                .map(str::to_owned)
                .to_vec(),
                command_id: None,
                state: ProblemState::All,
                after: None,
                limit: 100,
            })
            .unwrap()
    }

    pub fn only(store: &Store) -> ProblemRow {
        let mut rows = all(store);
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.remove(0)
    }

    pub fn refused(store: &mut Store, id: &str, operation: &str, command: Option<&str>, at: i64) {
        store
            .record_refused_decision(&RefusedDecision {
                problem_id: format!("prb_{id:0>26}"),
                recorded_at: at,
                operation: operation.to_owned(),
                stage: "decision".to_owned(),
                command_id: command.map(str::to_owned),
                error_json: rejected("presence_required"),
            })
            .unwrap();
    }

    pub fn resolved_by(store: &Store, id: &str) -> Option<String> {
        store
            .problem(&format!("prb_{id:0>26}"))
            .unwrap()
            .unwrap()
            .resolved_by
    }

    pub fn admission(command: &str, generation: u64) -> Payload {
        Payload::Admission(Admission {
            buttons: None,
            command_id: command.to_owned(),
            executable_digest: "2".repeat(64),
            full_file_revision: "1".repeat(64),
            generation,
            policy: Policy::Confirm,
            profiles: Vec::new(),
            root: ROOT.to_owned(),
            schema_digest: "3".repeat(64),
            scope: None,
            secret_grants: Vec::new(),
            source: Source {
                root: "fixtures".to_owned(),
                path: "base.md".to_owned(),
            },
            target: None,
            examples: None,
            flow: None,
        })
    }

    /// An enabled schedule of `COMMAND` at revision 1, written as the claim reads it, and a
    /// scheduled run of it queued with its occurrence due at `due_at`.
    pub fn scheduled(temp: &TempSupport, run_id: &str, due_at: i64) {
        let conn = temp.raw();
        conn.execute(
            "INSERT OR IGNORE INTO schedules (schedule_id, command_id, revision, definition_json,
                state, proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, 'enabled', NULL, 0, 0, 0, 0)",
            rusqlite::params![SCHEDULE, COMMAND, DEFINITION],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                schedule_id, state, requested_at, full_file_revision, executable_digest,
                schema_digest, inputs_json, last_output_seq)
             VALUES (?1, ?2, ?3, 'base.md', 'base-command', 'schedule', ?4, 'queued', ?5, ?6,
                ?6, ?6, '{}', 0)",
            rusqlite::params![run_id, COMMAND, ROOT, SCHEDULE, due_at, "1".repeat(64)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES (?1, 1, ?2, 'queued', NULL, ?3, ?2)",
            rusqlite::params![SCHEDULE, due_at, run_id],
        )
        .unwrap();
    }

    pub fn dispatched(store: &mut Store, run_id: &str, decision: DispatchDecision) {
        store
            .dispatch_run(run_id, NOW_MS + 10, |_| decision, &mut never)
            .unwrap();
    }
}

use helpers::*;

/// A run refused at its request records a `run_rejected` problem about it and its command; a run
/// the person declined, one cancelled before dispatch and one that waits record none.
#[test]
fn a_refused_run_records_its_problem_and_the_persons_answers_none() {
    let (_temp, mut store) = prepared("problems-refused");
    let refused = "run_01j8x3n1b3c5d7e9f1g3h5j7r1";
    request(
        &mut store,
        refused,
        COMMAND,
        NOW_MS,
        RequestDecision::Rejected {
            error_json: rejected("not_approved"),
        },
    );
    let declined = "run_01j8x3n1b3c5d7e9f1g3h5j7r2";
    request(
        &mut store,
        declined,
        COMMAND,
        NOW_MS,
        awaiting("cfm_01j8x3n1b3c5d7e9f1g3h5j7r2", NOW_MS),
    );
    store
        .decline_run(declined, &rejected("confirmation_declined"), NOW_MS + 1)
        .unwrap();
    let cancelled = "run_01j8x3n1b3c5d7e9f1g3h5j7r3";
    request(
        &mut store,
        cancelled,
        COMMAND,
        NOW_MS,
        RequestDecision::Queued,
    );
    store
        .cancel_run(cancelled, Some(PRINCIPAL), NOW_MS + 2, &mut never)
        .unwrap();
    let row = only(&store);
    assert_eq!(row.kind, kind::RUN_REJECTED);
    assert_eq!(row.run_id.as_deref(), Some(refused));
    assert_eq!(row.command_id.as_deref(), Some(COMMAND));
    assert_eq!(row.recorded_at, NOW_MS);
    assert!(row.problem_id.starts_with("prb_") && row.problem_id.len() == 30);
    assert_eq!(
        (row.decision, row.stage, row.error_json, row.occurrence),
        (None, None, None, None),
        "a run's problem copies nothing of the run"
    );
    assert_eq!(
        store.problem_of_run(refused).unwrap().unwrap().kind,
        row.kind
    );
    assert_eq!(store.problem_of_run(declined).unwrap(), None);
}

/// A run that finishes `failed` records a `run_failed` problem in the finish's commit; one that
/// succeeds records none.
#[test]
fn a_failed_finish_records_its_problem() {
    let (_temp, mut store) = prepared("problems-failed");
    let failed = "run_01j8x3n1b3c5d7e9f1g3h5j7f1";
    ran(&mut store, failed, COMMAND, (NOW_MS, NOW_MS + 5), "failed");
    let row = only(&store);
    assert_eq!(row.kind, kind::RUN_FAILED);
    assert_eq!(row.run_id.as_deref(), Some(failed));
    assert_eq!(row.recorded_at, NOW_MS + 5);
    assert_eq!(row.resolved_by, None);
    ran(
        &mut store,
        "run_01j8x3n1b3c5d7e9f1g3h5j7f2",
        OTHER,
        (NOW_MS, NOW_MS + 6),
        "succeeded",
    );
    assert_eq!(all(&store).len(), 1);
}

/// `later_success`: a run of the command requested after the problem was recorded resolves it
/// when it succeeds; one requested before, or of another command, resolves nothing, and neither
/// does a later success resolve a refused decision.
#[test]
fn only_a_later_success_of_the_same_command_resolves() {
    let (_temp, mut store) = prepared("problems-later");
    let failed = "run_01j8x3n1b3c5d7e9f1g3h5j7l1";
    ran(
        &mut store,
        failed,
        COMMAND,
        (NOW_MS, NOW_MS + 100),
        "failed",
    );
    refused(
        &mut store,
        "1",
        "decision.admit",
        Some(COMMAND),
        NOW_MS + 100,
    );
    // Requested before the problem was recorded, it succeeds after it.
    ran(
        &mut store,
        "run_01j8x3n1b3c5d7e9f1g3h5j7l2",
        COMMAND,
        (NOW_MS + 50, NOW_MS + 200),
        "succeeded",
    );
    ran(
        &mut store,
        "run_01j8x3n1b3c5d7e9f1g3h5j7l3",
        OTHER,
        (NOW_MS + 300, NOW_MS + 400),
        "succeeded",
    );
    let problem = store.problem_of_run(failed).unwrap().unwrap();
    assert_eq!(problem.resolved_by, None);
    ran(
        &mut store,
        "run_01j8x3n1b3c5d7e9f1g3h5j7l4",
        COMMAND,
        (NOW_MS + 500, NOW_MS + 600),
        "succeeded",
    );
    let problem = store.problem_of_run(failed).unwrap().unwrap();
    assert_eq!(problem.resolved_by.as_deref(), Some("later_success"));
    assert_eq!(problem.resolved_at, Some(NOW_MS + 600));
    assert_eq!(resolved_by(&store, "1"), None);
}

/// `approved` and `archived`: an admission resolves every open problem of its command, a
/// refused decision's included, and an archive resolves the rest; a problem resolves once.
#[test]
fn an_admission_and_an_archive_resolve_their_commands_problems_once() {
    let (_temp, mut store) = prepared("problems-approved");
    let failed = "run_01j8x3n1b3c5d7e9f1g3h5j7a1";
    ran(&mut store, failed, COMMAND, (NOW_MS, NOW_MS + 1), "failed");
    refused(
        &mut store,
        "1",
        "decision.disable_command",
        Some(COMMAND),
        NOW_MS + 2,
    );
    refused(
        &mut store,
        "2",
        "decision.disable_command",
        Some(OTHER),
        NOW_MS + 2,
    );
    store.append(admission(COMMAND, 1), NOW_MS + 10).unwrap();
    assert_eq!(resolved_by(&store, "1").as_deref(), Some("approved"));
    assert_eq!(
        store
            .problem_of_run(failed)
            .unwrap()
            .unwrap()
            .resolved_by
            .as_deref(),
        Some("approved")
    );
    assert_eq!(resolved_by(&store, "2"), None);
    store
        .archive_command(
            &Archive {
                revision: NewRevision {
                    command_id: OTHER.to_owned(),
                    full_file_revision: "4".repeat(64),
                    origin: RevisionOrigin::External,
                    written_by: None,
                    first_observed_at: NOW_MS,
                    source: b"abc".to_vec(),
                },
                tombstone: Tombstone {
                    command_id: OTHER.to_owned(),
                    archived_at: NOW_MS + 20,
                    root_id: ROOT.to_owned(),
                    path: "other.md".to_owned(),
                    full_file_revision: "4".repeat(64),
                    archived_by: None,
                    restored_at: None,
                },
            },
            None,
            NOW_MS + 20,
            &mut |_| false,
        )
        .unwrap();
    assert_eq!(resolved_by(&store, "2").as_deref(), Some("archived"));
    store.append(admission(COMMAND, 2), NOW_MS + 30).unwrap();
    let first = store
        .problem(&format!("prb_{:0>26}", "1"))
        .unwrap()
        .unwrap();
    assert_eq!(first.resolved_at, Some(NOW_MS + 10), "resolved once");
}

/// `decided`: a decision's own commit resolves the refused decisions of its operation about a
/// command it names, and those of its operation that name none; another operation resolves
/// nothing; and an admission that is also the same decision resolves as `approved`, the earlier
/// in the order. A decision whose commit didn't resolve its refusals resolves them in a commit of
/// its own.
#[test]
fn a_decision_resolves_the_refusals_it_makes_again() {
    let (_temp, mut store) = prepared("problems-decided");
    refused(
        &mut store,
        "1",
        "decision.disable_command",
        Some(COMMAND),
        NOW_MS,
    );
    refused(
        &mut store,
        "2",
        "decision.disable_command",
        Some(OTHER),
        NOW_MS,
    );
    refused(&mut store, "3", "decision.enroll_client", None, NOW_MS);
    refused(&mut store, "4", "decision.admit", Some(COMMAND), NOW_MS);
    store.set_deciding(Some(Deciding {
        operation: "decision.disable_command".to_owned(),
        commands: vec![COMMAND.to_owned()],
    }));
    store
        .append(
            Payload::RootRegistration(RootRegistration {
                name: "more".to_owned(),
                path: "/tmp/more".to_owned(),
                root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7m0".to_owned(),
            }),
            NOW_MS + 1,
        )
        .unwrap();
    assert_eq!(resolved_by(&store, "1").as_deref(), Some("decided"));
    assert_eq!(resolved_by(&store, "2"), None);
    assert_eq!(resolved_by(&store, "3"), None);
    store.set_deciding(Some(Deciding {
        operation: "decision.admit".to_owned(),
        commands: vec![COMMAND.to_owned()],
    }));
    store.append(admission(COMMAND, 1), NOW_MS + 2).unwrap();
    assert_eq!(resolved_by(&store, "4").as_deref(), Some("approved"));
    store.set_deciding(None);
    let retention = Deciding {
        operation: "decision.retention".to_owned(),
        commands: Vec::new(),
    };
    assert_eq!(store.resolve_decided(&retention, NOW_MS + 3).unwrap(), 0);
    let enrolled = Deciding {
        operation: "decision.enroll_client".to_owned(),
        commands: Vec::new(),
    };
    assert_eq!(store.resolve_decided(&enrolled, NOW_MS + 4).unwrap(), 1);
    assert_eq!(resolved_by(&store, "3").as_deref(), Some("decided"));
    assert_eq!(store.resolve_decided(&enrolled, NOW_MS + 5).unwrap(), 0);
}

/// A refused decision's problem is one row in a commit of its own: no record, no consumed
/// challenge, and exactly the error object it was given.
#[test]
fn a_refused_decision_is_kept_alone() {
    let (temp, mut store) = prepared("problems-alone");
    let records = store.records().unwrap().len();
    refused(&mut store, "1", "decision.secret_set", None, NOW_MS);
    assert_eq!(store.records().unwrap().len(), records);
    let row = only(&store);
    assert_eq!(row.kind, kind::DECISION_REFUSED);
    assert_eq!(row.decision.as_deref(), Some("decision.secret_set"));
    assert_eq!(row.stage.as_deref(), Some("decision"));
    assert_eq!(row.error_json, Some(rejected("presence_required")));
    assert_eq!((row.command_id, row.run_id), (None, None));
    let consumed: i64 = temp
        .raw()
        .query_row(
            "SELECT count(*) FROM presence_challenges WHERE consumed_at IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(consumed, 0);
}

/// A scheduled run refused at its boundary records one problem, its occurrence's, with no run
/// problem of its own; a quiet block records none; a block for a reason that isn't quiet records
/// one with no run named on the row, which the occurrence holds.
#[test]
fn a_blocked_occurrence_stands_for_its_refused_run() {
    let (temp, mut store) = prepared("problems-occurrence");
    let refused = "run_01j8x3n1b3c5d7e9f1g3h5j7o1";
    scheduled(&temp, refused, NOW_MS);
    dispatched(
        &mut store,
        refused,
        DispatchDecision::Refuse {
            error_json: rejected("full_disk_access_missing"),
            confirmation: ConfirmationState::Invalidated,
        },
    );
    let row = only(&store);
    assert_eq!(row.kind, kind::OCCURRENCE_BLOCKED);
    assert_eq!(row.occurrence, Some((SCHEDULE.to_owned(), 1, NOW_MS)));
    assert_eq!(row.run_id, None);
    assert_eq!(row.command_id.as_deref(), Some(COMMAND));
    assert_eq!(store.problem_of_run(refused).unwrap(), Some(row));
    let occurrence = store
        .problem_occurrence(SCHEDULE, 1, NOW_MS)
        .unwrap()
        .unwrap();
    assert_eq!(
        occurrence.reason.as_deref(),
        Some("full_disk_access_missing")
    );
    assert_eq!(occurrence.run_id.as_deref(), Some(refused));
    for (index, (reason, cause, recorded)) in [
        ("overlap", None, false),
        ("paused", Some("person"), false),
        ("revised", None, false),
        ("paused", Some("interrupted_run"), true),
        ("needs_review", Some("file_changed"), true),
    ]
    .into_iter()
    .enumerate()
    {
        let run_id = format!("run_01j8x3n1b3c5d7e9f1g3h5j7p{index}");
        let due_at = NOW_MS + 60_000 * (i64::try_from(index).unwrap() + 1);
        scheduled(&temp, &run_id, due_at);
        let before = all(&store).len();
        dispatched(
            &mut store,
            &run_id,
            DispatchDecision::Block {
                reason: reason.to_owned(),
                cause: cause.map(str::to_owned),
            },
        );
        assert_eq!(
            all(&store).len(),
            before + usize::from(recorded),
            "{reason}"
        );
    }
}

/// The claim records a problem for an occurrence it blocks, at the claim's instant.
#[test]
fn a_claim_that_blocks_records_the_occurrences_problem() {
    let (temp, mut store) = prepared("problems-claim");
    temp.raw()
        .execute(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, 'enabled', NULL, 0, 0, 0, 0)",
            rusqlite::params![SCHEDULE, COMMAND, DEFINITION],
        )
        .unwrap();
    store
        .claim_occurrence(
            SCHEDULE,
            1,
            NOW_MS,
            &Claim::Blocked {
                reason: "missing_input".to_owned(),
                cause: None,
            },
            NOW_MS + 7,
            &mut never_scheduled,
        )
        .unwrap();
    let row = only(&store);
    assert_eq!(row.kind, kind::OCCURRENCE_BLOCKED);
    assert_eq!(row.recorded_at, NOW_MS + 7);
    assert_eq!(row.command_id.as_deref(), Some(COMMAND));
}

/// Recovery records the problems of what it ends: a run that waited for its confirmation ends
/// rejected, a running one interrupted, and a queued scheduled run's occurrence blocked with
/// `runtime_restarted`.
#[test]
fn recovery_records_what_it_ends() {
    let (temp, mut store) = prepared("problems-recover");
    let waiting = "run_01j8x3n1b3c5d7e9f1g3h5j7w1";
    request(
        &mut store,
        waiting,
        COMMAND,
        NOW_MS,
        awaiting("cfm_01j8x3n1b3c5d7e9f1g3h5j7w1", NOW_MS),
    );
    let running = "run_01j8x3n1b3c5d7e9f1g3h5j7w2";
    starting(&mut store, running, OTHER, NOW_MS);
    let queued = "run_01j8x3n1b3c5d7e9f1g3h5j7w3";
    scheduled(&temp, queued, NOW_MS);
    store.recover(NOW_MS + 1_000).unwrap();
    let mut kinds: Vec<(String, Option<String>)> = all(&store)
        .into_iter()
        .map(|row| (row.kind, row.run_id))
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        [
            (kind::OCCURRENCE_BLOCKED.to_owned(), None),
            (kind::RUN_FAILED.to_owned(), Some(running.to_owned())),
            (kind::RUN_REJECTED.to_owned(), Some(waiting.to_owned())),
        ]
    );
    assert!(
        all(&store)
            .iter()
            .all(|row| row.recorded_at == NOW_MS + 1_000)
    );
}

/// The reads select by kind, command and state, newest first and then by problem ID, and a page
/// resumes after the place it ended.
#[test]
fn the_reads_filter_and_resume() {
    let (_temp, mut store) = prepared("problems-reads");
    refused(&mut store, "1", "decision.admit", Some(COMMAND), NOW_MS);
    refused(&mut store, "2", "decision.admit", Some(COMMAND), NOW_MS);
    refused(&mut store, "3", "decision.admit", Some(OTHER), NOW_MS + 1);
    ran(
        &mut store,
        "run_01j8x3n1b3c5d7e9f1g3h5j7q1",
        COMMAND,
        (NOW_MS, NOW_MS + 2),
        "failed",
    );
    store
        .resolve_decided(
            &Deciding {
                operation: "decision.admit".to_owned(),
                commands: vec![OTHER.to_owned()],
            },
            NOW_MS + 3,
        )
        .unwrap();
    let query = |kinds: &[&str], command: Option<&str>, state, after, limit| {
        store
            .problems(&ProblemQuery {
                kinds: kinds.iter().map(|kind| (*kind).to_owned()).collect(),
                command_id: command.map(str::to_owned),
                state,
                after,
                limit,
            })
            .unwrap()
            .into_iter()
            .map(|row| row.problem_id)
            .collect::<Vec<_>>()
    };
    let id = |n: &str| format!("prb_{n:0>26}");
    let refused_kind = [kind::DECISION_REFUSED];
    assert_eq!(
        query(&refused_kind, None, ProblemState::All, None, 10),
        [id("3"), id("1"), id("2")]
    );
    assert_eq!(
        query(&refused_kind, None, ProblemState::Open, None, 10),
        [id("1"), id("2")]
    );
    assert_eq!(
        query(&refused_kind, None, ProblemState::Resolved, None, 10),
        [id("3")]
    );
    assert_eq!(
        query(&refused_kind, Some(OTHER), ProblemState::Open, None, 10),
        Vec::<String>::new()
    );
    assert_eq!(
        query(
            &[kind::RUN_FAILED],
            Some(COMMAND),
            ProblemState::All,
            None,
            10
        )
        .len(),
        1
    );
    assert_eq!(
        query(&refused_kind, None, ProblemState::All, None, 2),
        [id("3"), id("1")]
    );
    assert_eq!(
        query(
            &refused_kind,
            None,
            ProblemState::All,
            Some((NOW_MS, id("1"))),
            2
        ),
        [id("2")]
    );
}

/// The retention job deletes a problem once its lifetime has passed since it was recorded,
/// resolved or not, and keeps a younger one and the run it pointed at.
#[test]
fn retention_deletes_problems_past_their_lifetime() {
    let (_temp, mut store) = prepared("problems-retention");
    let day = 86_400_000;
    let failed = "run_01j8x3n1b3c5d7e9f1g3h5j7t1";
    ran(&mut store, failed, COMMAND, (NOW_MS, NOW_MS + 1), "failed");
    store.append(admission(COMMAND, 1), NOW_MS + 2).unwrap();
    refused(
        &mut store,
        "1",
        "decision.admit",
        Some(OTHER),
        NOW_MS + 3 * day,
    );
    store.set_problem_keep_days(2);
    let swept = store
        .retention_batch(NOW_MS + 2 * day, &mut |_| false)
        .unwrap();
    assert_eq!(
        swept.problems_removed, 0,
        "at the lifetime, a problem is kept"
    );
    let swept = store
        .retention_batch(NOW_MS + 2 * day + 2, &mut |_| false)
        .unwrap();
    assert_eq!(swept.problems_removed, 1);
    assert_eq!(store.problem_of_run(failed).unwrap(), None);
    assert!(store.run(failed).unwrap().is_some(), "the run stays");
    assert_eq!(all(&store).len(), 1);
}

/// A reader that starts at the last problem's position reads only the problems recorded after
/// it, in the order they were recorded, whatever their instants say, each with a position that
/// moves on; the runtime log reads the problems to log this way.
#[test]
fn problems_after_a_position_are_read_in_the_order_they_were_recorded() {
    let (_temp, mut store) = prepared("problems-after");
    assert_eq!(store.last_problem_position().unwrap(), 0);
    refused(
        &mut store,
        "1",
        "decision.admit",
        Some(COMMAND),
        NOW_MS + 50,
    );
    let start = store.last_problem_position().unwrap();
    assert!(start > 0);
    // Recorded later with an earlier instant: still read after the first.
    refused(&mut store, "2", "decision.admit", Some(OTHER), NOW_MS + 10);
    refused(&mut store, "3", "decision.admit", None, NOW_MS + 20);
    let after = store.problems_after(start, 10).unwrap();
    let ids: Vec<&str> = after
        .iter()
        .map(|(_, row)| row.problem_id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "prb_00000000000000000000000002",
            "prb_00000000000000000000000003"
        ]
    );
    assert!(after[0].0 > start && after[1].0 > after[0].0);
    assert_eq!(after[0].1.kind, kind::DECISION_REFUSED);
    // A limit reads the first ones, and the last position reads none.
    assert_eq!(store.problems_after(start, 1).unwrap().len(), 1);
    assert!(
        store
            .problems_after(store.last_problem_position().unwrap(), 10)
            .unwrap()
            .is_empty()
    );
}
