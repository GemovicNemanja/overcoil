//! The run transactions through a real store: request, confirm, decline, expire, dispatch,
//! started, output, cancel and finish. The crash points of `spec/storage/crash-points.json` for
//! those transactions are each walked by stopping the transaction at the point as a killed
//! process would stop, opening the same store again, and checking what it finds, what recovery
//! settles and what holds afterwards; the recovery cases of `spec/policy/fixtures/recovery.json`
//! are driven; and every transaction's committed changes are checked as the runtime takes them.
//!
//! The decisions are the test's own: which gate refuses is the runtime's concern and is covered
//! by its tests. The `occurrence` and `schedule` halves of the dispatch points' `finds` and
//! `settles` are walked for a claimed run in `tests/it/schedules.rs`. The recover transaction's
//! scheduling consequences are asserted here with schedule and occurrence rows written directly,
//! as a claim would have left them, in the walk of the `recover` points.

use crate::support;

use overcoil_fixtures::{Manifest, check_cases, spec_json};
use overcoil_protocol::ops::ClientKind;
use overcoil_store::artifacts::{
    ARTIFACT_BUDGET_BYTES, ARTIFACT_MAX_AGE_MS, ArtifactLimits, ArtifactRecord, MarkedArtifact,
    RetentionPoint,
};
use overcoil_store::chain::StoreError;
use overcoil_store::invocation::{ConfirmationPolicy, ConfirmationState};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::RetentionSettings;
use overcoil_store::policy::{Payload, RootRegistration};
use overcoil_store::runs::{
    AdmittedArtifact, AnswerOutcome, CancelOutcome, Dispatch, DispatchDecision, DispatchOutcome,
    Ended, ExpireDecision, Finish, NewConfirmation, NewRun, OutputRow, Point, PrincipalRow,
    RecoverPoint, Recovered, Request, RequestDecision, RequestOutcome, ResultRecord, RunChange,
    Started, StoredResult, never,
};
use serde_json::{Value, json};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const RUN: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const CONFIRMATION: &str = "cfm_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const FINGERPRINT: &str =
        "fb1509f433e0a386096248b2266fccb57cabbce5b3fb2697c4f41349d92deb2f";

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    /// A store with the principal's row and one policy record, which a dispatch record names as
    /// the chain head.
    pub fn prepared(name: &str) -> (TempSupport, Store) {
        let temp = TempSupport::new(name);
        let mut store = open(&temp);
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
                    root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
        (temp, store)
    }

    pub fn request(request_id: &str) -> Request {
        Request {
            principal_id: PRINCIPAL.to_owned(),
            request_id: request_id.to_owned(),
            op: "run.request".to_owned(),
            params_digest: "0".repeat(64),
            submitted_at: NOW_MS,
        }
    }

    pub fn new_run(run_id: &str, request_id: &str) -> NewRun {
        NewRun {
            run_id: run_id.to_owned(),
            command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
            root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            path: "base.md".to_owned(),
            name: "base-command".to_owned(),
            title: Some("Base command".to_owned()),
            principal_id: PRINCIPAL.to_owned(),
            request_id: request_id.to_owned(),
            requested_at: NOW_MS,
            full_file_revision: "1".repeat(64),
            executable_digest: "2".repeat(64),
            schema_digest: "3".repeat(64),
            inputs_json: "{}".to_owned(),
            flow: false,
        }
    }

    pub fn awaiting(confirmation_id: &str) -> RequestDecision {
        RequestDecision::AwaitingConfirmation(NewConfirmation {
            confirmation_id: confirmation_id.to_owned(),
            fingerprint: FINGERPRINT.to_owned(),
            policy: ConfirmationPolicy::Confirm,
            target_json: "null".to_owned(),
            created_at: NOW_MS,
            expires_at: NOW_MS + 300_000,
        })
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

    /// Requests the run, which then waits for the person, stopping where `crash` says.
    pub fn request_awaiting(
        store: &mut Store,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<RequestOutcome, StoreError> {
        store.request_run(
            &request("req-1"),
            &new_run(RUN, "req-1"),
            |_| awaiting(CONFIRMATION),
            crash,
        )
    }

    /// The dispatch the boundary would commit for the confirmed run, over the prepared
    /// invocation of `spec/policy/fixtures/invocations.json`, whose fingerprint `FINGERPRINT` is.
    pub fn dispatch() -> DispatchDecision {
        let manifest = Manifest::load("policy", "invocations").unwrap();
        let invocation = &manifest.document["invocations"]["report"];
        DispatchDecision::Dispatch(Dispatch {
            fingerprint: FINGERPRINT.to_owned(),
            decided_at: NOW_MS + 1_000,
            basis_json: invocation["basis"].to_string(),
            confirmation_id: Some(CONFIRMATION.to_owned()),
            invocation_json: invocation.to_string(),
        })
    }

    /// The runtime's decision for a confirmation whose lifetime passed.
    pub fn expire() -> ExpireDecision {
        ExpireDecision::End {
            state: ConfirmationState::Expired,
            error_json: rejected("confirmation_expired"),
        }
    }

    pub fn refuse() -> DispatchDecision {
        DispatchDecision::Refuse {
            error_json: rejected("command_disabled"),
            confirmation: ConfirmationState::Invalidated,
        }
    }

    /// A dispatch attempt whose decision must never be asked for: the run is not queued.
    pub fn never_decided(store: &mut Store, run_id: &str) -> DispatchOutcome {
        store
            .dispatch_run(
                run_id,
                NOW_MS + 5_000,
                |_| panic!("a run that is not queued reached a dispatch decision"),
                &mut never,
            )
            .unwrap()
    }

    pub fn state(store: &Store, run_id: &str) -> Option<String> {
        store.run(run_id).unwrap().map(|run| run.state)
    }

    pub fn confirmation_state(store: &Store, run_id: &str) -> Option<String> {
        store
            .confirmation(run_id)
            .unwrap()
            .map(|confirmation| confirmation.state)
    }

    pub fn rejection_code(store: &Store, run_id: &str) -> Option<String> {
        store
            .run(run_id)
            .unwrap()
            .and_then(|run| run.rejection_json)
            .map(|json| {
                serde_json::from_str::<Value>(&json).unwrap()["code"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
    }

    /// The finish of a process that exited 0 without a result file.
    pub fn succeeded() -> Finish {
        Finish {
            state: "succeeded".to_owned(),
            ended_at: NOW_MS + 3_000,
            exit_code: Some(0),
            signal: None,
            spawn_error: None,
            duration_ms: Some(1_000),
            stdout: None,
            stderr: None,
            result_file: Some("valid".to_owned()),
            result_status: Some("incomplete".to_owned()),
            result: Some(ResultRecord {
                result_json: r#"{"overcoil_result":1,"status":"incomplete"}"#.to_owned(),
                diagnostics_json: "[]".to_owned(),
                read_at: NOW_MS + 2_900,
            }),
            rejection_json: None,
            artifacts: Vec::new(),
            metadata_only: false,
            outputs_accepted: None,
            reported: None,
        }
    }

    /// One stored stdout chunk.
    pub fn chunk(seq: u64) -> OutputRow {
        OutputRow {
            seq,
            stream: "stdout".to_owned(),
            kind: "data".to_owned(),
            offset: (seq - 1) * 3,
            length: 3,
            data: Some(b"hi\n".to_vec()),
            redacted: Some(false),
        }
    }

    /// Takes the run through request, confirmation and dispatch to `starting`.
    pub fn starting(store: &mut Store) {
        request_awaiting(store, &mut never).unwrap();
        store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
        assert_eq!(
            store
                .dispatch_run(RUN, NOW_MS + 1_000, |_| dispatch(), &mut never)
                .unwrap(),
            DispatchOutcome::Dispatched
        );
    }

    /// Takes the run to `running`.
    pub fn running(store: &mut Store) {
        starting(store);
        assert!(
            store
                .run_started(
                    RUN,
                    &Started {
                        started_at: NOW_MS + 2_000,
                        process_id: 4242,
                        process_started_at: NOW_MS + 2_000,
                        bash_version: None,
                        state_started_empty: None,
                        accepted_exit_codes: &[3, 0],
                        flow_clock: None,
                    },
                    &mut never,
                )
                .unwrap()
        );
    }

    pub fn chunks(temp: &TempSupport) -> i64 {
        temp.raw()
            .query_row("SELECT count(*) FROM output_chunks", [], |row| row.get(0))
            .unwrap()
    }

    /// What the recover transaction reads and writes, as one comparable value: every run's state,
    /// rejection code and cancellation side, every confirmation, schedule and occurrence, and the
    /// presence challenges left.
    pub fn recover_snapshot(temp: &TempSupport) -> Value {
        let raw = temp.raw();
        let rows = |sql: &str| -> Value {
            let mut statement = raw.prepare(sql).unwrap();
            let count = statement.column_count();
            let rows: Vec<Value> = statement
                .query_map([], |row| {
                    let mut values = Vec::new();
                    for index in 0..count {
                        let value: rusqlite::types::Value = row.get(index)?;
                        values.push(match value {
                            rusqlite::types::Value::Null => Value::Null,
                            rusqlite::types::Value::Integer(n) => json!(n),
                            rusqlite::types::Value::Text(text) => json!(text),
                            other => json!(format!("{other:?}")),
                        });
                    }
                    Ok(Value::Array(values))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            Value::Array(rows)
        };
        json!({
            "runs": rows(
                "SELECT run_id, state, json_extract(rejection_json, '$.code'), cancel_before_dispatch,
                        cancel_principal_id, ended_at
                 FROM runs ORDER BY run_id"
            ),
            "confirmations": rows("SELECT confirmation_id, state FROM confirmations ORDER BY 1"),
            "schedules": rows("SELECT schedule_id, state, pause_reason FROM schedules ORDER BY 1"),
            "occurrences": rows("SELECT schedule_id, outcome, reason, run_id FROM occurrences ORDER BY 1"),
            "challenges": rows("SELECT challenge FROM presence_challenges ORDER BY 1"),
        })
    }

    pub fn dedup_rows(temp: &TempSupport) -> i64 {
        temp.raw()
            .query_row("SELECT count(*) FROM request_dedup", [], |row| row.get(0))
            .unwrap()
    }
}

use helpers::*;

#[test]
fn the_points_are_the_registrys_for_the_run_transactions() {
    let registry = spec_json("storage/crash-points.json").unwrap();
    let listed: Vec<String> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| {
            matches!(
                point["transaction"].as_str(),
                Some(
                    "request"
                        | "confirm"
                        | "expire"
                        | "dispatch"
                        | "started"
                        | "output"
                        | "cancel"
                        | "finish"
                )
            )
        })
        .map(|point| point["point"].as_str().unwrap().to_owned())
        .collect();
    let known: Vec<&str> = Point::ALL.iter().map(|point| point.as_str()).collect();
    assert_eq!(listed, known, "the points are the registry's, in its order");
}

/// Every point of the request, confirm, expire and dispatch transactions: the transaction stops
/// there,
/// the store is opened again as a restarted runtime opens it, and the test checks what the point
/// says the store `finds`, what recovery `settles`, and that what it `holds` is true.
#[test]
fn every_run_crash_point_leaves_what_the_registry_says() {
    for point in Point::ALL.into_iter().take(12) {
        let name = point.as_str();
        let (temp, mut store) = prepared(&name.replace('.', "-"));
        let mut crash = |at: Point| at == point;
        let stopped = match point {
            Point::RequestBeforeCommit | Point::RequestAfterCommit => {
                request_awaiting(&mut store, &mut crash).map(|_| ())
            }
            Point::ConfirmBeforeCommit | Point::ConfirmAfterCommit => {
                request_awaiting(&mut store, &mut never).unwrap();
                store.confirm_run(RUN, NOW_MS, &mut crash).map(|_| ())
            }
            Point::ExpireBeforeCommit | Point::ExpireAfterCommit => {
                request_awaiting(&mut store, &mut never).unwrap();
                store
                    .expire_confirmations(NOW_MS + 300_001, |_, _, _| expire(), &mut crash)
                    .map(|_| ())
            }
            Point::DispatchBlockedBeforeCommit | Point::DispatchBlockedAfterCommit => {
                request_awaiting(&mut store, &mut never).unwrap();
                store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
                store
                    .dispatch_run(RUN, NOW_MS + 1_000, |_| refuse(), &mut crash)
                    .map(|_| ())
            }
            _ => {
                request_awaiting(&mut store, &mut never).unwrap();
                store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
                store
                    .dispatch_run(RUN, NOW_MS + 1_000, |_| dispatch(), &mut crash)
                    .map(|_| ())
            }
        };
        assert!(
            matches!(stopped, Err(StoreError::Crashed(at)) if at == point),
            "{name}: {stopped:?}"
        );

        // The process is gone; a new one opens the same store.
        drop(store);
        let mut store = open(&temp);
        let run = state(&store, RUN);
        let confirmation = confirmation_state(&store, RUN);
        let dispatched = store.prepared_invocation(RUN).unwrap().is_some();
        match point {
            Point::RequestBeforeCommit => {
                assert_eq!(run, None, "{name}: no run");
                assert_eq!(dedup_rows(&temp), 0, "{name}: no dedup row");
            }
            Point::RequestAfterCommit => {
                assert_eq!(run.as_deref(), Some("awaiting_confirmation"), "{name}");
                assert_eq!(dedup_rows(&temp), 1, "{name}: the dedup row");
            }
            Point::ConfirmBeforeCommit | Point::ExpireBeforeCommit => {
                assert_eq!(run.as_deref(), Some("awaiting_confirmation"), "{name}");
                assert_eq!(confirmation.as_deref(), Some("pending"), "{name}");
            }
            Point::ExpireAfterCommit => {
                assert_eq!(run.as_deref(), Some("rejected"), "{name}");
                assert_eq!(
                    rejection_code(&store, RUN).as_deref(),
                    Some("confirmation_expired"),
                    "{name}"
                );
                assert_eq!(confirmation.as_deref(), Some("expired"), "{name}");
            }
            Point::ConfirmAfterCommit
            | Point::DispatchAfterGateReads
            | Point::DispatchAfterConsumption
            | Point::DispatchBeforeCommit
            | Point::DispatchBlockedBeforeCommit => {
                assert_eq!(run.as_deref(), Some("queued"), "{name}");
                assert_eq!(confirmation.as_deref(), Some("pending"), "{name}");
                assert!(!dispatched, "{name}: no dispatch record");
            }
            Point::DispatchBlockedAfterCommit => {
                assert_eq!(run.as_deref(), Some("rejected"), "{name}");
                assert_eq!(
                    rejection_code(&store, RUN).as_deref(),
                    Some("command_disabled"),
                    "{name}"
                );
                assert_eq!(confirmation.as_deref(), Some("invalidated"), "{name}");
                assert!(!dispatched, "{name}");
            }
            Point::DispatchAfterCommit => {
                assert_eq!(run.as_deref(), Some("starting"), "{name}");
                assert_eq!(confirmation.as_deref(), Some("used"), "{name}");
                assert!(dispatched, "{name}: the dispatch record");
            }
            _ => unreachable!("{name} is walked by its own test"),
        }

        // What recovery settles.
        let recovered = store.recover(NOW_MS + 10_000).unwrap();
        let run = state(&store, RUN);
        let confirmation = confirmation_state(&store, RUN);
        match point {
            Point::RequestBeforeCommit
            | Point::DispatchBlockedAfterCommit
            | Point::ExpireAfterCommit => {
                assert_eq!(recovered, Default::default(), "{name}: nothing settles");
            }
            Point::RequestAfterCommit | Point::ConfirmBeforeCommit | Point::ExpireBeforeCommit => {
                assert_eq!(run.as_deref(), Some("rejected"), "{name}");
                assert_eq!(
                    rejection_code(&store, RUN).as_deref(),
                    Some("confirmation_expired"),
                    "{name}"
                );
                assert_eq!(confirmation.as_deref(), Some("invalidated"), "{name}");
            }
            Point::ConfirmAfterCommit
            | Point::DispatchAfterGateReads
            | Point::DispatchAfterConsumption
            | Point::DispatchBeforeCommit
            | Point::DispatchBlockedBeforeCommit => {
                assert_eq!(run.as_deref(), Some("cancelled"), "{name}");
                let row = store.run(RUN).unwrap().unwrap();
                assert_eq!(row.cancel_before_dispatch, Some(true), "{name}");
                assert_eq!(row.cancel_principal_id, None, "{name}: no principal named");
                assert_eq!(confirmation.as_deref(), Some("invalidated"), "{name}");
            }
            Point::DispatchAfterCommit => {
                assert_eq!(run.as_deref(), Some("interrupted_unknown"), "{name}");
                assert_eq!(confirmation.as_deref(), Some("used"), "{name}");
            }
            _ => unreachable!("{name} is walked by its own test"),
        }
        assert_eq!(
            store.recover(NOW_MS + 20_000).unwrap(),
            Default::default(),
            "{name}: a second recovery changes nothing"
        );

        // What holds afterwards.
        match point {
            Point::RequestBeforeCommit => {
                let retried = store
                    .request_run(
                        &request("req-1"),
                        &new_run("run_01j8x3n1b3c5d7e9f1g3h5j7kz", "req-1"),
                        |_| RequestDecision::Queued,
                        &mut never,
                    )
                    .unwrap();
                assert_eq!(
                    retried,
                    RequestOutcome::Created {
                        state: "queued".to_owned()
                    },
                    "{name}: a retry is a new submission"
                );
            }
            Point::RequestAfterCommit => {
                let retried = store
                    .request_run(
                        &request("req-1"),
                        &new_run("run_01j8x3n1b3c5d7e9f1g3h5j7kz", "req-1"),
                        |_| panic!("a replayed request reached a decision"),
                        &mut never,
                    )
                    .unwrap();
                let RequestOutcome::Replayed(earlier) = retried else {
                    panic!("{name}: a retry replays, got {retried:?}");
                };
                assert_eq!(earlier.run_id, RUN, "{name}");
                assert_eq!(earlier.state, "rejected", "{name}: its current state");
            }
            _ => {
                assert_eq!(
                    never_decided(&mut store, RUN),
                    DispatchOutcome::NotQueued,
                    "{name}: nothing dispatches"
                );
                if point == Point::ExpireAfterCommit {
                    let again = store
                        .request_run(
                            &request("req-2"),
                            &new_run("run_01j8x3n1b3c5d7e9f1g3h5j7kz", "req-2"),
                            |facts| {
                                assert!(
                                    facts.active_runs.is_empty(),
                                    "the ended run holds no slot"
                                );
                                RequestDecision::Queued
                            },
                            &mut never,
                        )
                        .unwrap();
                    assert_eq!(
                        again,
                        RequestOutcome::Created {
                            state: "queued".to_owned()
                        },
                        "{name}: the command can be requested again"
                    );
                }
                let dispatched_after = store.prepared_invocation(RUN).unwrap().is_some();
                assert_eq!(
                    dispatched_after,
                    point == Point::DispatchAfterCommit,
                    "{name}: only the committed dispatch left a record"
                );
                if point != Point::DispatchAfterCommit {
                    assert_ne!(
                        confirmation_state(&store, RUN).as_deref(),
                        Some("used"),
                        "{name}: nothing was consumed"
                    );
                }
            }
        }
    }
}

/// Which side of the dispatch boundary a cancellation is walked on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// Every point of the started, output, cancel and finish transactions, the cancel points on
/// both sides of the boundary: the transaction stops there, the store is opened again, and the
/// test checks what the point says the store `finds`, what recovery `settles`, and what `holds`.
#[test]
fn every_later_run_crash_point_leaves_what_the_registry_says() {
    let walks = [
        (Point::StartedBeforeCommit, Side::After),
        (Point::StartedAfterCommit, Side::After),
        (Point::OutputBeforeCommit, Side::After),
        (Point::OutputAfterCommit, Side::After),
        (Point::CancelBeforeCommit, Side::Before),
        (Point::CancelAfterCommit, Side::Before),
        (Point::CancelBeforeCommit, Side::After),
        (Point::CancelAfterCommit, Side::After),
        (Point::FinishBeforeCommit, Side::After),
        (Point::FinishAfterCommit, Side::After),
    ];
    let walked: Vec<Point> = walks.iter().map(|(point, _)| *point).collect();
    for point in Point::ALL.into_iter().skip(12) {
        assert!(walked.contains(&point), "{} is walked", point.as_str());
    }
    for (point, side) in walks {
        let name = format!("{} ({side:?} the boundary)", point.as_str());
        let (temp, mut store) = prepared(&format!("{}-{side:?}", point.as_str().replace('.', "-")));
        let mut crash = |at: Point| at == point;
        let stopped = match point {
            Point::StartedBeforeCommit | Point::StartedAfterCommit => {
                starting(&mut store);
                store
                    .run_started(
                        RUN,
                        &Started {
                            started_at: NOW_MS + 2_000,
                            process_id: 4242,
                            process_started_at: NOW_MS + 2_000,
                            bash_version: None,
                            state_started_empty: None,
                            accepted_exit_codes: &[3, 0],
                            flow_clock: None,
                        },
                        &mut crash,
                    )
                    .map(|_| ())
            }
            Point::OutputBeforeCommit | Point::OutputAfterCommit => {
                running(&mut store);
                store
                    .append_output(RUN, &[chunk(1)], NOW_MS + 2_500, &mut never)
                    .unwrap();
                store.append_output(RUN, &[chunk(2), chunk(3)], NOW_MS + 2_600, &mut crash)
            }
            Point::CancelBeforeCommit | Point::CancelAfterCommit => {
                if side == Side::Before {
                    request_awaiting(&mut store, &mut never).unwrap();
                } else {
                    running(&mut store);
                }
                store
                    .cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 2_700, &mut crash)
                    .map(|_| ())
            }
            _ => {
                running(&mut store);
                store.finish_run(RUN, &succeeded(), &mut crash).map(|_| ())
            }
        };
        assert!(
            matches!(stopped, Err(StoreError::Crashed(at)) if at == point),
            "{name}: {stopped:?}"
        );

        drop(store);
        let mut store = open(&temp);
        let row = store.run(RUN).unwrap().unwrap();
        let confirmation = confirmation_state(&store, RUN);
        match (point, side) {
            (Point::StartedBeforeCommit, _) => {
                assert_eq!(row.state, "starting", "{name}");
                assert_eq!(row.started_at, None, "{name}: no process identity");
            }
            (Point::StartedAfterCommit, _) => {
                assert_eq!(row.state, "running", "{name}");
                assert_eq!(row.started_at, Some(NOW_MS + 2_000), "{name}");
            }
            (Point::OutputBeforeCommit, _) => {
                assert_eq!(row.state, "running", "{name}");
                assert_eq!(row.last_output_seq, 1, "{name}: the earlier sequence");
                assert_eq!(chunks(&temp), 1, "{name}: the earlier chunks");
            }
            (Point::OutputAfterCommit, _) => {
                assert_eq!(row.last_output_seq, 3, "{name}");
                assert_eq!(chunks(&temp), 3, "{name}: the chunks through it");
            }
            (Point::CancelBeforeCommit, Side::Before) => {
                assert_eq!(row.state, "awaiting_confirmation", "{name}");
                assert_eq!(row.cancel_requested_at, None, "{name}");
                assert_eq!(confirmation.as_deref(), Some("pending"), "{name}");
            }
            (Point::CancelAfterCommit, Side::Before) => {
                assert_eq!(row.state, "cancelled", "{name}");
                assert_eq!(row.cancel_before_dispatch, Some(true), "{name}");
                assert_eq!(
                    row.cancel_principal_id.as_deref(),
                    Some(PRINCIPAL),
                    "{name}"
                );
                assert_eq!(row.ended_at, Some(NOW_MS + 2_700), "{name}");
                assert_eq!(confirmation.as_deref(), Some("invalidated"), "{name}");
            }
            (Point::CancelBeforeCommit, Side::After) => {
                assert_eq!(row.state, "running", "{name}");
                assert_eq!(row.cancel_requested_at, None, "{name}");
            }
            (Point::CancelAfterCommit, Side::After) => {
                assert_eq!(row.state, "running", "{name}");
                assert_eq!(row.cancel_requested_at, Some(NOW_MS + 2_700), "{name}");
                assert_eq!(row.cancel_before_dispatch, Some(false), "{name}");
            }
            (Point::FinishBeforeCommit, _) => {
                assert_eq!(row.state, "running", "{name}");
                assert_eq!(row.ended_at, None, "{name}");
            }
            (Point::FinishAfterCommit, _) => {
                assert_eq!(row.state, "succeeded", "{name}");
                assert_eq!(row.exit_code, Some(0), "{name}");
            }
            _ => unreachable!("{name} is walked by the earlier test"),
        }

        let recovered = store.recover(NOW_MS + 10_000).unwrap();
        let row = store.run(RUN).unwrap().unwrap();
        match (point, side) {
            (Point::CancelAfterCommit, Side::Before) | (Point::FinishAfterCommit, _) => {
                assert_eq!(recovered, Default::default(), "{name}: nothing settles");
            }
            (Point::CancelBeforeCommit, Side::Before) => {
                assert_eq!(row.state, "rejected", "{name}: as its state dictates");
                assert_eq!(
                    rejection_code(&store, RUN).as_deref(),
                    Some("confirmation_expired"),
                    "{name}"
                );
            }
            _ => {
                assert_eq!(row.state, "interrupted_unknown", "{name}");
                assert_eq!(recovered.interrupted, 1, "{name}");
                assert_eq!(row.exit_code, None, "{name}: no outcome is invented");
                if (point, side) == (Point::CancelAfterCommit, Side::After) {
                    assert_eq!(
                        row.cancel_requested_at,
                        Some(NOW_MS + 2_700),
                        "{name}: the cancellation stays recorded"
                    );
                }
            }
        }
        assert_eq!(
            store.recover(NOW_MS + 20_000).unwrap(),
            Default::default(),
            "{name}: a second recovery changes nothing"
        );
        // Every stored chunk's seq is at most last_output_seq, with no gap.
        let seqs: Vec<i64> = {
            let raw = temp.raw();
            let mut statement = raw
                .prepare("SELECT seq FROM output_chunks WHERE run_id = ?1 ORDER BY seq")
                .unwrap();
            statement
                .query_map([RUN], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let expected: Vec<i64> = (1..=i64::try_from(row.last_output_seq).unwrap()).collect();
        assert_eq!(
            seqs, expected,
            "{name}: the committed sequence, with no gap"
        );
        // A cancelled run never starts.
        if (point, side) == (Point::CancelAfterCommit, Side::Before) {
            assert_eq!(
                never_decided(&mut store, RUN),
                DispatchOutcome::NotQueued,
                "{name}"
            );
            assert!(store.prepared_invocation(RUN).unwrap().is_none(), "{name}");
        }
    }
}

/// The cancel transaction on either side of the boundary, repeated, and on an ended run.
#[test]
fn cancelling_follows_the_boundary_and_is_answered_once() {
    // Before the boundary: waiting for the person, then queued.
    for confirm in [false, true] {
        let (temp, mut store) = prepared(if confirm {
            "cancel-queued"
        } else {
            "cancel-waiting"
        });
        request_awaiting(&mut store, &mut never).unwrap();
        if confirm {
            store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
        }
        let CancelOutcome::Cancelled(row) = store
            .cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 500, &mut never)
            .unwrap()
        else {
            panic!("a run before the boundary is cancelled");
        };
        assert_eq!(row.state, "cancelled");
        assert_eq!(row.cancel_before_dispatch, Some(true));
        assert_eq!(
            confirmation_state(&store, RUN).as_deref(),
            Some("invalidated")
        );
        assert!(matches!(
            store.cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 600, &mut never).unwrap(),
            CancelOutcome::AlreadyRequested(row) if row.cancel_requested_at == Some(NOW_MS + 500)
        ));
        assert_eq!(never_decided(&mut store, RUN), DispatchOutcome::NotQueued);
        drop(temp);
    }

    // Past the boundary: recorded, and the finish transaction settles the state.
    let (_temp, mut store) = prepared("cancel-running");
    running(&mut store);
    let CancelOutcome::Recorded(row) = store
        .cancel_run(RUN, None, NOW_MS + 2_500, &mut never)
        .unwrap()
    else {
        panic!("a running run's cancellation is recorded");
    };
    assert_eq!(row.state, "running");
    assert_eq!(row.cancel_before_dispatch, Some(false));
    assert_eq!(row.cancel_principal_id, None);
    assert!(matches!(
        store
            .cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 2_600, &mut never)
            .unwrap(),
        CancelOutcome::AlreadyRequested(_)
    ));
    assert!(store.finish_run(RUN, &succeeded(), &mut never).unwrap());
    assert!(
        !store.finish_run(RUN, &succeeded(), &mut never).unwrap(),
        "a run finishes once"
    );

    // An ended run needs nothing, and an unknown one is not found.
    let (_temp, mut store) = prepared("cancel-ended");
    running(&mut store);
    store.finish_run(RUN, &succeeded(), &mut never).unwrap();
    assert!(matches!(
        store.cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 4_000, &mut never).unwrap(),
        CancelOutcome::NotNeeded(row) if row.state == "succeeded" && row.cancel_requested_at.is_none()
    ));
    assert_eq!(
        store
            .cancel_run(
                "run_01j8x3n1b3c5d7e9f1g3h5j7kz",
                Some(PRINCIPAL),
                NOW_MS,
                &mut never
            )
            .unwrap(),
        CancelOutcome::NotFound
    );
}

/// Each transaction records its change once its commit returns, in commit order, and a
/// transaction that stops before its commit records none.
#[test]
fn every_committed_change_is_recorded_once_in_order() {
    let (_temp, mut store) = prepared("run-changes");
    store.take_run_changes();
    let stopped = request_awaiting(&mut store, &mut |at| at == Point::RequestBeforeCommit);
    assert!(stopped.is_err());
    assert!(
        store.take_run_changes().is_empty(),
        "an uncommitted request records nothing"
    );
    running(&mut store);
    store
        .append_output(RUN, &[chunk(1), chunk(2)], NOW_MS + 2_500, &mut never)
        .unwrap();
    store.finish_run(RUN, &succeeded(), &mut never).unwrap();
    let changes = store.take_run_changes();
    let states: Vec<(String, Option<i64>)> = changes
        .iter()
        .filter_map(|change| match change {
            RunChange::State { state, at, .. } => Some((state.clone(), *at)),
            RunChange::Output { .. } | RunChange::Steps { .. } => None,
        })
        .collect();
    assert_eq!(
        states,
        vec![
            ("awaiting_confirmation".to_owned(), Some(NOW_MS)),
            ("queued".to_owned(), None),
            ("starting".to_owned(), Some(NOW_MS + 1_000)),
            ("running".to_owned(), Some(NOW_MS + 2_000)),
            ("succeeded".to_owned(), Some(NOW_MS + 3_000)),
        ]
    );
    assert!(changes.iter().any(|change| matches!(
        change,
        RunChange::Output { run_id, last_seq: 2 } if run_id == RUN
    )));
    assert!(
        changes.iter().all(|change| match change {
            RunChange::State {
                run_id, command_id, ..
            } => {
                run_id == RUN && command_id == "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d"
            }
            RunChange::Output { run_id, .. } => run_id == RUN,
            RunChange::Steps { .. } => false,
        }),
        "each change names the run and its command, and a run that is no flow's changes no step row"
    );
    assert!(store.take_run_changes().is_empty(), "taken once");

    // A rejection carries its error; a cancellation before the boundary is a change too.
    let (_temp, mut store) = prepared("run-changes-refused");
    request_awaiting(&mut store, &mut never).unwrap();
    store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
    store.take_run_changes();
    store
        .dispatch_run(RUN, NOW_MS + 1_000, |_| refuse(), &mut never)
        .unwrap();
    assert!(matches!(
        store.take_run_changes().as_slice(),
        [RunChange::State { state, rejection_json: Some(_), .. }] if state == "rejected"
    ));
    let (_temp, mut store) = prepared("run-changes-cancelled");
    request_awaiting(&mut store, &mut never).unwrap();
    store.take_run_changes();
    store
        .cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 100, &mut never)
        .unwrap();
    assert!(matches!(
        store.take_run_changes().as_slice(),
        [RunChange::State { state, at: Some(at), .. }] if state == "cancelled" && *at == NOW_MS + 100
    ));
}

/// `request.after_commit` finds the run in whichever state the decision left it; recovery
/// settles each as the registry says.
#[test]
fn a_request_committed_in_each_state_is_settled_as_the_registry_says() {
    let decisions = [
        ("awaiting", "rejected", Some("confirmation_expired")),
        ("queued", "cancelled", None),
        ("rejected", "rejected", Some("command_disabled")),
    ];
    for (decided, settled, code) in decisions {
        let (temp, mut store) = prepared(&format!("request-{decided}"));
        let stopped = store.request_run(
            &request("req-1"),
            &new_run(RUN, "req-1"),
            |_| match decided {
                "awaiting" => awaiting(CONFIRMATION),
                "queued" => RequestDecision::Queued,
                _ => RequestDecision::Rejected {
                    error_json: rejected("command_disabled"),
                },
            },
            &mut |at| at == Point::RequestAfterCommit,
        );
        assert!(matches!(
            stopped,
            Err(StoreError::Crashed(Point::RequestAfterCommit))
        ));
        drop(store);
        let mut store = open(&temp);
        store.recover(NOW_MS + 10_000).unwrap();
        assert_eq!(state(&store, RUN).as_deref(), Some(settled), "{decided}");
        assert_eq!(rejection_code(&store, RUN).as_deref(), code, "{decided}");
    }
}

/// `spec/policy/fixtures/recovery.json`: a run left in each state, recovered on a new start, and
/// never dispatched afterwards.
#[test]
fn recovery_cases_settle_every_run_and_dispatch_nothing() {
    let manifest = Manifest::load("policy", "recovery").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let (temp, mut store) = prepared(&case.name);
        let run_state = input["run_state"].as_str().ok_or("run_state")?;
        let committed = input["dispatch_committed"].as_bool().ok_or("committed")?;
        match run_state {
            "requested" => {
                // No transaction commits a run in `requested`; the state stands for a request
                // whose decision never ran, so the row is set as a killed writer would leave it.
                store
                    .request_run(
                        &request("req-1"),
                        &new_run(RUN, "req-1"),
                        |_| RequestDecision::Queued,
                        &mut never,
                    )
                    .map_err(|e| e.to_string())?;
                temp.raw()
                    .execute(
                        "UPDATE runs SET state = 'requested' WHERE run_id = ?1",
                        [RUN],
                    )
                    .map_err(|e| e.to_string())?;
            }
            _ => {
                request_awaiting(&mut store, &mut never).map_err(|e| e.to_string())?;
            }
        }
        if matches!(run_state, "queued" | "starting" | "running" | "succeeded") {
            store
                .confirm_run(RUN, NOW_MS, &mut never)
                .map_err(|e| e.to_string())?;
        }
        if case.name == "crash-inside-the-dispatch-transaction" {
            let stopped = store.dispatch_run(RUN, NOW_MS + 1_000, |_| dispatch(), &mut |at| {
                at == Point::DispatchBeforeCommit
            });
            if !matches!(stopped, Err(StoreError::Crashed(_))) {
                return Err(format!("the dispatch did not stop: {stopped:?}"));
            }
        }
        if committed {
            let outcome = store
                .dispatch_run(RUN, NOW_MS + 1_000, |_| dispatch(), &mut never)
                .map_err(|e| e.to_string())?;
            if outcome != DispatchOutcome::Dispatched {
                return Err(format!("dispatch: {outcome:?}"));
            }
        }
        if matches!(run_state, "running" | "succeeded") {
            store
                .run_started(
                    RUN,
                    &Started {
                        started_at: NOW_MS + 2_000,
                        process_id: 4242,
                        process_started_at: NOW_MS + 2_000,
                        bash_version: None,
                        state_started_empty: None,
                        accepted_exit_codes: &[3, 0],
                        flow_clock: None,
                    },
                    &mut never,
                )
                .map_err(|e| e.to_string())?;
        }
        if run_state == "succeeded" {
            store
                .finish_run(RUN, &succeeded(), &mut never)
                .map_err(|e| e.to_string())?;
        }
        let found = (state(&store, RUN), confirmation_state(&store, RUN));
        let wanted = (
            Some(run_state.to_owned()),
            input["confirmation_state"].as_str().map(str::to_owned),
        );
        if found != wanted {
            return Err(format!("built {found:?}, the case describes {wanted:?}"));
        }

        drop(store);
        let mut store = open(&temp);
        store.recover(NOW_MS + 10_000).map_err(|e| e.to_string())?;
        let got = json!({
            "state": state(&store, RUN),
            "code": rejection_code(&store, RUN),
            "confirmation_state": confirmation_state(&store, RUN),
            "may_dispatch": never_decided(&mut store, RUN) != DispatchOutcome::NotQueued,
        });
        (got == *expected)
            .then_some(())
            .ok_or_else(|| format!("recovered {got}, expected {expected}"))
    })
    .unwrap();
}

#[test]
fn declining_rejects_the_run_and_ends_its_confirmation() {
    let (_temp, mut store) = prepared("decline");
    request_awaiting(&mut store, &mut never).unwrap();
    let declined = store
        .decline_run(RUN, &rejected("confirmation_declined"), NOW_MS + 1_000)
        .unwrap();
    assert_eq!(declined, AnswerOutcome::Recorded);
    assert_eq!(state(&store, RUN).as_deref(), Some("rejected"));
    assert_eq!(
        rejection_code(&store, RUN).as_deref(),
        Some("confirmation_declined")
    );
    assert_eq!(confirmation_state(&store, RUN).as_deref(), Some("declined"));
    assert_eq!(
        store.run(RUN).unwrap().unwrap().ended_at,
        Some(NOW_MS + 1_000)
    );
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        Some(NOW_MS + 1_000),
        "the decline records when the person answered"
    );

    // Neither answer reaches a run that no longer waits, nor moves the answer's time.
    assert_eq!(
        store
            .decline_run(RUN, &rejected("confirmation_declined"), NOW_MS + 2_000)
            .unwrap(),
        AnswerOutcome::NotWaiting
    );
    assert_eq!(
        store.confirm_run(RUN, NOW_MS + 3_000, &mut never).unwrap(),
        AnswerOutcome::NotWaiting
    );
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        Some(NOW_MS + 1_000)
    );
    assert_eq!(state(&store, RUN).as_deref(), Some("rejected"));
    assert_eq!(never_decided(&mut store, RUN), DispatchOutcome::NotQueued);
}

#[test]
fn confirming_queues_the_run_and_leaves_its_confirmation_pending() {
    let (_temp, mut store) = prepared("confirm");
    request_awaiting(&mut store, &mut never).unwrap();
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        None,
        "nobody has answered yet"
    );
    assert_eq!(
        store.confirm_run(RUN, NOW_MS + 500, &mut never).unwrap(),
        AnswerOutcome::Recorded
    );
    assert_eq!(state(&store, RUN).as_deref(), Some("queued"));
    assert_eq!(confirmation_state(&store, RUN).as_deref(), Some("pending"));
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        Some(NOW_MS + 500),
        "the confirm records when the person answered"
    );
    assert_eq!(
        store.confirm_run(RUN, NOW_MS + 900, &mut never).unwrap(),
        AnswerOutcome::NotWaiting,
        "a second answer changes nothing"
    );
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        Some(NOW_MS + 500)
    );
    assert_eq!(
        store
            .decline_run(RUN, &rejected("confirmation_declined"), NOW_MS)
            .unwrap(),
        AnswerOutcome::NotWaiting,
        "a confirmed run can no longer be declined"
    );
}

/// A refusal at the boundary ends the run at the decision's instant and its pending confirmation
/// in the state the decision names; a cancellation names no principal.
#[test]
fn refusals_and_cancellations_at_the_boundary_end_the_run_and_its_confirmation() {
    let (_temp, mut store) = prepared("refuse-expired");
    request_awaiting(&mut store, &mut never).unwrap();
    store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
    let outcome = store
        .dispatch_run(
            RUN,
            NOW_MS + 301_000,
            |facts| {
                assert_eq!(facts.run.state, "queued");
                assert_eq!(
                    facts.confirmation.as_ref().map(|c| c.state.as_str()),
                    Some("pending")
                );
                DispatchDecision::Refuse {
                    error_json: rejected("confirmation_expired"),
                    confirmation: ConfirmationState::Expired,
                }
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Refused);
    assert_eq!(state(&store, RUN).as_deref(), Some("rejected"));
    assert_eq!(confirmation_state(&store, RUN).as_deref(), Some("expired"));
    assert_eq!(
        store.run(RUN).unwrap().unwrap().ended_at,
        Some(NOW_MS + 301_000)
    );
    assert!(store.prepared_invocation(RUN).unwrap().is_none());

    let (_temp, mut store) = prepared("cancel");
    request_awaiting(&mut store, &mut never).unwrap();
    store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
    let outcome = store
        .dispatch_run(
            RUN,
            NOW_MS + 2_000,
            |_| DispatchDecision::Cancel,
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Cancelled);
    let row = store.run(RUN).unwrap().unwrap();
    assert_eq!(row.state, "cancelled");
    assert_eq!(row.cancel_before_dispatch, Some(true));
    assert_eq!(row.cancel_principal_id, None);
    assert_eq!(row.cancel_requested_at, Some(NOW_MS + 2_000));
    assert_eq!(row.ended_at, Some(NOW_MS + 2_000));
    assert_eq!(row.rejection_json, None);
    assert_eq!(
        confirmation_state(&store, RUN).as_deref(),
        Some("invalidated")
    );
    assert!(store.prepared_invocation(RUN).unwrap().is_none());

    // Waiting writes nothing: the run stays queued with its confirmation pending.
    let (_temp, mut store) = prepared("wait");
    request_awaiting(&mut store, &mut never).unwrap();
    store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
    let outcome = store
        .dispatch_run(RUN, NOW_MS + 2_000, |_| DispatchDecision::Wait, &mut never)
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Waiting);
    assert_eq!(state(&store, RUN).as_deref(), Some("queued"));
    assert_eq!(confirmation_state(&store, RUN).as_deref(), Some("pending"));
}

/// The boundary moves the confirmation to `used` exactly once: a dispatch that names a
/// confirmation that is no longer pending fails and commits nothing.
#[test]
fn a_confirmation_is_used_by_one_dispatch_only() {
    let (_temp, mut store) = prepared("used-once");
    request_awaiting(&mut store, &mut never).unwrap();
    assert!(store.dispatch_record(RUN).unwrap().is_none());
    store.confirm_run(RUN, NOW_MS, &mut never).unwrap();
    assert_eq!(
        store
            .dispatch_run(RUN, NOW_MS + 1_000, |_| dispatch(), &mut never)
            .unwrap(),
        DispatchOutcome::Dispatched
    );
    assert_eq!(confirmation_state(&store, RUN).as_deref(), Some("used"));
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        Some(NOW_MS)
    );
    // The dispatch record names the chain it verified and that a confirmation, not a scope,
    // let the run through.
    let recorded = store.dispatch_record(RUN).unwrap().unwrap();
    assert!(!recorded.scope_used);
    assert_eq!(
        Some(recorded.invocation),
        store.prepared_invocation(RUN).unwrap()
    );
    let tip = store.records().unwrap().last().cloned().unwrap();
    assert_eq!(recorded.chain_id, tip.chain_id);
    assert_eq!(state(&store, RUN).as_deref(), Some("starting"));
    assert_eq!(never_decided(&mut store, RUN), DispatchOutcome::NotQueued);

    // A second run that presents the first run's confirmation is refused by the store.
    let second = "run_01j8x3n1b3c5d7e9f1g3h5j7kz";
    store
        .request_run(
            &request("req-2"),
            &new_run(second, "req-2"),
            |_| RequestDecision::Queued,
            &mut never,
        )
        .unwrap();
    let presented = store.dispatch_run(second, NOW_MS + 2_000, |_| dispatch(), &mut never);
    assert!(
        matches!(presented, Err(StoreError::Invalid { .. })),
        "{presented:?}"
    );
    assert_eq!(state(&store, second).as_deref(), Some("queued"));
    assert!(store.prepared_invocation(second).unwrap().is_none());
}

/// The expire transaction offers the runtime every pending confirmation of a run still before its
/// boundary, writes exactly what it decides, and commits nothing when it ends nothing.
#[test]
fn expiring_ends_only_the_confirmations_the_runtime_ends() {
    let (_temp, mut store) = prepared("expire");
    // A waiting run, a confirmed one, and a declined one the transaction never offers.
    request_awaiting(&mut store, &mut never).unwrap();
    let second = "run_01j8x3n1b3c5d7e9f1g3h5j7m0";
    let third = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    for (run_id, request_id, confirmation) in [
        (second, "req-2", "cfm_01j8x3n1b3c5d7e9f1g3h5j7m0"),
        (third, "req-3", "cfm_01j8x3n1b3c5d7e9f1g3h5j7m1"),
    ] {
        store
            .request_run(
                &request(request_id),
                &new_run(run_id, request_id),
                |_| awaiting(confirmation),
                &mut never,
            )
            .unwrap();
    }
    store.confirm_run(second, NOW_MS, &mut never).unwrap();
    store
        .decline_run(third, &rejected("confirmation_declined"), NOW_MS + 1)
        .unwrap();

    let mut offered = Vec::new();
    let kept = store
        .expire_confirmations(
            NOW_MS + 2,
            |facts, run, confirmation| {
                assert!(!facts.records.is_empty(), "the chain is read");
                assert_eq!(confirmation.state, "pending");
                offered.push((run.run_id.clone(), run.state.clone()));
                ExpireDecision::Keep
            },
            &mut |_| panic!("a transaction that ends nothing reaches no crash point"),
        )
        .unwrap();
    assert!(kept.is_empty());
    assert_eq!(
        offered,
        vec![
            (RUN.to_owned(), "awaiting_confirmation".to_owned()),
            (second.to_owned(), "queued".to_owned()),
        ]
    );

    let ended = store
        .expire_confirmations(
            NOW_MS + 3,
            |_, run, _| {
                if run.run_id == RUN {
                    ExpireDecision::End {
                        state: ConfirmationState::Invalidated,
                        error_json: rejected("confirmation_expired"),
                    }
                } else {
                    ExpireDecision::Cancel { stopped_by: None }
                }
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(
        ended,
        vec![
            Ended {
                run_id: RUN.to_owned(),
                state: "rejected".to_owned()
            },
            Ended {
                run_id: second.to_owned(),
                state: "cancelled".to_owned()
            },
        ]
    );
    assert_eq!(
        rejection_code(&store, RUN).as_deref(),
        Some("confirmation_expired")
    );
    assert_eq!(
        confirmation_state(&store, RUN).as_deref(),
        Some("invalidated")
    );
    assert_eq!(store.run(RUN).unwrap().unwrap().ended_at, Some(NOW_MS + 3));
    assert_eq!(
        store.confirmation(RUN).unwrap().unwrap().answered_at,
        None,
        "a confirmation that ended without an answer names no answer"
    );
    assert_eq!(
        store.confirmation(second).unwrap().unwrap().answered_at,
        Some(NOW_MS),
        "an answer stays recorded when its confirmation ends later"
    );
    let cancelled = store.run(second).unwrap().unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert_eq!(cancelled.cancel_before_dispatch, Some(true));
    assert_eq!(cancelled.cancel_principal_id, None);
    assert_eq!(
        confirmation_state(&store, second).as_deref(),
        Some("invalidated")
    );
    assert_eq!(
        confirmation_state(&store, third).as_deref(),
        Some("declined")
    );
    assert_eq!(
        store
            .expire_confirmations(
                NOW_MS + 4,
                |_, _, _| panic!("nothing is pending"),
                &mut never
            )
            .unwrap(),
        Vec::new()
    );
}

/// The request, expire and dispatch transactions verify the chain inside the transaction: a
/// record altered after the store opened hands the runtime no record and the lockdown, and a
/// dispatch decided anyway commits nothing.
#[test]
fn the_decision_transactions_hand_over_the_lockdown_and_no_record() {
    use overcoil_store::chain::{Integrity, Lockdown};
    use overcoil_store::policy::LockdownCause;

    let (temp, mut store) = prepared("lockdown-facts");
    let mut seen = None;
    store
        .request_run(
            &request("req-1"),
            &new_run(RUN, "req-1"),
            |facts| {
                seen = Some((facts.integrity, facts.records.len()));
                awaiting(CONFIRMATION)
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(seen, Some((Integrity::Verified, 1)));
    store.confirm_run(RUN, NOW_MS, &mut never).unwrap();

    temp.raw()
        .execute(
            "UPDATE policy_records SET record_json =
               json_set(record_json, '$.payload.path', '/tmp/elsewhere') WHERE seq = 1",
            [],
        )
        .unwrap();
    let altered = Integrity::Lockdown(Lockdown::at(LockdownCause::RecordAltered, Some(1)));
    let mut seen = None;
    let outcome = store
        .dispatch_run(
            RUN,
            NOW_MS + 1_000,
            |facts| {
                seen = Some((facts.integrity, facts.records.len()));
                dispatch()
            },
            &mut never,
        )
        .unwrap_err();
    assert!(matches!(outcome, StoreError::Invalid { .. }), "{outcome}");
    assert_eq!(seen, Some((altered, 0)));
    assert_eq!(
        state(&store, RUN).as_deref(),
        Some("queued"),
        "nothing was committed"
    );
    assert_eq!(store.integrity(), altered);

    let mut seen = None;
    store
        .request_run(
            &request("req-2"),
            &new_run("run_01j8x3n1b3c5d7e9f1g3h5j7ka", "req-2"),
            |facts| {
                seen = Some((facts.integrity, facts.records.len()));
                RequestDecision::Rejected {
                    error_json: rejected("integrity_lockdown"),
                }
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(seen, Some((altered, 0)));
    let mut seen = None;
    store
        .expire_confirmations(
            NOW_MS + 2_000,
            |facts, _, _| {
                seen = Some((facts.integrity, facts.records.len()));
                ExpireDecision::Keep
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(seen, Some((altered, 0)));
}

/// The `recover` points of `spec/storage/crash-points.json`. A store holds a running run owned by
/// an enabled schedule, a queued run owned by another, a run waiting for the person, a schedule
/// no interrupted run owns, and one presence challenge a record consumed and one nobody did. The
/// recover transaction stops at each point as a killed process would stop, the same store is
/// opened again, and the test checks what it finds, what the next recovery settles, and that
/// recovery is idempotent: the store ends the same whichever point the first one stopped at.
#[test]
fn every_recover_crash_point_leaves_what_the_registry_says() {
    const QUEUED: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    const WAITING: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m2";
    let registry = spec_json("storage/crash-points.json").unwrap();
    let listed: Vec<String> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["transaction"] == "recover")
        .map(|point| point["point"].as_str().unwrap().to_owned())
        .collect();
    let known: Vec<&str> = RecoverPoint::ALL
        .iter()
        .map(|point| point.as_str())
        .collect();
    assert_eq!(listed, known, "the points are the registry's, in its order");

    let mut settled_states = Vec::new();
    for point in RecoverPoint::ALL {
        let name = point.as_str();
        let (temp, mut store) = prepared(&name.replace('.', "-"));
        crate::support::pause_after_interrupted(&mut store, 1);
        running(&mut store);
        for (run_id, request_id, confirmation_id) in [
            (QUEUED, "req-2", "cfm_01j8x3n1b3c5d7e9f1g3h5j7m1"),
            (WAITING, "req-3", "cfm_01j8x3n1b3c5d7e9f1g3h5j7m2"),
        ] {
            store
                .request_run(
                    &request(request_id),
                    &new_run(run_id, request_id),
                    |_| awaiting(confirmation_id),
                    &mut never,
                )
                .unwrap();
        }
        store.confirm_run(QUEUED, NOW_MS, &mut never).unwrap();
        {
            let raw = temp.raw();
            for (schedule, run, outcome) in [
                ("sch_running", Some(RUN), "dispatched"),
                ("sch_queued", Some(QUEUED), "queued"),
                ("sch_idle", None, ""),
            ] {
                raw.execute(
                    "INSERT INTO schedules (schedule_id, command_id, revision, definition_json,
                        state, pause_reason, proposed_by, active_from_at, cursor_due_at,
                        created_at, updated_at)
                     VALUES (?1, '4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d', 1, '{}', 'enabled',
                        NULL, NULL, ?2, ?2, ?2, ?2)",
                    rusqlite::params![schedule, NOW_MS],
                )
                .unwrap();
                if let Some(run) = run {
                    raw.execute(
                        "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason,
                            run_id, claimed_at)
                         VALUES (?1, 1, ?2, ?3, NULL, ?4, ?2)",
                        rusqlite::params![schedule, NOW_MS, outcome, run],
                    )
                    .unwrap();
                }
            }
            let (chain_id, seq): (i64, i64) = raw
                .query_row(
                    "SELECT chain_id, max(seq) FROM policy_records GROUP BY chain_id",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            raw.execute(
                "INSERT INTO presence_challenges (challenge, decision_fingerprint, issued_at,
                    expires_at, consumed_by_chain_id, consumed_by_seq)
                 VALUES ('used', ?1, ?2, ?3, ?4, ?5), ('unanswered', ?1, ?2, ?3, NULL, NULL)",
                rusqlite::params![FINGERPRINT, NOW_MS, NOW_MS + 60_000, chain_id, seq],
            )
            .unwrap();
            // Consumed by a decision that appends no record: kept, as the record's is.
            raw.execute(
                "INSERT INTO presence_challenges (challenge, decision_fingerprint, issued_at,
                    expires_at, consumed_at)
                 VALUES ('used-without-record', ?1, ?2, ?3, ?2)",
                rusqlite::params![FINGERPRINT, NOW_MS, NOW_MS + 60_000],
            )
            .unwrap();
        }
        let left = recover_snapshot(&temp);

        let stopped = store.recover_stopping(NOW_MS + 10_000, &mut |at| at == point);
        assert!(
            matches!(stopped, Err(StoreError::RecoverCrashed(at)) if at == point),
            "{name}: {stopped:?}"
        );

        // The process is gone; a new one opens the same store.
        drop(store);
        let mut store = open(&temp);
        match point {
            RecoverPoint::BeforeCommit => {
                assert_eq!(
                    recover_snapshot(&temp),
                    left,
                    "{name}: the state the previous incarnation left"
                );
            }
            RecoverPoint::AfterCommit => {
                for run_id in [RUN, QUEUED, WAITING] {
                    let state = state(&store, run_id).unwrap();
                    assert!(
                        overcoil_store::runs::is_terminal(&state),
                        "{name}: {run_id} is {state}"
                    );
                }
            }
        }

        // What the next recovery settles.
        let recovered = store.recover(NOW_MS + 20_000).unwrap();
        match point {
            RecoverPoint::BeforeCommit => assert_eq!(
                recovered,
                Recovered {
                    rejected: 1,
                    cancelled: 1,
                    interrupted: 1,
                    occurrences_blocked: 1,
                    schedules_paused: 1,
                    challenges_removed: 1,
                    enrollments_expired: 0,
                    flows_ended: 0,
                    readings_reanchored: 0,
                },
                "{name}: the same settlements, again"
            ),
            RecoverPoint::AfterCommit => {
                assert_eq!(recovered, Recovered::default(), "{name}: nothing settles");
            }
        }
        assert_eq!(
            store.recover(NOW_MS + 30_000).unwrap(),
            Recovered::default(),
            "{name}: a second recovery changes nothing"
        );

        assert_eq!(state(&store, RUN).as_deref(), Some("interrupted_unknown"));
        assert_eq!(confirmation_state(&store, RUN).as_deref(), Some("used"));
        assert_eq!(state(&store, QUEUED).as_deref(), Some("cancelled"));
        let queued = store.run(QUEUED).unwrap().unwrap();
        assert_eq!(queued.cancel_before_dispatch, Some(true), "{name}");
        assert_eq!(queued.cancel_principal_id, None, "{name}: no principal");
        assert_eq!(state(&store, WAITING).as_deref(), Some("rejected"));
        assert_eq!(
            rejection_code(&store, WAITING).as_deref(),
            Some("confirmation_expired")
        );
        let snapshot = recover_snapshot(&temp);
        assert_eq!(
            snapshot["schedules"],
            json!([
                ["sch_idle", "enabled", null],
                ["sch_queued", "enabled", null],
                ["sch_running", "paused", "interrupted_run"],
            ]),
            "{name}: only the schedule whose run was interrupted pauses"
        );
        assert_eq!(
            snapshot["occurrences"],
            json!([
                ["sch_queued", "blocked", "runtime_restarted", QUEUED],
                ["sch_running", "dispatched", null, RUN],
            ]),
            "{name}: the queued run's occurrence is blocked, the dispatched one kept"
        );
        assert_eq!(
            snapshot["challenges"],
            json!([["used"], ["used-without-record"]]),
            "{name}: only the unconsumed challenge is removed"
        );
        assert_eq!(
            never_decided(&mut store, QUEUED),
            DispatchOutcome::NotQueued,
            "{name}: queued work is never replayed"
        );
        settled_states.push(snapshot["runs"].clone());
    }
    // The ended_at differs by when each recovery ran; the rest is the same.
    let without_times = |runs: &Value| -> Value {
        Value::Array(
            runs.as_array()
                .unwrap()
                .iter()
                .map(|row| Value::Array(row.as_array().unwrap()[..5].to_vec()))
                .collect(),
        )
    };
    assert_eq!(
        without_times(&settled_states[0]),
        without_times(&settled_states[1]),
        "recovery is idempotent"
    );
}

/// The nested-run check reads the process of every run that has not ended: none before the
/// started transaction records one, the recorded pair while the run runs, none once it ends.
#[test]
fn only_a_run_that_has_not_ended_names_its_process() {
    let (_temp, mut store) = prepared("run-processes");
    starting(&mut store);
    assert!(store.active_run_processes().unwrap().is_empty());
    assert_eq!(
        store.run(RUN).unwrap().unwrap().accepted_exit_codes,
        None,
        "no process, no codes"
    );
    assert!(
        store
            .run_started(
                RUN,
                &Started {
                    started_at: NOW_MS + 2_000,
                    process_id: 4242,
                    process_started_at: NOW_MS + 1_900,
                    bash_version: None,
                    state_started_empty: None,
                    accepted_exit_codes: &[3, 0],
                    flow_clock: None,
                },
                &mut never,
            )
            .unwrap()
    );
    assert_eq!(
        store.active_run_processes().unwrap(),
        vec![(4242, NOW_MS + 1_900)]
    );
    // The accepted exit codes are kept ascending with the process.
    assert_eq!(
        store.run(RUN).unwrap().unwrap().accepted_exit_codes,
        Some(vec![0, 3])
    );
    assert!(store.finish_run(RUN, &succeeded(), &mut never).unwrap());
    assert!(store.active_run_processes().unwrap().is_empty());
}

/// The finish transaction keeps the routine's status beside the process outcome and writes the
/// result row in the same commit; a run that already ended keeps the row it has.
#[test]
fn finishing_records_the_result_beside_the_process_outcome() {
    let (_temp, mut store) = prepared("finish-result");
    running(&mut store);
    assert_eq!(store.run_result(RUN).unwrap(), None);
    assert!(store.finish_run(RUN, &succeeded(), &mut never).unwrap());
    let row = store.run(RUN).unwrap().unwrap();
    assert_eq!(row.state, "succeeded");
    assert_eq!(row.exit_code, Some(0));
    assert_eq!(row.result_file.as_deref(), Some("valid"));
    assert_eq!(row.result_status.as_deref(), Some("incomplete"));
    assert_eq!(
        store.run_result(RUN).unwrap(),
        Some(StoredResult {
            result_json: Some(r#"{"overcoil_result":1,"status":"incomplete"}"#.to_owned()),
            diagnostics_json: "[]".to_owned(),
            read_at: NOW_MS + 2_900,
            result_expired_at: None,
        })
    );
    let mut again = succeeded();
    again.result_status = Some("failed".to_owned());
    assert!(!store.finish_run(RUN, &again, &mut never).unwrap());
    assert_eq!(
        store.run(RUN).unwrap().unwrap().result_status.as_deref(),
        Some("incomplete")
    );
    assert!(store.output_folders().unwrap().is_empty());

    // A run with no usable result keeps its diagnostics beside a JSON null, which is not the
    // SQL NULL retention leaves.
    let (_temp, mut store) = prepared("finish-no-result");
    running(&mut store);
    let mut invalid = succeeded();
    invalid.result_file = Some("invalid".to_owned());
    invalid.result_status = None;
    invalid.result = Some(ResultRecord {
        result_json: "null".to_owned(),
        diagnostics_json: r#"[{"code":"result_json_invalid","severity":"error","field":null}]"#
            .to_owned(),
        read_at: NOW_MS + 2_900,
    });
    assert!(store.finish_run(RUN, &invalid, &mut never).unwrap());
    let stored = store.run_result(RUN).unwrap().unwrap();
    assert_eq!(stored.result_json.as_deref(), Some("null"));
    assert_eq!(stored.result_expired_at, None);
}

#[cfg(test)]
mod artifact_helpers {
    use super::*;

    pub const COMMAND: &str = "8730cfc7-f70a-4e48-b37f-bff7d321c5e0";

    pub fn admitted(path: &str, size: u64, expires_at: Option<i64>) -> AdmittedArtifact {
        AdmittedArtifact {
            path: path.to_owned(),
            size_bytes: size,
            media_type: None,
            admitted_at: NOW_MS + 3_000,
            expires_at,
        }
    }
}

use artifact_helpers::*;

/// The finish transaction records one row per admitted artifact in the same commit as the
/// outcome; the listing is in byte order of paths, and only rows not removed count towards the
/// budget.
#[test]
fn finishing_records_the_admitted_artifacts() {
    let (_temp, mut store) = prepared("finish-artifacts");
    running(&mut store);
    assert_eq!(store.kept_artifact_bytes().unwrap(), 0);
    let mut finish = succeeded();
    finish.artifacts = vec![
        admitted("B.md", 5, Some(NOW_MS + 10_000)),
        admitted("a/x.json", 7, None),
    ];
    finish.artifacts[1].media_type = Some("application/json".to_owned());
    assert!(store.finish_run(RUN, &finish, &mut never).unwrap());
    let listed = store.artifacts(RUN).unwrap();
    assert_eq!(
        listed.iter().map(|a| a.path.as_str()).collect::<Vec<_>>(),
        ["B.md", "a/x.json"]
    );
    assert_eq!(
        store.artifact(RUN, "a/x.json").unwrap(),
        Some(ArtifactRecord {
            path: "a/x.json".to_owned(),
            size_bytes: 7,
            media_type: Some("application/json".to_owned()),
            admitted_at: NOW_MS + 3_000,
            expires_at: None,
            removed_at: None,
            removal_reason: None,
        })
    );
    assert_eq!(store.artifact(RUN, "gone").unwrap(), None);
    assert_eq!(store.kept_artifact_bytes().unwrap(), 12);
    assert_eq!(store.run(RUN).unwrap().unwrap().payloads_expired_at, None);
}

/// `ARCHITECTURE.md` §10.2, metadata-only retention works: the finish of a command that keeps metadata
/// only writes its artifact rows already removed, its result as expired with the diagnostics
/// kept, no output chunk, and the run's payloads as expired; its state and byte counts stay.
#[test]
fn a_metadata_only_finish_keeps_no_payload() {
    let (temp, mut store) = prepared("finish-metadata-only");
    running(&mut store);
    store
        .append_output(RUN, &[chunk(1)], NOW_MS + 2_500, &mut never)
        .unwrap();
    let mut finish = succeeded();
    finish.metadata_only = true;
    finish.artifacts = vec![admitted("report.md", 5, Some(NOW_MS + 10_000))];
    finish.result.as_mut().unwrap().diagnostics_json =
        r#"[{"code":"artifact_entry_skipped","severity":"warning","field":null}]"#.to_owned();
    assert!(store.finish_run(RUN, &finish, &mut never).unwrap());
    let row = store.run(RUN).unwrap().unwrap();
    assert_eq!(row.state, "succeeded");
    assert_eq!(row.result_status.as_deref(), Some("incomplete"));
    assert_eq!(row.payloads_expired_at, Some(finish.ended_at));
    assert_eq!(row.last_output_seq, 1, "the sequence stays as metadata");
    assert_eq!(chunks(&temp), 0);
    let stored = store.run_result(RUN).unwrap().unwrap();
    assert_eq!(stored.result_json, None);
    assert_eq!(stored.result_expired_at, Some(finish.ended_at));
    assert!(stored.diagnostics_json.contains("artifact_entry_skipped"));
    let listed = store.artifacts(RUN).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].removed_at, Some(finish.ended_at));
    assert_eq!(listed[0].removal_reason.as_deref(), Some("metadata_only"));
    assert_eq!(store.kept_artifact_bytes().unwrap(), 0);
}

/// The limits admission reads: the defaults with no decision, a global reduction, a command's
/// shorter expiry winning and a longer one having no effect, and the metadata-only flag.
#[test]
fn artifact_limits_take_the_smaller_of_the_global_and_the_commands() {
    let (_temp, mut store) = prepared("artifact-limits");
    assert_eq!(
        store.artifact_limits(COMMAND).unwrap(),
        ArtifactLimits {
            budget_bytes: ARTIFACT_BUDGET_BYTES,
            max_age_ms: ARTIFACT_MAX_AGE_MS,
            metadata_only: false,
        }
    );
    let decide = |store: &mut Store, settings: RetentionSettings| {
        store
            .append_retention_decision(&settings, None, None, NOW_MS)
            .unwrap();
    };
    let none = RetentionSettings {
        artifact_budget_bytes: None,
        artifact_max_age_ms: None,
        command_id: None,
        metadata_only: false,
        run_max_age_ms: None,
        run_max_count: None,
        run_max_output_bytes: None,
    };
    decide(
        &mut store,
        RetentionSettings {
            artifact_budget_bytes: Some(1000),
            artifact_max_age_ms: Some(86_400_000),
            ..none.clone()
        },
    );
    decide(
        &mut store,
        RetentionSettings {
            command_id: Some(COMMAND.to_owned()),
            metadata_only: true,
            artifact_max_age_ms: Some(3_600_000),
            ..none.clone()
        },
    );
    decide(
        &mut store,
        RetentionSettings {
            command_id: Some("2d5b4c68-1f7e-4a2b-9c3d-4e5f6a7b8c9d".to_owned()),
            artifact_max_age_ms: Some(999_999_999_999),
            ..none
        },
    );
    assert_eq!(
        store.artifact_limits(COMMAND).unwrap(),
        ArtifactLimits {
            budget_bytes: 1000,
            max_age_ms: 3_600_000,
            metadata_only: true,
        }
    );
    assert_eq!(
        store
            .artifact_limits("2d5b4c68-1f7e-4a2b-9c3d-4e5f6a7b8c9d")
            .unwrap(),
        ArtifactLimits {
            budget_bytes: 1000,
            max_age_ms: 86_400_000,
            metadata_only: false,
        }
    );
}

/// The artifact part of the retention transaction: an expiry that has passed is marked, one
/// that is exactly now is not, a protected artifact and one already removed are left alone, and
/// the marks are committed before the point `retention.after_mark`, where a stop leaves them.
#[test]
fn expiring_artifacts_marks_only_what_has_passed() {
    let (temp, mut store) = prepared("expire-artifacts");
    running(&mut store);
    let mut finish = succeeded();
    finish.artifacts = vec![
        admitted("later.json", 1, Some(NOW_MS + 20_000)),
        admitted("kept.csv", 2, None),
        admitted("report.md", 4, Some(NOW_MS + 19_999)),
        admitted("z.txt", 8, Some(NOW_MS + 1)),
    ];
    assert!(store.finish_run(RUN, &finish, &mut never).unwrap());
    temp.raw()
        .execute(
            "UPDATE artifacts SET removed_at = 5, removal_reason = 'person' WHERE path = 'z.txt'",
            [],
        )
        .unwrap();
    let mut asked = Vec::new();
    let stopped = store.expire_artifacts(NOW_MS + 20_000, &mut |point| {
        asked.push(point);
        true
    });
    assert!(matches!(
        stopped,
        Err(StoreError::RetentionCrashed(RetentionPoint::AfterMark))
    ));
    assert_eq!(asked, [RetentionPoint::AfterMark]);
    // The commit returned before the point: another store sees the mark.
    let store = open(&temp);
    let listed = store.artifacts(RUN).unwrap();
    let reasons: Vec<(&str, Option<&str>)> = listed
        .iter()
        .map(|a| (a.path.as_str(), a.removal_reason.as_deref()))
        .collect();
    assert_eq!(
        reasons,
        [
            ("kept.csv", None),
            ("later.json", None),
            ("report.md", Some("expired")),
            ("z.txt", Some("person")),
        ]
    );
    assert_eq!(store.kept_artifact_bytes().unwrap(), 3);
    let mut store = store;
    assert_eq!(
        store
            .expire_artifacts(NOW_MS + 20_001, &mut |_| false)
            .unwrap(),
        [MarkedArtifact {
            run_id: RUN.to_owned(),
            path: "later.json".to_owned(),
        }]
    );
    assert!(
        store
            .expire_artifacts(NOW_MS + 99_999_999, &mut |_| false)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_retention_points_are_the_registrys() {
    let registry = spec_json("storage/crash-points.json").unwrap();
    let listed: Vec<String> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["transaction"] == "retention")
        .map(|point| point["point"].as_str().unwrap().to_owned())
        .collect();
    let known: Vec<&str> = RetentionPoint::ALL.iter().map(|p| p.as_str()).collect();
    assert_eq!(listed, known);
}

/// An answer that carries a presence assertion consumes its challenge in the answer's own
/// commit: a challenge the store never issued, or one already consumed, refuses the answer and
/// changes nothing, and a consumed challenge stays so once the run is answered.
#[test]
fn an_answer_consumes_its_presence_challenge_in_its_own_commit() {
    use overcoil_store::chain::ChallengeRow;
    let issue = |store: &mut Store, challenge: &str| {
        store
            .issue_challenge(&ChallengeRow {
                challenge: challenge.to_owned(),
                decision_fingerprint: "5".repeat(64),
                issued_at: NOW_MS,
                expires_at: NOW_MS + 120_000,
                consumed: false,
                run_id: Some(RUN.to_owned()),
            })
            .unwrap();
    };
    for decline in [false, true] {
        let (temp, mut store) = prepared(if decline {
            "consume-decline"
        } else {
            "consume-confirm"
        });
        request_awaiting(&mut store, &mut never).unwrap();
        let answer = |store: &mut Store, challenge: &str| {
            if decline {
                store.decline_run_consuming(
                    RUN,
                    &rejected("confirmation_declined"),
                    NOW_MS + 1_000,
                    Some(challenge),
                )
            } else {
                store.confirm_run_consuming(RUN, NOW_MS + 1_000, Some(challenge), &mut never)
            }
        };
        assert!(matches!(
            answer(&mut store, "never-issued").unwrap_err(),
            StoreError::ChallengeUnavailable { used: false }
        ));
        assert_eq!(state(&store, RUN).as_deref(), Some("awaiting_confirmation"));

        issue(&mut store, "spent");
        issue(&mut store, "fresh");
        temp.raw()
            .execute(
                "UPDATE presence_challenges SET consumed_at = ?1 WHERE challenge = 'spent'",
                [NOW_MS],
            )
            .unwrap();
        assert!(matches!(
            answer(&mut store, "spent").unwrap_err(),
            StoreError::ChallengeUnavailable { used: true }
        ));
        assert_eq!(state(&store, RUN).as_deref(), Some("awaiting_confirmation"));
        assert!(!store.challenge("fresh").unwrap().unwrap().consumed);

        assert_eq!(
            answer(&mut store, "fresh").unwrap(),
            AnswerOutcome::Recorded
        );
        let row = store.challenge("fresh").unwrap().unwrap();
        assert!(row.consumed);
        assert_eq!(row.run_id.as_deref(), Some(RUN));
        assert_eq!(
            state(&store, RUN).as_deref(),
            Some(if decline { "rejected" } else { "queued" })
        );
    }
}

/// The request transaction records the title the command's file declares at the run's revision
/// with the run, and the run keeps it through its end.
#[test]
fn a_requested_run_keeps_the_title_it_was_requested_under() {
    let (_temp, mut store) = prepared("title");
    request_awaiting(&mut store, &mut never).unwrap();
    let run = store.run(RUN).unwrap().unwrap();
    assert_eq!(run.name, "base-command");
    assert_eq!(run.title.as_deref(), Some("Base command"));
    store
        .decline_run(RUN, &rejected("confirmation_declined"), NOW_MS + 1_000)
        .unwrap();
    assert_eq!(
        store.run(RUN).unwrap().unwrap().title.as_deref(),
        Some("Base command"),
        "ending the run leaves its title"
    );
}
