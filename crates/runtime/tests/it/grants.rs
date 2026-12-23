//! Reading scheduled runs through a capability granted apart (`spec/protocol/principals.md`,
//! `spec/policy/decisions.md`, capabilities granted apart):
//!
//! - every case of `spec/protocol/fixtures/observation.json` through the observation rules the
//!   run operations apply (`overcoil_runtime::observation`);
//! - every case of `spec/policy/fixtures/capability-grants.json` through the checks the two
//!   decisions run (`overcoil_runtime::grants::check`), against a chain built from the manifest's
//!   principals and the case's earlier records;
//! - over the real sockets, an MCP agent granted `runs.observe_scheduled` with presence reading a
//!   scheduled run's record, result, state changes and history entry in a session opened before
//!   the grant, refused its output, files and cancellation, losing its watch with `access_lost`
//!   and its reads at once when the person withdraws the grant, and reading again once it is
//!   granted again.

#![cfg(debug_assertions)]

use crate::support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::capabilities;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind, EnrollmentProgress, OperationName};
use overcoil_runtime::base64;
use overcoil_runtime::chain::ChainView;
use overcoil_runtime::grants::{self, Decision};
use overcoil_runtime::observation;
use overcoil_runtime::serve::start;
use overcoil_store::chain::ChainRecord;
use overcoil_store::enrollments::EnrollmentRow;
use overcoil_store::invocation::Scope;
use overcoil_store::keys::KeyItem;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    CapabilityGrant, ClientEnrollment, Payload, Policy, Revocation, RevocationSubject,
};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp, answering, outlasting, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7mc";
    pub const AGENT_KEY: [u8; 32] = [9; 32];
    pub const AGENT_ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7mc";

    /// A capability from its wire name.
    pub fn capability(name: &Value) -> Capability {
        serde_json::from_value(name.clone()).unwrap()
    }

    pub fn capabilities(names: &Value) -> Vec<Capability> {
        names.as_array().unwrap().iter().map(capability).collect()
    }

    pub fn record(seq: u64, payload: Payload) -> ChainRecord {
        ChainRecord {
            chain_id: 1,
            seq,
            recorded_at: "2026-03-02T09:04:00Z".to_owned(),
            payload,
        }
    }

    pub fn revocation(
        subject: RevocationSubject,
        principal_id: &str,
        capability: Option<Capability>,
    ) -> Payload {
        Payload::Revocation(Revocation {
            capability,
            command_id: None,
            generation: None,
            output_folder_id: None,
            principal_id: Some(principal_id.to_owned()),
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject,
        })
    }

    /// The chain and enrollment requests the manifest's principals stand on: an enrollment
    /// record for each enrolled or revoked one, with the set it names or its kind's proposed
    /// set, a revocation for a revoked one, and a request for a pending or rejected one. The app
    /// and an unknown principal have neither.
    pub fn principals(
        manifest: &Manifest,
    ) -> (
        BTreeMap<String, String>,
        Vec<ChainRecord>,
        BTreeMap<String, EnrollmentRow>,
    ) {
        let mut ids = BTreeMap::new();
        let mut records = Vec::new();
        let mut requests = BTreeMap::new();
        let listed = manifest.document["principals"].as_object().unwrap();
        for (index, (name, principal)) in listed.iter().enumerate() {
            let state = principal["state"].as_str().unwrap();
            let id = if state == "app" {
                // The app principal's fixed ID, which no enrollment names.
                "prn_00000000000000000000000000".to_owned()
            } else {
                format!("prn_01j8x3n1b3c5d7e9f1g3h5j{index:03}")
            };
            ids.insert(name.clone(), id.clone());
            let kind: ClientKind = serde_json::from_value(principal["kind"].clone()).unwrap();
            match state {
                "enrolled" | "revoked" => {
                    let set = principal
                        .get("capabilities")
                        .map_or_else(|| capabilities::proposed(kind).unwrap(), capabilities);
                    let seq = records.len() as u64 + 1;
                    records.push(record(
                        seq,
                        Payload::ClientEnrollment(ClientEnrollment {
                            capabilities: set,
                            client_kind: kind,
                            enrollment_id: format!("enr_{index:026}"),
                            name: name.clone(),
                            principal_id: id.clone(),
                            writable_roots: Vec::new(),
                        }),
                    ));
                    if state == "revoked" {
                        records.push(record(
                            seq + 1,
                            revocation(RevocationSubject::ClientEnrollment, &id, None),
                        ));
                    }
                }
                "pending" | "rejected" => {
                    requests.insert(
                        name.clone(),
                        EnrollmentRow {
                            enrollment_id: format!("enr_{index:026}"),
                            principal_id: id.clone(),
                            pairing_code: "K7F3-QX9M".to_owned(),
                            proposed_json: "{}".to_owned(),
                            state: if state == "pending" {
                                EnrollmentProgress::AwaitingPerson
                            } else {
                                EnrollmentProgress::Rejected
                            },
                            begun_at: NOW_MS,
                            expires_at: NOW_MS + 600_000,
                            decided_at: None,
                            note: None,
                        },
                    );
                }
                _ => {}
            }
        }
        (ids, records, requests)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refused(response: &Response) -> (&str, &Map<String, Value>) {
        let error = response.error.as_ref().expect("a refusal");
        (error.code.as_str(), &error.details)
    }

    /// The routine: prints a line, waits until `release` exists, then reports its task complete,
    /// [`outlasting`] any test.
    pub fn routine(release: &std::path::Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            "printf 'read 3 messages\\n'; while [ ! -e \"$0\" ]; do /bin/sleep 0.05; done; \
             printf '{\"overcoil_result\":1,\"status\":\"complete\",\"summary\":\"Triaged 3\"}' \
             > \"$OC_RESULT\"",
            release.to_string_lossy(),
        ]))
        .unwrap();
        outlasting(variant("4101", "routine", &argv))
    }

    /// A root holding the routine and a command that prints a word, both approved to run
    /// without asking, and an MCP agent enrolled with its kind's proposed set.
    pub fn world(release: &std::path::Path) -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes) in [
            ("routine", routine(release)),
            (
                "printer",
                variant(
                    "4102",
                    "printer",
                    "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
                ),
            ),
        ] {
            temp.write_command(name, &bytes);
            temp.admit(
                &mut store,
                &format!("{name}.md"),
                &bytes,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
        enroll_agent(&mut store);
        temp
    }

    fn enroll_agent(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "claude-code".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Claude Code".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: AGENT_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: capabilities::proposed(ClientKind::Mcp).unwrap(),
                    client_kind: ClientKind::Mcp,
                    enrollment_id: AGENT_ENROLLMENT.to_owned(),
                    name: "claude-code".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    pub fn agent_credential() -> overcoil_protocol::credential::Credential {
        overcoil_protocol::credential::Credential {
            overcoil_credential: 1,
            principal_id: AGENT.to_owned(),
            name: "claude-code".to_owned(),
            key: base64::encode_url(&AGENT_KEY),
            enrollment_id: AGENT_ENROLLMENT.to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        }
    }

    pub async fn agent(running: &overcoil_runtime::serve::Running) -> Client {
        let mut agent = Client::connect(&running.protocol_socket()).await;
        ok(agent.authenticate(&agent_credential()).await);
        agent
    }

    pub fn decision() -> Value {
        json!({"principal_id": AGENT, "capability": "runs.observe_scheduled"})
    }

    /// Grants the agent `runs.observe_scheduled` as the app does: a challenge, the person's
    /// assertion, the decision.
    pub async fn grant(app: &mut Client) -> Map<String, Value> {
        let issued = ok(app
            .call(
                "decision.challenge",
                json!({"grant_capability": decision()}),
                None,
            )
            .await);
        assert_eq!(
            issued["payload"],
            json!({"kind": "capability_grant", "capability": "runs.observe_scheduled",
                   "principal_id": AGENT})
        );
        ok(app
            .call(
                "decision.grant_capability",
                json!({"decision": decision(), "presence": answering(&issued["challenge"])}),
                None,
            )
            .await)
    }

    pub async fn withdraw(app: &mut Client) -> Response {
        app.call("decision.withdraw_capability", decision(), None)
            .await
    }

    /// Re-attributes a run to a proposed schedule, as the scheduler would have recorded it, with
    /// its occurrence: the run is a real one the app requested, so its output and process are
    /// the executor's own, and only who asked for it changes. Written beside the running
    /// runtime, which reads the row again for every request.
    pub fn as_scheduled(temp: &Temp, run_id: &str, schedule_id: &str) {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn.execute(
            "UPDATE runs SET requested_by = 'schedule', principal_id = NULL, request_id = NULL,
                schedule_id = ?2
             WHERE run_id = ?1",
            rusqlite::params![run_id, schedule_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES (?1, 1, ?2, 'dispatched', NULL, ?3, ?2)",
            rusqlite::params![schedule_id, NOW_MS + 30_000, run_id],
        )
        .unwrap();
    }

    /// The kinds and run IDs `history.list` lists to a client.
    pub async fn history(client: &mut Client) -> Vec<(String, Value)> {
        ok(client.call("history.list", json!({}), None).await)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["kind"].as_str().unwrap().to_owned(),
                    entry["run_id"].clone(),
                )
            })
            .collect()
    }

    /// The run `command.list` names as a command's last for a client.
    pub async fn last_run(client: &mut Client, name: &str) -> Value {
        let listed = ok(client.call("command.list", json!({}), None).await);
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()["last_run"]
            .get("run_id")
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// The agent's `client.list` entry, as the app reads it.
    pub async fn listed_agent(app: &mut Client, state: &str) -> Value {
        let listed = ok(app
            .call("client.list", json!({"states": [state]}), None)
            .await);
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["principal_id"] == AGENT)
            .unwrap()
            .clone()
    }

    pub fn holds_grant(entry: &Value) -> bool {
        entry["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runs.observe_scheduled"))
    }

    /// The routine's scheduled run, still running, and the app's printer run: a schedule proposed
    /// before schedules moved into the files, which the person never turns on, and a run of the routine recorded as
    /// that schedule's, with a line of output captured. Returns the run's, the schedule's and
    /// the other run's IDs.
    pub async fn scheduled_run(
        temp: &Temp,
        app: &mut Client,
        calls: &mut Client,
    ) -> (String, String, String) {
        // Proposed before schedules moved into the files, which the store alone writes now.
        let routine = ok(calls
            .call("command.show", json!({"command": "routine"}), None)
            .await)["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let schedule_id = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned();
        let principal_id = temp.credential().principal_id;
        temp.open_store()
            .propose_schedule(
                &overcoil_store::runs::Request {
                    principal_id: principal_id.clone(),
                    request_id: "grants-propose".to_owned(),
                    op: "schedule.propose".to_owned(),
                    params_digest: "0".repeat(64),
                    submitted_at: 0,
                },
                &overcoil_store::schedules::NewSchedule {
                    schedule_id: schedule_id.clone(),
                    command_id: routine,
                    definition: serde_json::from_value(json!({
                        "overcoil_schedule": 1,
                        "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"},
                        "inputs": {"word": "hello"},
                        "missed": {"policy": "skip"},
                    }))
                    .unwrap(),
                    proposed_by: principal_id,
                    created_at: 0,
                },
                "{}",
            )
            .unwrap();
        let run_id = ok(app
            .call(
                "run.request",
                json!({"command": "routine", "inputs": {"word": "hello"}, "expected_schema_digest": null}),
                Some("grants-routine"),
            )
            .await)["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        for _ in 0..200 {
            let output = ok(app
                .call("run.output", json!({"run_id": run_id}), None)
                .await);
            if !output["chunks"].as_array().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        as_scheduled(temp, &run_id, &schedule_id);
        let other = ok(app
            .call(
                "run.request",
                json!({"command": "printer", "inputs": {"word": "mine"}, "expected_schema_digest": null}),
                Some("grants-other"),
            )
            .await)["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        app.wait_for_run(&other).await;
        (run_id, schedule_id, other)
    }

    /// A directory of its own for the release file, outside the command root.
    pub fn tempfile_dir() -> std::path::PathBuf {
        static COUNTER: AtomicI64 = AtomicI64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ocg{}-{}",
            std::process::id() % 100_000,
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Reads a watching session's frames until its subscription ends, returning the events'
    /// names and the reason it ended with. A subscription that never ends fails the test
    /// instead of hanging it.
    pub async fn until_ended(client: &mut Client) -> (Vec<String>, Value) {
        let mut events = Vec::new();
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(60), client.next_object())
                .await
                .expect("the subscription to end")
                .expect("an event");
            let event = frame["event"].as_str().unwrap().to_owned();
            if event == "subscription.ended" {
                return (events, frame["data"]["reason"].clone());
            }
            events.push(event);
        }
    }
}

use helpers::*;

/// Every case of `observation.json`: how the principal reaches the case's run, whether the
/// operation serves it or which capability its refusal names, whether a watch sends output, and
/// what `history.list` lists.
#[test]
fn observation_cases_follow_the_rules() {
    let manifest = Manifest::load("protocol", "observation").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no json")?;
        let expected = case.expected().ok_or("no expected")?;
        let held = capabilities(&input["capabilities"]);
        let kinds = |kind: &str| (kind == "own", kind == "scheduled");
        let op = input["operation"].as_str().ok_or("no operation")?;
        if op == "history.list" {
            let listed = observation::listed(&held);
            let mut found: Vec<String> = input["runs"]
                .as_array()
                .ok_or("no runs")?
                .iter()
                .filter_map(Value::as_str)
                .filter(|kind| {
                    let (own, scheduled) = kinds(kind);
                    listed.includes(own, scheduled)
                })
                .map(str::to_owned)
                .collect();
            if input["occurrences"] == true && observation::lists_occurrences(&held) {
                found.push("schedule_occurrence".to_owned());
            }
            return (json!(found) == expected["listed"])
                .then_some(())
                .ok_or(format!("listed {found:?}"));
        }
        let (own, scheduled) = kinds(input["run"].as_str().ok_or("no run")?);
        let op: OperationName = serde_json::from_value(json!(op)).map_err(|e| e.to_string())?;
        let verdict: Result<Option<bool>, (&str, Option<Capability>)> =
            match observation::reach(&held, own, scheduled) {
                None => Err(("run_not_found", None)),
                Some(_) if op == OperationName::RunCancel => observation::cancels(&held, own)
                    .map(|()| None)
                    .map_err(|capability| ("capability_denied", Some(capability))),
                Some(reach) => observation::serves(op, reach)
                    .map(|()| {
                        (op == OperationName::RunWatch).then(|| {
                            observation::sends_output(
                                input["include_output"].as_bool().unwrap_or(true),
                                reach,
                            )
                        })
                    })
                    .map_err(|capability| ("capability_denied", Some(capability))),
            };
        let actual = match verdict {
            Ok(output_events) => json!({
                "served": true, "code": null, "capability": null, "output_events": output_events
            }),
            Err((code, capability)) => json!({
                "served": false, "code": code, "capability": capability, "output_events": null
            }),
        };
        (&actual == expected)
            .then_some(())
            .ok_or(format!("got {actual}"))
    })
    .unwrap();
}

/// Every case of `capability-grants.json`: the decision's checks in order against the chain the
/// manifest's principals and the case's earlier records make, giving the refusal's code, field
/// and resource, or the payload kind appended.
#[test]
fn capability_grant_cases_follow_the_checks() {
    let manifest = Manifest::load("policy", "capability-grants").unwrap();
    let (ids, base, requests) = principals(&manifest);
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no json")?;
        let expected = case.expected().ok_or("no expected")?;
        let decision = match input["operation"].as_str() {
            Some("decision.grant_capability") => Decision::Grant,
            Some("decision.withdraw_capability") => Decision::Withdraw,
            other => return Err(format!("{other:?} isn't a grant or a withdrawal")),
        };
        let name = input["principal"].as_str().ok_or("no principal")?;
        let principal_id = ids
            .get(name)
            .cloned()
            .unwrap_or_else(|| "prn_01j8x3n1b3c5d7e9f1g3h5j999".to_owned());
        let held = capability(&input["capability"]);
        let mut records = base.clone();
        for earlier in input["records"].as_array().ok_or("no records")? {
            let seq = records.len() as u64 + 1;
            let payload = match earlier.as_str() {
                Some("capability_grant") => Payload::CapabilityGrant(CapabilityGrant {
                    capability: held,
                    principal_id: principal_id.clone(),
                }),
                Some("revocation") => revocation(
                    RevocationSubject::CapabilityGrant,
                    &principal_id,
                    Some(held),
                ),
                other => return Err(format!("{other:?} isn't an earlier record")),
            };
            records.push(record(seq, payload));
        }
        let actual =
            match grants::check(decision, &records, requests.get(name), &principal_id, held) {
                Ok(payload) => json!({
                    "code": null, "field": null, "resource": null,
                    "appends": payload.kind().as_str()
                }),
                Err(error) => json!({
                    "code": error.code,
                    "field": error.field,
                    "resource": error.details.get("resource"),
                    "appends": null
                }),
            };
        (&actual == expected)
            .then_some(())
            .ok_or(format!("got {actual}"))
    })
    .unwrap();
}

#[tokio::test]
async fn a_granted_agent_reads_what_a_scheduled_run_reported_until_the_grant_is_withdrawn() {
    let scratch = tempfile_dir();
    let release = scratch.join("release");
    let temp = world(&release);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS + 60_000)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    // Opened before anything is granted, and kept open throughout.
    let mut calls = agent(&running).await;

    let (run_id, schedule_id, other) = scheduled_run(&temp, &mut app, &mut calls).await;

    // Without the grant the scheduled run is as unknown as any other run, and nothing scheduled
    // is listed.
    let status = calls
        .call("run.status", json!({"run_id": run_id}), None)
        .await;
    assert_eq!(refused(&status).0, "run_not_found");
    assert!(history(&mut calls).await.is_empty());
    assert_eq!(last_run(&mut calls, "routine").await, Value::Null);

    // Granting needs the person's presence.
    let bare = app
        .call(
            "decision.grant_capability",
            json!({"decision": decision(), "presence": null}),
            None,
        )
        .await;
    let (code, details) = refused(&bare);
    assert_eq!(
        (code, &details["reason"]),
        ("presence_required", &json!("missing"))
    );
    let granted = grant(&mut app).await;
    assert!(
        granted["principal"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runs.observe_scheduled"))
    );
    let again = app
        .call(
            "decision.challenge",
            json!({"grant_capability": decision()}),
            None,
        )
        .await;
    assert_eq!(refused(&again).0, "already_exists");
    let entry = listed_agent(&mut app, "enrolled").await;
    assert_eq!(
        entry["capability_grants"],
        json!([{"capability": "runs.observe_scheduled", "recorded_at": granted["recorded_at"]}])
    );
    assert!(holds_grant(&entry));

    // The session opened before the grant reads the scheduled run's record and history at once,
    // and nothing else it couldn't read before.
    let run = ok(calls
        .call("run.status", json!({"run_id": run_id}), None)
        .await);
    assert_eq!(run["run"]["requested_by"]["kind"], "schedule");
    assert_eq!(
        run["run"]["requested_by"]["schedule_id"],
        json!(schedule_id)
    );
    let listed = history(&mut calls).await;
    assert!(
        listed.contains(&("run".to_owned(), json!(run_id))),
        "{listed:?}"
    );
    assert!(
        listed.iter().any(|(kind, _)| kind == "schedule_occurrence"),
        "{listed:?}"
    );
    assert!(!listed.iter().any(|(_, id)| id == &json!(other)));
    // A command's last run follows the same listing.
    assert_eq!(last_run(&mut calls, "routine").await, json!(run_id));
    assert_eq!(last_run(&mut calls, "printer").await, Value::Null);
    let others = calls
        .call("run.status", json!({"run_id": other}), None)
        .await;
    assert_eq!(refused(&others).0, "run_not_found");
    for (op, params, needed) in [
        ("run.output", json!({"run_id": run_id}), "runs.observe_all"),
        (
            "artifact.list",
            json!({"run_id": run_id}),
            "runs.observe_all",
        ),
        (
            "artifact.read",
            json!({"run_id": run_id, "name": "report.md"}),
            "runs.observe_all",
        ),
        ("run.cancel", json!({"run_id": run_id}), "runs.cancel_all"),
    ] {
        let denied = calls.call(op, params, None).await;
        let (code, details) = refused(&denied);
        assert_eq!(code, "capability_denied", "{op}");
        assert_eq!(details["capability"], needed, "{op}");
    }
    // A session authenticated now reports the grant in its standing.
    let mut fresh = Client::connect(&running.protocol_socket()).await;
    let standing = ok(fresh.authenticate(&agent_credential()).await);
    assert!(
        standing["principal"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runs.observe_scheduled"))
    );

    // A watch asked for output gets none, and ends with access_lost when the person withdraws
    // the grant, with no Touch ID; the open session stays open and reads without it at once.
    let mut watching = agent(&running).await;
    ok(watching
        .call(
            "run.watch",
            json!({"run_id": run_id, "include_output": true}),
            None,
        )
        .await);
    let withdrawn = ok(withdraw(&mut app).await);
    assert!(
        !withdrawn["principal"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runs.observe_scheduled"))
    );
    let (events, reason) = until_ended(&mut watching).await;
    assert!(!events.contains(&"run.output".to_owned()), "{events:?}");
    assert_eq!(reason, "access_lost");
    let status = calls
        .call("run.status", json!({"run_id": run_id}), None)
        .await;
    assert_eq!(refused(&status).0, "run_not_found");
    assert!(history(&mut calls).await.is_empty());
    assert_eq!(last_run(&mut calls, "routine").await, Value::Null);
    let twice = withdraw(&mut app).await;
    let (code, details) = refused(&twice);
    assert_eq!(
        (code, &details["resource"]),
        ("not_found", &json!("capability_grant"))
    );

    // Granted again, a watch follows the run to its end without its output, and the result the
    // routine reported is read whole.
    grant(&mut app).await;
    ok(watching
        .call(
            "run.watch",
            json!({"run_id": run_id, "include_output": true}),
            None,
        )
        .await);
    std::fs::write(&release, b"").unwrap();
    let (events, reason) = until_ended(&mut watching).await;
    assert!(!events.contains(&"run.output".to_owned()), "{events:?}");
    assert!(events.contains(&"run.ended".to_owned()), "{events:?}");
    assert_eq!(reason, "completed");
    let result = ok(calls
        .call("result.get", json!({"run_id": run_id}), None)
        .await);
    assert_eq!(result["task_outcome"]["status"], "complete", "{result:?}");

    // Revoking the client ends its grant with it: the list shows it revoked, holding no grant.
    ok(app
        .call(
            "decision.revoke_client",
            json!({"principal_id": AGENT}),
            None,
        )
        .await);
    let entry = listed_agent(&mut app, "revoked").await;
    assert_eq!(entry["capability_grants"], json!([]));
    assert!(!holds_grant(&entry), "{entry}");

    clock.0.fetch_add(1, Ordering::SeqCst);
    running.stop().await;
    let _ = std::fs::remove_dir_all(&scratch);
}

/// No grant verifies in lockdown and a re-trust carries none: a watch that reads its run only
/// through the grant ends with `access_lost` once the runtime observes the lockdown, and after
/// the person re-trusts the store the client reads the scheduled run no more, while its
/// enrollment holds again.
#[tokio::test]
async fn a_lockdown_ends_a_watch_through_the_grant_and_a_retrust_leaves_the_grant_behind() {
    let scratch = tempfile_dir();
    let release = scratch.join("release");
    let temp = world(&release);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS + 60_000)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let mut calls = agent(&running).await;
    let (run_id, _, _) = scheduled_run(&temp, &mut app, &mut calls).await;
    grant(&mut app).await;
    let mut watching = agent(&running).await;
    ok(watching
        .call("run.watch", json!({"run_id": run_id}), None)
        .await);

    // The key goes; the next run requested verifies the chain and observes the lockdown.
    temp.keys.remove(KeyItem::Key);
    let locked = app
        .call(
            "run.request",
            json!({"command": "printer", "inputs": {"word": "locked"}, "expected_schema_digest": null}),
            Some("grants-locked"),
        )
        .await;
    assert_eq!(refused(&locked).0, "integrity_lockdown");
    let (_, reason) = until_ended(&mut watching).await;
    assert_eq!(reason, "access_lost");

    // The person re-trusts the store: the enrollment holds again, the grant doesn't.
    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"recover": {"resolution": "retrust"}}),
            None,
        )
        .await);
    ok(app
        .call(
            "decision.recover",
            json!({"decision": {"resolution": "retrust"},
                   "presence": answering(&issued["challenge"])}),
            None,
        )
        .await);
    let entry = listed_agent(&mut app, "enrolled").await;
    assert_eq!(entry["capability_grants"], json!([]));
    assert!(!holds_grant(&entry), "{entry}");
    for client in [&mut calls, &mut watching] {
        let status = client
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        assert_eq!(refused(&status).0, "run_not_found");
        let watched = client
            .call("run.watch", json!({"run_id": run_id}), None)
            .await;
        assert_eq!(refused(&watched).0, "run_not_found");
    }

    std::fs::write(&release, b"").unwrap();
    app.wait_for_run(&run_id).await;
    clock.0.fetch_add(1, Ordering::SeqCst);
    running.stop().await;
    let _ = std::fs::remove_dir_all(&scratch);
}

/// The chain grants only what the registry grants apart, to an enrollment that qualifies: a
/// record naming another capability, or naming one for a client whose kind or set doesn't
/// qualify, grants nothing, and a principal no longer enrolled holds nothing granted apart.
#[test]
fn the_chain_grants_only_what_the_registry_grants_apart_to_a_qualifying_enrollment() {
    let mcp = "prn_01j8x3n1b3c5d7e9f1g3h5j001";
    let narrow = "prn_01j8x3n1b3c5d7e9f1g3h5j002";
    let cli = "prn_01j8x3n1b3c5d7e9f1g3h5j003";
    let enrollment = |principal_id: &str, kind: ClientKind, set: Vec<Capability>| {
        Payload::ClientEnrollment(ClientEnrollment {
            capabilities: set,
            client_kind: kind,
            enrollment_id: format!("enr_{}", &principal_id[4..]),
            name: principal_id.to_owned(),
            principal_id: principal_id.to_owned(),
            writable_roots: Vec::new(),
        })
    };
    let granting = |principal_id: &str, capability: Capability| {
        Payload::CapabilityGrant(CapabilityGrant {
            capability,
            principal_id: principal_id.to_owned(),
        })
    };
    let proposed = capabilities::proposed(ClientKind::Mcp).unwrap();
    let records: Vec<ChainRecord> = [
        enrollment(mcp, ClientKind::Mcp, proposed.clone()),
        enrollment(narrow, ClientKind::Mcp, vec![Capability::CatalogueRead]),
        enrollment(
            cli,
            ClientKind::Cli,
            capabilities::proposed(ClientKind::Cli).unwrap(),
        ),
        granting(mcp, Capability::RunsObserveAll),
        granting(mcp, Capability::RunsCancelAll),
        granting(narrow, Capability::RunsObserveScheduled),
        granting(cli, Capability::RunsWithoutApproval),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, payload)| record(index as u64 + 1, payload))
    .collect();
    let chain = ChainView::new(&records);
    for principal_id in [mcp, narrow, cli] {
        assert!(
            chain.grants_in_force(principal_id).is_empty(),
            "{principal_id}"
        );
    }
    assert_eq!(chain.capabilities_in_force(mcp), Some(proposed.clone()));
    assert_eq!(
        chain.capabilities_in_force(narrow),
        Some(vec![Capability::CatalogueRead])
    );

    // A grant the registry lists, to a qualifying enrollment, is in force; once the client is
    // revoked, nothing is, and the session's set loses every capability granted apart.
    let mut granted = records.clone();
    granted.push(record(8, granting(mcp, Capability::RunsObserveScheduled)));
    let chain = ChainView::new(&granted);
    assert_eq!(
        chain
            .grants_in_force(mcp)
            .iter()
            .map(|grant| grant.payload.capability)
            .collect::<Vec<_>>(),
        [Capability::RunsObserveScheduled]
    );
    let mut held = proposed.clone();
    held.push(Capability::RunsObserveScheduled);
    assert_eq!(chain.capabilities_in_force(mcp), Some(held.clone()));
    granted.push(record(
        9,
        revocation(RevocationSubject::ClientEnrollment, mcp, None),
    ));
    let chain = ChainView::new(&granted);
    assert!(chain.grants_in_force(mcp).is_empty());
    assert_eq!(chain.capabilities_in_force(mcp), None);
    assert_eq!(
        grants::standing(chain.capabilities_in_force(mcp), held.clone()),
        proposed
    );
    assert_eq!(grants::standing(Some(held.clone()), proposed.clone()), held);
}
