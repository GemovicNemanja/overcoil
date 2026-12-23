//! The problem log (`spec/protocol/operations.md`, problems): every case of
//! `spec/protocol/fixtures/problems.json`, and the operations through a running runtime.
//!
//! A record case builds the event it names through the store's own transactions, which record
//! the problem, or none, in their own commits, and then reads it as the app reads it with
//! `problem.list`, comparing what the case lists and finding none of the values it says are
//! never stored in the row or the served problem; a refusal is recorded as the approval endpoint
//! records one. A resolve case builds the problem and the events after it in a real store. A
//! read case asks the visibility rule alone, as `observation.json`'s cases ask theirs, and the
//! operations' tests below read the same rule through real sessions.

use crate::support;

use std::time::Duration;

use overcoil_fixtures::{Manifest, spec_json};
use overcoil_protocol::envelope::{ProtocolError, Response};
use overcoil_protocol::ops::{Capability, ClientKind, Source};
use overcoil_runtime::problems::{About, reads, recorded_refusal};
use overcoil_runtime::serve::Running;
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::invocation::{ConfirmationPolicy, ConfirmationState};
use overcoil_store::open::Store;
use overcoil_store::policy::{Admission, Payload, Policy, RootRegistration};
use overcoil_store::problems::{Deciding, RefusedDecision};
use overcoil_store::runs::{
    Dispatch, DispatchDecision, Finish, NewConfirmation, NewRun, PrincipalRow, Request,
    RequestDecision, never,
};
use overcoil_store::tombstones::{Archive, Tombstone};
use serde_json::{Map, Value, json};
use support::{Client, FakeVerifier, HeldClock, NOW_MS, Temp, base_command};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7pr";
    pub const BASE_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const SCHEDULE: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7pr";
    pub const RUN: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7pr";
    /// A schedule's definition as the runtime reads it back.
    pub const DEFINITION: &str = r#"{"overcoil_schedule":1,"timing":{"kind":"daily","times":["09:00"],"time_zone":"UTC"},"inputs":{}}"#;
    pub const FINGERPRINT: &str =
        "fb1509f433e0a386096248b2266fccb57cabbce5b3fb2697c4f41349d92deb2f";

    /// The command a resolve case names by a letter.
    pub fn command(letter: &str) -> &'static str {
        match letter {
            "a" => "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "b" => "5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d",
            other => panic!("no command {other}"),
        }
    }

    /// A store with the root registered and a principal's row, for a test's own events.
    pub fn store(temp: &Temp) -> Store {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PRINCIPAL.to_owned(),
                name: "tester".to_owned(),
                kind: ClientKind::Cli,
                display_name: "Tester".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [9; 32],
                created_at: NOW_MS,
            })
            .unwrap();
        store
    }

    /// An error object with the registry's members for `code` and the case's details.
    pub fn error(code: &str, details: &Value) -> ProtocolError {
        *overcoil_runtime::error::error(code, "Refused.", None, details.clone())
    }

    pub fn error_json(code: &str, details: &Value) -> String {
        serde_json::to_string(&error(code, details)).unwrap()
    }

    /// Requests a run of `command_id` at `at`, decided as `decision` says.
    pub fn request(
        store: &mut Store,
        run_id: &str,
        command_id: &str,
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
                    command_id: command_id.to_owned(),
                    root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                    path: "base.md".to_owned(),
                    name: "base-command".to_owned(),
                    title: Some("Base command".to_owned()),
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

    pub fn awaiting(run_id: &str, at: i64) -> RequestDecision {
        RequestDecision::AwaitingConfirmation(NewConfirmation {
            confirmation_id: format!("cfm_{}", &run_id[4..]),
            fingerprint: FINGERPRINT.to_owned(),
            policy: ConfirmationPolicy::Confirm,
            target_json: "null".to_owned(),
            created_at: at,
            expires_at: at + 300_000,
        })
    }

    /// Takes a principal's run of `command_id`, requested at `at`, to `starting`.
    pub fn starting(store: &mut Store, run_id: &str, command_id: &str, at: i64) {
        request(store, run_id, command_id, at, awaiting(run_id, at));
        store.confirm_run(run_id, at, &mut never).unwrap();
        let manifest = Manifest::load("policy", "invocations").unwrap();
        let invocation = &manifest.document["invocations"]["report"];
        let confirmation = format!("cfm_{}", &run_id[4..]);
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

    /// The finish of a process in `state` at `at`, as the case's failure says it ended.
    pub fn finish(state: &str, at: i64, failure: &Value) -> Finish {
        Finish {
            state: state.to_owned(),
            ended_at: at,
            exit_code: failure["exit_code"].as_i64(),
            signal: failure["signal"].as_str().map(str::to_owned),
            spawn_error: failure["spawn_error"].as_str().map(str::to_owned),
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

    /// Writes rows directly, as earlier transactions would have left them, with foreign keys
    /// unchecked, so a case builds only the rows its event reads.
    pub fn raw(temp: &Temp, sql: &str) {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
            .unwrap()
            .execute_batch(&format!("PRAGMA foreign_keys = OFF;\n{sql}"))
            .unwrap();
    }

    /// An enabled schedule of the base command and a scheduled run queued for its occurrence.
    pub fn scheduled(temp: &Temp, run_id: &str, due_at: i64) {
        raw(
            temp,
            &format!(
                "INSERT OR IGNORE INTO schedules (schedule_id, command_id, revision,
                    definition_json, state, proposed_by, active_from_at, cursor_due_at,
                    created_at, updated_at)
                 VALUES ('{SCHEDULE}', '{BASE_ID}', 1, '{DEFINITION}', 'enabled', NULL, 0, 0, 0, 0);
                 INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                    schedule_id, state, requested_at, full_file_revision, executable_digest,
                    schema_digest, inputs_json, last_output_seq)
                 VALUES ('{run_id}', '{BASE_ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'base.md',
                    'base-command', 'schedule', '{SCHEDULE}', 'queued', {due_at}, '{rev}',
                    '{rev}', '{rev}', '{{}}', 0);
                 INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                    claimed_at)
                 VALUES ('{SCHEDULE}', 1, {due_at}, 'queued', NULL, '{run_id}', {due_at});",
                rev = "1".repeat(64)
            ),
        );
    }

    /// A run in `running` requested as `requested_by` says: a step run of a flow whose own run
    /// `origin` requested, or a verification's run.
    pub fn running_apart(temp: &Temp, run_id: &str, requested_by: &str, origin: &str, step: &str) {
        let rev = "1".repeat(64);
        let common =
            format!("'{BASE_ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'base.md', 'base-command'");
        match requested_by {
            "flow" => {
                let flow_run = "run_01j8x3n1b3c5d7e9f1g3h5j7fl";
                let requester = match origin {
                    "schedule" => format!("'schedule', NULL, '{SCHEDULE}'"),
                    _ => format!("'principal', '{PRINCIPAL}', NULL"),
                };
                raw(
                    temp,
                    &format!(
                        "INSERT OR IGNORE INTO schedules (schedule_id, command_id, revision,
                            definition_json, state, proposed_by, active_from_at, cursor_due_at,
                            created_at, updated_at)
                         VALUES ('{SCHEDULE}', '{BASE_ID}', 1, '{DEFINITION}', 'enabled', NULL,
                            0, 0, 0, 0);
                         INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                            principal_id, schedule_id, state, requested_at, ended_at,
                            full_file_revision, executable_digest, schema_digest, inputs_json,
                            last_output_seq, flow)
                         VALUES ('{flow_run}', {common}, {requester}, 'succeeded', {NOW_MS},
                            {NOW_MS}, '{rev}', '{rev}', '{rev}', '{{}}', 0, 1);
                         INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                            state, requested_at, started_at, full_file_revision,
                            executable_digest, schema_digest, inputs_json, last_output_seq)
                         VALUES ('{run_id}', {common}, 'flow', 'running', {NOW_MS}, {NOW_MS},
                            '{rev}', '{rev}', '{rev}', '{{}}', 0);
                         INSERT INTO flow_step_runs (run_id, flow_run_id, step, items_json,
                            attempt, claim, detached, dedupe_key)
                         VALUES ('{run_id}', '{flow_run}', '{step}', '[]', 1, 1, 0, NULL);"
                    ),
                );
            }
            _ => raw(
                temp,
                &format!(
                    "INSERT INTO verifications (verification_id, command_id, principal_id,
                        request_id, state, started_at, completed_at, full_file_revision,
                        executable_digest, examples_revision, record_json, rejection_json)
                     VALUES ('vfy_01j8x3n1b3c5d7e9f1g3h5j7pr', '{BASE_ID}', '{PRINCIPAL}',
                        'req-v', 'in_progress', {NOW_MS}, NULL, '{rev}', '{rev}', '{rev}', NULL,
                        NULL);
                     INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                        verification_id, verification_case, verification_repetition, state,
                        requested_at, started_at, full_file_revision, executable_digest,
                        schema_digest, inputs_json, last_output_seq)
                     VALUES ('{run_id}', {common}, 'verification',
                        'vfy_01j8x3n1b3c5d7e9f1g3h5j7pr', 'case', 1, 'running', {NOW_MS},
                        {NOW_MS}, '{rev}', '{rev}', '{rev}', '{{}}', 0);"
                ),
            ),
        }
    }

    /// Builds a record case's event in the store.
    pub fn record(temp: &Temp, store: &mut Store, event: &Value) {
        if let Some(run) = event.get("run") {
            let requested_by = run["requested_by"].as_str().unwrap();
            let state = run["state"].as_str().unwrap();
            let rejection = &run["rejection"];
            let code = rejection["code"].as_str().unwrap_or_default();
            let details = &rejection["details"];
            match (requested_by, state) {
                ("principal", "rejected") if code == "confirmation_declined" => {
                    request(store, RUN, BASE_ID, NOW_MS, awaiting(RUN, NOW_MS));
                    store
                        .decline_run(RUN, &error_json(code, details), NOW_MS + 5)
                        .unwrap();
                }
                ("principal", "rejected") => request(
                    store,
                    RUN,
                    BASE_ID,
                    NOW_MS,
                    RequestDecision::Rejected {
                        error_json: error_json(code, details),
                    },
                ),
                ("principal", "cancelled") => {
                    request(store, RUN, BASE_ID, NOW_MS, RequestDecision::Queued);
                    store
                        .cancel_run(RUN, Some(PRINCIPAL), NOW_MS + 5, &mut never)
                        .unwrap();
                }
                ("principal", _) => {
                    starting(store, RUN, BASE_ID, NOW_MS);
                    store
                        .finish_run(RUN, &finish(state, NOW_MS + 5, &run["failure"]), &mut never)
                        .unwrap();
                }
                ("schedule", "rejected") => {
                    scheduled(temp, RUN, NOW_MS);
                    store
                        .dispatch_run(
                            RUN,
                            NOW_MS + 5,
                            |_| DispatchDecision::Refuse {
                                error_json: error_json(code, details),
                                confirmation: ConfirmationState::Invalidated,
                            },
                            &mut never,
                        )
                        .unwrap();
                }
                (apart, _) => {
                    let origin = run["flow_step"]["origin"].as_str().unwrap_or_default();
                    let step = run["flow_step"]["step"].as_str().unwrap_or("step");
                    running_apart(temp, RUN, apart, origin, step);
                    store
                        .finish_run(RUN, &finish(state, NOW_MS + 5, &run["failure"]), &mut never)
                        .unwrap();
                }
            }
        } else if let Some(occurrence) = event.get("occurrence") {
            scheduled(temp, RUN, NOW_MS);
            store
                .dispatch_run(
                    RUN,
                    NOW_MS + 5,
                    |_| DispatchDecision::Block {
                        reason: occurrence["reason"].as_str().unwrap().to_owned(),
                        cause: occurrence["cause"].as_str().map(str::to_owned),
                    },
                    &mut never,
                )
                .unwrap();
        } else {
            let refusal = &event["refusal"];
            let op = refusal["operation"].as_str().unwrap();
            let params = refusal["params"].as_object().unwrap();
            let error = error(
                refusal["error"]["code"].as_str().unwrap(),
                &refusal["error"]["details"],
            );
            if let Some(recorded) = recorded_refusal(op, params, &error) {
                store
                    .record_refused_decision(&RefusedDecision {
                        problem_id: "prb_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                        recorded_at: NOW_MS + 5,
                        operation: recorded.operation,
                        stage: recorded.stage.as_str().to_owned(),
                        command_id: recorded.command_id,
                        error_json: serde_json::to_string(&error).unwrap(),
                    })
                    .unwrap();
            }
        }
    }

    /// Every value of every problem row, as text.
    pub fn stored(temp: &Temp) -> String {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = conn.prepare("SELECT * FROM problems").unwrap();
        let count = statement.column_count();
        statement
            .query_map([], |row| {
                let mut values = Vec::new();
                for index in 0..count {
                    let value: rusqlite::types::Value = row.get(index)?;
                    values.push(format!("{value:?}"));
                }
                Ok(values.join("|"))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .join("\n")
    }

    pub fn problem_rows(temp: &Temp) -> usize {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM problems", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| usize::try_from(count).unwrap())
            .unwrap()
    }

    /// Starts the runtime on a clock held at `now`, so what the problems' instants say about
    /// their age never depends on the day the test runs.
    pub async fn start_at(temp: &Temp, now: i64) -> Running {
        overcoil_runtime::serve::start(
            temp.config_with(FakeVerifier::accepting(), HeldClock::at(now)),
        )
        .await
        .unwrap()
    }

    pub async fn app_client(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub async fn listed(client: &mut Client, params: Value) -> Vec<Value> {
        ok(client.call("problem.list", params, None).await)["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub fn admission(command_id: &str, generation: u64) -> Payload {
        Payload::Admission(Admission {
            buttons: None,
            command_id: command_id.to_owned(),
            executable_digest: "2".repeat(64),
            full_file_revision: "1".repeat(64),
            generation,
            policy: Policy::Confirm,
            profiles: Vec::new(),
            root: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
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

    pub fn archive(command_id: &str, at: i64) -> Archive {
        Archive {
            revision: NewRevision {
                command_id: command_id.to_owned(),
                full_file_revision: "4".repeat(64),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: at,
                source: b"abc".to_vec(),
            },
            tombstone: Tombstone {
                command_id: command_id.to_owned(),
                archived_at: at,
                root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                path: "archived.md".to_owned(),
                full_file_revision: "4".repeat(64),
                archived_by: None,
                restored_at: None,
            },
        }
    }

    /// The capabilities a read case's principal holds.
    pub fn capabilities(principal: &Value) -> Vec<Capability> {
        serde_json::from_value(principal["capabilities"].clone()).unwrap()
    }

    /// What a read case's problem is about, for its principal.
    pub fn about(name: &str, principal: &Value) -> About {
        let button = principal["kind"] == "raycast" || principal["kind"] == "stream_deck";
        let sees = |command: &str| {
            !button
                || principal["sees"]
                    .as_array()
                    .is_some_and(|seen| seen.iter().any(|seen| seen == command))
        };
        match name {
            "own_run" => About::Run {
                requested_it: true,
                scheduled: false,
            },
            "other_run" => About::Run {
                requested_it: false,
                scheduled: false,
            },
            "scheduled_run" => About::Run {
                requested_it: false,
                scheduled: true,
            },
            "occurrence" => About::Occurrence,
            "decision_about_no_command" => About::Decision { sees_command: None },
            "decision_about_button_command" => About::Decision {
                sees_command: Some(sees("button_command")),
            },
            "decision_about_command" => About::Decision {
                sees_command: Some(sees("command")),
            },
            other => panic!("no problem {other}"),
        }
    }
}

use helpers::*;

/// Every record case: the event's transaction records the problems the case says, and the one it
/// records reads, through `problem.list` as the app reads it, with the case's kind, code, reason,
/// next step and decision, the members it says are set, and none of the values never stored.
#[tokio::test]
async fn each_recorded_event_reads_as_the_fixture_says() {
    let manifest = Manifest::load("protocol", "problems").unwrap();
    let mut checked = 0;
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        if input["check"] != "record" {
            continue;
        }
        let expected = case.expected().unwrap();
        let temp = Temp::new();
        temp.write_command("base", &base_command());
        {
            let mut store = store(&temp);
            record(&temp, &mut store, &input["event"]);
        }
        let recorded = expected["recorded"].as_u64().unwrap();
        assert_eq!(
            problem_rows(&temp),
            usize::try_from(recorded).unwrap(),
            "{}",
            case.name
        );
        checked += 1;
        if recorded == 0 {
            continue;
        }
        let running = start_at(&temp, NOW_MS + 60_000).await;
        let mut app = app_client(&running).await;
        let items = listed(&mut app, json!({"state": "all"})).await;
        running.stop().await;
        assert_eq!(items.len(), 1, "{}: {items:?}", case.name);
        let problem = &items[0];
        let name = &case.name;
        for member in ["kind", "code", "reason", "decision"] {
            assert_eq!(problem[member], expected[member], "{name}: {member}");
        }
        assert_eq!(
            problem["next_step"]
                .get("action")
                .cloned()
                .unwrap_or(Value::Null),
            expected["next_step"],
            "{name}: next_step"
        );
        for member in ["run_id", "flow_step", "occurrence", "failure"] {
            assert_eq!(
                !problem[member].is_null(),
                expected[member].as_bool().unwrap(),
                "{name}: {member}"
            );
        }
        let served = problem.to_string();
        let row = stored(&temp);
        for never in expected["never_stored"].as_array().into_iter().flatten() {
            let never = never.as_str().unwrap();
            assert!(!served.contains(never), "{name}: served {never}");
            assert!(!row.contains(never), "{name}: stored {never}");
        }
    }
    assert!(checked > 0);
}

/// Every resolve case: the problem, then the events after it in order, each in its own commit as
/// the runtime makes it, resolve it as the case says, or leave it open. A decision of
/// `decision.admit` appends its command's admission in its own commit, as the operation does.
#[test]
fn each_resolution_follows_the_fixture() {
    let manifest = Manifest::load("protocol", "problems").unwrap();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        if input["check"] != "resolve" {
            continue;
        }
        let temp = Temp::new();
        let mut store = store(&temp);
        let problem = &input["problem"];
        let command_id = problem["command"].as_str().map(command);
        let events = input["events"].as_array().unwrap();
        // A run requested before the problem is requested first, and ends in its turn.
        let mut at = NOW_MS;
        let mut early = Vec::new();
        for (index, event) in events.iter().enumerate() {
            if event["run"]["requested"] == "before" {
                let run_id = format!("run_01j8x3n1b3c5d7e9f1g3h5j7e{index}");
                starting(
                    &mut store,
                    &run_id,
                    command(event["run"]["command"].as_str().unwrap()),
                    at,
                );
                early.push((index, run_id));
            }
        }
        at += 100;
        let problem_id = "prb_01j8x3n1b3c5d7e9f1g3h5j7k9";
        let made = "run_01j8x3n1b3c5d7e9f1g3h5j7m0".to_owned();
        match problem["kind"].as_str().unwrap() {
            "run_failed" => {
                starting(&mut store, &made, command_id.unwrap(), at);
                store
                    .finish_run(
                        &made,
                        &finish("failed", at + 1, &json!({"exit_code": 1})),
                        &mut never,
                    )
                    .unwrap();
            }
            "run_rejected" => request(
                &mut store,
                &made,
                command_id.unwrap(),
                at,
                RequestDecision::Rejected {
                    error_json: error_json("not_approved", &json!({"reason": "never_approved"})),
                },
            ),
            "occurrence_blocked" => {
                scheduled(&temp, &made, at);
                store
                    .dispatch_run(
                        &made,
                        at + 1,
                        |_| DispatchDecision::Block {
                            reason: "needs_review".to_owned(),
                            cause: Some("file_changed".to_owned()),
                        },
                        &mut never,
                    )
                    .unwrap();
            }
            _ => store
                .record_refused_decision(&RefusedDecision {
                    problem_id: problem_id.to_owned(),
                    recorded_at: at + 1,
                    operation: problem["operation"].as_str().unwrap().to_owned(),
                    stage: "decision".to_owned(),
                    command_id: command_id.map(str::to_owned),
                    error_json: error_json(
                        "presence_required",
                        &json!({"reason": "decision_mismatch"}),
                    ),
                })
                .unwrap(),
        }
        at += 100;
        let mut generation = 0;
        for (index, event) in events.iter().enumerate() {
            at += 100;
            if let Some(run) = event.get("run") {
                let run_id = early
                    .iter()
                    .find(|(early, _)| *early == index)
                    .map(|(_, run_id)| run_id.clone())
                    .unwrap_or_else(|| {
                        let run_id = format!("run_01j8x3n1b3c5d7e9f1g3h5j7r{index}");
                        starting(
                            &mut store,
                            &run_id,
                            command(run["command"].as_str().unwrap()),
                            at,
                        );
                        run_id
                    });
                store
                    .finish_run(
                        &run_id,
                        &finish(
                            run["state"].as_str().unwrap(),
                            at + 50,
                            &json!({"exit_code": 0}),
                        ),
                        &mut never,
                    )
                    .unwrap();
            } else if let Some(admitted) = event.get("admission") {
                generation += 1;
                store
                    .append(
                        admission(command(admitted["command"].as_str().unwrap()), generation),
                        at,
                    )
                    .unwrap();
            } else if let Some(archived) = event.get("archive") {
                store
                    .archive_command(
                        &archive(command(archived["command"].as_str().unwrap()), at),
                        None,
                        at,
                        &mut |_| false,
                    )
                    .unwrap();
            } else {
                let decision = &event["decision"];
                let operation = decision["operation"].as_str().unwrap().to_owned();
                let commands: Vec<String> = decision["command"]
                    .as_str()
                    .map(|letter| command(letter).to_owned())
                    .into_iter()
                    .collect();
                store.set_deciding(Some(Deciding {
                    operation: operation.clone(),
                    commands: commands.clone(),
                }));
                if operation == "decision.admit" {
                    generation += 1;
                    store
                        .append(admission(&commands[0], generation), at)
                        .unwrap();
                } else {
                    store
                        .append(
                            Payload::RootRegistration(RootRegistration {
                                name: format!("decided-{index}"),
                                path: format!("/tmp/decided-{index}"),
                                root_id: format!("root_01j8x3n1b3c5d7e9f1g3h5j7d{index}"),
                            }),
                            at,
                        )
                        .unwrap();
                }
                store.set_deciding(None);
            }
        }
        let resolved = match problem["kind"].as_str().unwrap() {
            "decision_refused" => store.problem(problem_id).unwrap(),
            _ => store.problem_of_run(&made).unwrap(),
        }
        .unwrap()
        .resolved_by;
        assert_eq!(
            resolved.map(Value::String).unwrap_or(Value::Null),
            case.expected().unwrap()["resolved_by"],
            "{}",
            case.name
        );
    }
}

/// Every read case, through the visibility rule alone.
#[test]
fn each_read_follows_the_fixture() {
    let manifest = Manifest::load("protocol", "problems").unwrap();
    let mut checked = 0;
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        if input["check"] != "read" {
            continue;
        }
        let principal = &input["principal"];
        let capabilities = capabilities(principal);
        let readable: Vec<&str> = input["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .filter(|name| reads(&capabilities, about(name, principal)))
            .collect();
        let expected = case.expected().unwrap();
        if input["operation"] == "problem.show" {
            assert!(readable.is_empty(), "{}", case.name);
            assert_eq!(expected["code"], "not_found");
            assert_eq!(expected["resource"], "problem");
        } else {
            let listed: Vec<&str> = expected["listed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap())
                .collect();
            assert_eq!(readable, listed, "{}", case.name);
        }
        checked += 1;
    }
    assert!(checked > 0);
}

/// The members a `decision.challenge` names its decision in are the ones its parameters'
/// schema lists, so a refused challenge is recorded under the operation its member names.
#[test]
fn the_challenge_members_are_the_schemas() {
    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let mut members: Vec<String> =
        schema["$defs"]["operations"]["decision.challenge"]["params"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|branch| branch["required"].as_array().unwrap().clone())
            .map(|member| member.as_str().unwrap().to_owned())
            .collect();
    members.sort();
    let mut named: Vec<String> = overcoil_runtime::problems::CHALLENGE_MEMBERS
        .iter()
        .map(|(member, _)| (*member).to_owned())
        .collect();
    // Remove once challenge refusals name the eligibility decision.
    const ELIGIBILITY_CHALLENGE: (&str, &str) = ("eligibility", "decision.eligibility");
    let (member, operation) = ELIGIBILITY_CHALLENGE;
    assert!(!named.iter().any(|name| name == member));
    assert!(members.iter().any(|name| name == member));
    assert!(schema["$defs"]["operations"].get(operation).is_some());
    assert!(
        overcoil_runtime::problems::CHALLENGE_MEMBERS
            .iter()
            .all(|(_, op)| *op != operation)
    );
    named.push(member.to_owned());
    let operations = schema["$defs"]["operations"].as_object().unwrap();
    // Remove these entries when the runtime can classify their refusals.
    const PENDING_OUTPUT_CHALLENGES: [&str; 2] = ["register_output_folder", "remove_output_folder"];
    for member in PENDING_OUTPUT_CHALLENGES {
        let decision = format!("decision.{member}");
        assert!(operations.contains_key(&decision));
        assert!(members.iter().any(|name| name == member));
        assert!(
            overcoil_runtime::problems::CHALLENGE_MEMBERS
                .iter()
                .all(|(name, operation)| *name != member && *operation != decision)
        );
        named.push(member.to_owned());
    }
    named.sort();
    assert_eq!(named, members);
    for (_, operation) in overcoil_runtime::problems::CHALLENGE_MEMBERS {
        assert!(operations.contains_key(operation), "{operation}");
    }
}

/// A refusal on the approval endpoint is recorded before it is answered, with the operation, the
/// stage and the command it names and nothing of its parameters: a refused decision about a
/// command, a refused challenge, and a refused secret whose value appears nowhere. A Touch ID
/// mishap and a preference write record nothing. The same decision made later resolves its
/// refusal as `decided`.
#[tokio::test]
async fn the_approval_endpoint_records_its_refusals_and_resolves_them() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(&mut store, "base.md", &bytes, Policy::Confirm, None);
    }
    let running = start_at(&temp, NOW_MS + 60_000).await;
    let mut app = app_client(&running).await;
    let unknown = "00000000-0000-4000-8000-000000000000";
    let value = "fake-secret-value-0003";
    let refusals = [
        (
            "decision.disable_command",
            json!({"command_id": BASE_ID, "disabled": true, "presence": null, "extra": 1}),
        ),
        (
            "decision.challenge",
            json!({"disable_command": {"command_id": unknown, "disabled": false}}),
        ),
        (
            "decision.secret_set",
            json!({"slot": "NOT A SLOT", "value": value, "presence": null}),
        ),
        // Enabling needs Touch ID, and a missing assertion is retried on the spot.
        (
            "decision.disable_command",
            json!({"command_id": BASE_ID, "disabled": false, "presence": null}),
        ),
        (
            "settings.set",
            json!({"member": "appearance", "value": "sideways"}),
        ),
    ];
    let mut codes = Vec::new();
    for (op, params) in refusals {
        let refused = app.call(op, params, None).await;
        let error = refused.error.as_ref().expect("a refusal");
        codes.push((op, error.code.clone(), error.details.get("reason").cloned()));
    }
    assert_eq!(codes[3].1, "presence_required", "{codes:?}");
    assert_eq!(codes[3].2, Some(json!("missing")), "{codes:?}");
    let items = listed(&mut app, json!({"state": "all"})).await;
    let mut summary: Vec<(Value, Value, Value)> = items
        .iter()
        .map(|item| {
            (
                item["decision"].clone(),
                item["command"]["id"].clone(),
                item["code"].clone(),
            )
        })
        .collect();
    // The clock is held, so all three were recorded at one instant and list in ID order.
    summary.sort_by_key(|entry| entry.0.to_string());
    assert_eq!(
        summary,
        [
            (
                json!({"operation": "decision.disable_command", "stage": "challenge"}),
                Value::Null,
                json!(codes[1].1),
            ),
            (
                json!({"operation": "decision.disable_command", "stage": "decision"}),
                json!(BASE_ID),
                json!(codes[0].1),
            ),
            (
                json!({"operation": "decision.secret_set", "stage": "decision"}),
                Value::Null,
                json!(codes[2].1),
            ),
        ],
        "{items:?}"
    );
    assert!(!stored(&temp).contains(value));
    assert!(!serde_json::to_string(&items).unwrap().contains(value));
    // The decision made after its refusal resolves it.
    let made = app
        .call(
            "decision.disable_command",
            json!({"command_id": BASE_ID, "disabled": true, "presence": null}),
            None,
        )
        .await;
    assert!(made.ok, "{:?}", made.error);
    let open = listed(&mut app, json!({"kinds": ["decision_refused"]})).await;
    assert_eq!(open.len(), 2, "{open:?}");
    let resolved = listed(&mut app, json!({"state": "resolved"})).await;
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0]["resolved_by"], "decided");
    let shown = ok(app
        .call(
            "problem.show",
            json!({"problem_id": resolved[0]["problem_id"]}),
            None,
        )
        .await);
    assert_eq!(shown["problem"], resolved[0]);
    running.stop().await;
}

/// An agent reads the problems of the runs it requested and the refused decisions about the
/// commands it sees; a refusal that names no command is one it may not read, which
/// `problem.show` reports as not found, and a page and its cursor list the rest in order.
#[tokio::test]
async fn an_agent_reads_only_what_it_may() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let credential = {
        let mut store = store(&temp);
        let credential = support::enroll_agent_host(&mut store, false);
        // A run another principal requested, refused.
        request(
            &mut store,
            RUN,
            BASE_ID,
            NOW_MS,
            RequestDecision::Rejected {
                error_json: error_json("not_approved", &json!({"reason": "never_approved"})),
            },
        );
        for (index, command_id) in [Some(BASE_ID), None, Some(BASE_ID)].into_iter().enumerate() {
            store
                .record_refused_decision(&RefusedDecision {
                    problem_id: format!("prb_01j8x3n1b3c5d7e9f1g3h5j7k{index}"),
                    recorded_at: NOW_MS + 10 + i64::try_from(index).unwrap(),
                    operation: "decision.admit".to_owned(),
                    stage: "decision".to_owned(),
                    command_id: command_id.map(str::to_owned),
                    error_json: error_json("approval_differs", &json!({})),
                })
                .unwrap();
        }
        credential
    };
    let running = start_at(&temp, NOW_MS + 60_000).await;
    let mut agent = Client::connect(&running.protocol_socket()).await;
    assert!(agent.authenticate(&credential).await.ok);
    let first = ok(agent
        .call("problem.list", json!({"page": {"limit": 1}}), None)
        .await);
    let ids = |items: &Value| -> Vec<String> {
        items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["problem_id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&first["items"]), ["prb_01j8x3n1b3c5d7e9f1g3h5j7k2"]);
    let second = ok(agent
        .call(
            "problem.list",
            json!({"page": {"limit": 1, "cursor": first["next_cursor"]}}),
            None,
        )
        .await);
    assert_eq!(ids(&second["items"]), ["prb_01j8x3n1b3c5d7e9f1g3h5j7k0"]);
    assert_eq!(second["next_cursor"], Value::Null);
    let hidden = agent
        .call(
            "problem.show",
            json!({"problem_id": "prb_01j8x3n1b3c5d7e9f1g3h5j7k1"}),
            None,
        )
        .await;
    let error = hidden.error.unwrap();
    assert_eq!(
        (error.code.as_str(), error.details.get("resource")),
        ("not_found", Some(&json!("problem")))
    );
    // The run another principal requested is the app's to read.
    let mut app = app_client(&running).await;
    assert_eq!(
        listed(&mut app, json!({"kinds": ["run_rejected"]}))
            .await
            .len(),
        1
    );
    running.stop().await;
}

/// The retention job deletes a problem `problems.keep_days` days after it was recorded, the
/// settings file's value as the runtime reads it at its start, and 30 days without one.
#[tokio::test]
async fn retention_keeps_problems_as_long_as_the_settings_file_says() {
    let day = 86_400_000;
    for (settings, kept) in [(None, 1), (Some("problems:\n  keep_days: 10\n"), 0)] {
        let temp = Temp::new();
        if let Some(settings) = settings {
            temp.write_settings(settings);
        }
        {
            let mut store = store(&temp);
            let now = NOW_MS + 60_000;
            for (index, age) in [20, 40].into_iter().enumerate() {
                store
                    .record_refused_decision(&RefusedDecision {
                        problem_id: format!("prb_01j8x3n1b3c5d7e9f1g3h5j7k{index}"),
                        recorded_at: now - age * day,
                        operation: "decision.retention".to_owned(),
                        stage: "decision".to_owned(),
                        command_id: None,
                        error_json: error_json("approval_differs", &json!({})),
                    })
                    .unwrap();
            }
        }
        let running = start_at(&temp, NOW_MS + 60_000).await;
        let mut app = app_client(&running).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while listed(&mut app, json!({"state": "all"})).await.len() != kept {
            assert!(std::time::Instant::now() < deadline, "{settings:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        running.stop().await;
    }
}
