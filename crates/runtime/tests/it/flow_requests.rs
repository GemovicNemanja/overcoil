//! A flow requested, read and stopped by a client over the protocol endpoint
//! (`spec/protocol/operations.md`: `run.request` of a flow, `run.steps`, `run.cancel` with
//! `step`, and whose run it is): a reference by ID, path or name names the flow, whose request is
//! recorded and decided by the flow's own gates; its step rows follow the block's order; a step's
//! runs in flight are cancelled by naming the step; and a flow's runs are read and stopped as
//! their origin, the flow's run the principal requested.

#![cfg(debug_assertions)]

use crate::support;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_protocol::capabilities;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind, RunStepsResult};
use overcoil_runtime::base64;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, CapabilityGrant, ChildPin, ClientEnrollment, FlowAdmission, Payload, Policy,
    StepGrant, UnattendedVerdict,
};
use overcoil_store::runs::{PrincipalRow, RunChange};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_runtime::clock::Waiter;
use support::{
    BOUND, Client, FakeClock, GateWaiter, NOW_MS, OUTLASTING_SECONDS, Temp, outlasting, variant,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c1";
const UNAPPROVED: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c2";
const THIRD_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c3";
const SCHEDULED_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c4";

#[cfg(test)]
mod helpers {
    use super::*;

    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7mc";
    pub const AGENT_KEY: [u8; 32] = [9; 32];

    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// A flow with the ID `id`, named `name`, declaring the text parameter `word`, with the
    /// block's steps.
    pub fn flow(id: &str, name: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {OUTLASTING_SECONDS}\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// A version 2 work command with the ID `id`, named `name`, declaring the text parameter
    /// `word`.
    pub fn work(id: &str, name: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A work command\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 10\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A work command\n\nPrints its word.\n\n## Run\n\n\
             ```bash\nprintf '%s' \"$OC_WORD\"\n```\n"
        )
        .into_bytes()
    }

    /// A step calling the child `suffix` with `word` bound to the flow's own.
    pub fn step(name: &str, suffix: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{input: word}}}}\n",
            child_id(suffix)
        )
    }

    /// The child that prints the word it is given.
    pub fn say() -> Vec<u8> {
        variant(
            "0001",
            "say",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        )
    }

    /// A child that waits for a file beside the support directory that no test writes, so only
    /// a cancellation ends it, [`outlasting`] any test.
    pub fn held(temp: &Temp) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                temp.support.parent().unwrap().join("never").display()
            ),
        ]))
        .unwrap();
        outlasting(variant("0002", "held", &argv))
    }

    /// Writes a child and admits it under `allow_scoped` with `any_valid`, answering its pin.
    pub fn child(temp: &Temp, store: &mut Store, name: &str, bytes: &[u8]) -> ChildPin {
        temp.write_command(name, bytes);
        temp.admit(
            store,
            &format!("{name}.md"),
            bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        let command = overcoil_format::parse(bytes).command.unwrap();
        ChildPin {
            command_id: command.frontmatter.id.clone(),
            executable_digest: overcoil_format::executable_digest(&command),
            generation: 1,
        }
    }

    /// The grant of a step: `allow_scoped`, covering any valid `word`.
    pub fn grant(step: &str, suffix: &str) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: vec!["word".to_owned()],
                exact: BoundInputs::new(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    /// Writes a flow and admits it under `allow_scoped` with `any_valid`, with its pins and step
    /// grants, as the app's flow approval would, answering its pin as a sub-flow.
    pub fn approve_flow(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        mut pins: Vec<ChildPin>,
        step_grants: Vec<StepGrant>,
    ) -> ChildPin {
        temp.write_command(name, bytes);
        let Some(Document::V2(flow)) = parse_document(bytes).document else {
            panic!("{name}: {:?}", parse_document(bytes).diagnostics);
        };
        let document = Document::V2(flow.clone());
        pins.sort_by(|a, b| a.command_id.cmp(&b.command_id));
        pins.dedup();
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: flow.frontmatter.id.clone(),
                    executable_digest: document.executable_digest(),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation: 1,
                    policy: Policy::AllowScoped,
                    profiles: Vec::new(),
                    root: temp.root_id.clone(),
                    schema_digest: document.schema_digest(),
                    scope: Some(Scope::AnyValid),
                    secret_grants: Vec::new(),
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: format!("{name}.md"),
                    },
                    target: None,
                    examples: None,
                    flow: Some(Box::new(FlowAdmission {
                        children: pins,
                        effective_risk: Risk::Low,
                        step_grants,
                        unattended: UnattendedVerdict {
                            eligible: true,
                            reasons: Vec::new(),
                        },
                    })),
                }),
                NOW_MS,
            )
            .unwrap();
        ChildPin {
            command_id: flow.frontmatter.id.clone(),
            executable_digest: document.executable_digest(),
            generation: 1,
        }
    }

    /// Enrolls `principal_id` with `held`, as an MCP client or, for a set only a command-line
    /// client can hold, as one: the capabilities granted apart through a `capability_grant`
    /// record, as the app grants them, and the rest in its enrollment.
    pub fn enroll(store: &mut Store, principal_id: &str, key: [u8; 32], held: &[Capability]) {
        let holds = |kind: ClientKind| {
            let proposed = capabilities::proposed(kind).unwrap();
            held.iter().all(|capability| {
                proposed.contains(capability)
                    || capabilities::granted_apart(*capability)
                        .unwrap()
                        .is_some_and(|entry| entry.kinds.contains(&kind))
            })
        };
        let kind = if holds(ClientKind::Mcp) {
            ClientKind::Mcp
        } else {
            ClientKind::Cli
        };
        store
            .ensure_principal(&PrincipalRow {
                principal_id: principal_id.to_owned(),
                name: "claude-code".to_owned(),
                kind,
                display_name: "Claude Code".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key,
                created_at: NOW_MS,
            })
            .unwrap();
        let apart = |capability: &Capability| {
            matches!(capabilities::granted_apart(*capability), Ok(Some(_)))
        };
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: held.iter().filter(|c| !apart(c)).copied().collect(),
                    client_kind: kind,
                    enrollment_id: enrollment_of(principal_id),
                    name: "claude-code".to_owned(),
                    principal_id: principal_id.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
        for capability in held.iter().filter(|c| apart(c)) {
            store
                .append(
                    Payload::CapabilityGrant(CapabilityGrant {
                        capability: *capability,
                        principal_id: principal_id.to_owned(),
                    }),
                    NOW_MS,
                )
                .unwrap();
        }
    }

    fn enrollment_of(principal_id: &str) -> String {
        format!("enr_{}", &principal_id[4..])
    }

    /// Enrolls an MCP agent with the set its kind is proposed, which reads and cancels only the
    /// runs it requested.
    pub fn enroll_agent(store: &mut Store) {
        enroll(
            store,
            AGENT,
            AGENT_KEY,
            &capabilities::proposed(ClientKind::Mcp).unwrap(),
        );
    }

    /// A session of the client `principal_id`, authenticated.
    pub async fn session(running: &Running, principal_id: &str, key: [u8; 32]) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        let credential = overcoil_protocol::credential::Credential {
            overcoil_credential: 1,
            principal_id: principal_id.to_owned(),
            name: "claude-code".to_owned(),
            key: base64::encode_url(&key),
            enrollment_id: enrollment_of(principal_id),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        };
        assert!(client.authenticate(&credential).await.ok);
        client
    }

    pub async fn agent(running: &Running) -> Client {
        session(running, AGENT, AGENT_KEY).await
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// `run.request` of `command` with `word`.
    pub async fn request(
        client: &mut Client,
        command: &str,
        word: &str,
        request_id: &str,
    ) -> Response {
        client
            .call(
                "run.request",
                json!({"command": command, "inputs": {"word": word}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await
    }

    pub async fn steps(client: &mut Client, run_id: &str) -> RunStepsResult {
        let result = ok(client
            .call("run.steps", json!({"run_id": run_id}), None)
            .await);
        overcoil_fixtures::round_trip::<RunStepsResult>(&Value::Object(result)).unwrap()
    }

    /// The flow `both` a schedule requests: its file holds the schedule, which the version's tap in
    /// the app turns on with presence, and it is due at 09:10, to which the clock moves. Answers
    /// the flow's run, its step run and the run it handed off, once each ended.
    pub async fn scheduled_run(
        temp: &Temp,
        running: &Running,
        clock: &FakeClock,
        waiter: &GateWaiter,
    ) -> (String, String, String) {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let schedule_id =
            support::file_schedules::approve_as_admitted(temp, &mut app, SCHEDULED_FLOW)
                .await
                .remove(0);
        clock.0.store(NOW_MS + 6 * 60_000 + 1_000, Ordering::SeqCst);
        waiter.nudge();
        let db = || temp.db();
        let flow_run: String = tokio::time::timeout(BOUND, async {
            loop {
                if let Ok(Some(run)) = db().query_row(
                    "SELECT run_id FROM occurrences WHERE schedule_id = ?1",
                    [&schedule_id],
                    |row| row.get::<_, Option<String>>(0),
                ) {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(app.wait_for_run(&flow_run).await["state"], "succeeded");
        let step_run = steps(&mut app, &flow_run).await.items[0]
            .run_id
            .clone()
            .unwrap();
        let detached = succeeded_hand_off(temp, &flow_run).await;
        (flow_run, step_run, detached)
    }

    /// The run the flow's run `flow_run_id` handed off, once it ended, which it must have done
    /// by succeeding: a hand-off refused at its gates is no run to observe.
    pub async fn succeeded_hand_off(temp: &Temp, flow_run_id: &str) -> String {
        let ended = || -> Option<(String, String)> {
            temp.db()
                .query_row(
                    "SELECT s.run_id, r.state FROM flow_step_runs s JOIN runs r USING (run_id)
                     WHERE s.flow_run_id = ?1 AND s.detached = 1",
                    [flow_run_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok()
                .filter(|(_, state): &(String, String)| overcoil_store::runs::is_terminal(state))
        };
        let (run_id, state) = tokio::time::timeout(BOUND, async {
            loop {
                if let Some(ended) = ended() {
                    return ended;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the hand-off's run ends within the bound");
        assert_eq!(state, "succeeded", "the hand-off's run {run_id}");
        run_id
    }

    /// How many runs the store holds.
    pub fn runs(temp: &Temp) -> i64 {
        temp.db()
            .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
            .unwrap()
    }

    /// The ID of the first run of `command_id` that the runtime reports in `state`.
    pub async fn reaches(
        changes: &mut tokio::sync::broadcast::Receiver<RunChange>,
        command_id: &str,
        state: &str,
    ) -> String {
        tokio::time::timeout(BOUND, async {
            loop {
                if let Ok(RunChange::State {
                    run_id,
                    command_id: changed,
                    state: now,
                    ..
                }) = changes.recv().await
                    && changed == command_id
                    && now == state
                {
                    return run_id;
                }
            }
        })
        .await
        .expect("the run reaches the state within the bound")
    }
}

use helpers::*;

/// A flow is named by its ID, its path and its name. A request is recorded and decided by the
/// flow's own gates: one the person approved nothing for is refused with `not_approved` and
/// starts no step; a stale schema digest records nothing. An approved flow queues, runs its steps
/// in written order and lists one settled row for each; its request ID replays the same run.
#[tokio::test]
async fn a_client_requests_a_flow_and_reads_its_steps() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}result: second\n",
        step("first", "0001"),
        step("second", "0001")
    );
    approve_flow(
        &temp,
        &mut store,
        "greet",
        &flow(FLOW, "greet", &block),
        vec![say_pin],
        vec![grant("first", "0001"), grant("second", "0001")],
    );
    temp.write_command("unapproved", &flow(UNAPPROVED, "unapproved", &block));
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;

    // No approval in force: recorded and refused, and nothing of it starts.
    let refused = request(&mut client, UNAPPROVED, "hi", "u-1")
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "not_approved", "{refused:?}");
    let unapproved_run = refused.details["run_id"].as_str().unwrap().to_owned();
    assert_eq!(
        client.wait_for_run(&unapproved_run).await["state"],
        "rejected"
    );
    let listed = steps(&mut client, &unapproved_run).await;
    assert_eq!(listed.state.as_str(), "rejected");
    assert_eq!(
        listed
            .items
            .iter()
            .map(|row| (row.step.as_str(), row.lane.as_str(), row.run_id.clone()))
            .collect::<Vec<_>>(),
        [("first", "pending", None), ("second", "pending", None)]
    );

    // A stale schema digest is refused before anything is recorded.
    let before = runs(&temp);
    let stale = client
        .call(
            "run.request",
            json!({"command": FLOW, "inputs": {}, "expected_schema_digest": "sha256:stale"}),
            Some("s-1"),
        )
        .await
        .error
        .unwrap();
    assert_eq!(stale.code, "stale_schema");
    assert_eq!(runs(&temp), before);

    // Each reference names the flow; the run queues and runs its steps.
    let mut ended = Vec::new();
    for (index, reference) in [FLOW, "fixtures/greet.md", "fixtures/greet", "greet"]
        .into_iter()
        .enumerate()
    {
        let requested = ok(request(&mut client, reference, "hi", &format!("g-{index}")).await);
        assert_eq!(requested["state"], "queued", "{reference}");
        assert_eq!(
            requested["command"],
            json!({"id": FLOW, "root": "fixtures", "name": "greet", "title": "A flow"})
        );
        assert_eq!(requested["confirmation_expires_at"], Value::Null);
        let run_id = requested["run_id"].as_str().unwrap().to_owned();
        let status = client.wait_for_run(&run_id).await;
        assert_eq!(status["state"], "succeeded");
        // The flow writes no result file: its task outcome is composed from its result step's.
        assert_eq!(
            status["task_outcome"],
            json!({"status": null, "result_file": "composed"})
        );
        ended.push(run_id);
    }
    let replayed = request(&mut client, "greet", "hi", "g-3").await;
    assert_eq!(replayed.deduplicated, Some(true));
    assert_eq!(ok(replayed)["run_id"], ended[3].as_str());

    let listed = steps(&mut client, &ended[0]).await;
    assert_eq!(listed.state.as_str(), "succeeded");
    assert_eq!(listed.next_cursor, None);
    let rows: Vec<_> = listed
        .items
        .iter()
        .map(|row| {
            (
                row.step.as_str(),
                row.kind.as_str(),
                row.lane.as_str(),
                row.settled.map(|settled| settled.as_str()),
                row.failed,
                row.run_state.map(|state| state.as_str()),
                row.attempts.len(),
                row.waiting.is_none(),
                row.began_at.is_some() && row.settled_at.is_some(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "first",
                "call",
                "settled",
                Some("ran"),
                Some(false),
                Some("succeeded"),
                1,
                true,
                true
            ),
            (
                "second",
                "call",
                "settled",
                Some("ran"),
                Some(false),
                Some("succeeded"),
                1,
                true,
                true
            ),
        ]
    );
    let first = &listed.items[0];
    assert_eq!(first.attempts[0].run_id, *first.run_id.as_ref().unwrap());
    assert_eq!((first.attempts[0].attempt, first.attempts[0].claim), (1, 1));

    // Paged, a row at a time.
    let page = ok(client
        .call(
            "run.steps",
            json!({"run_id": ended[0], "page": {"limit": 1, "cursor": null}}),
            None,
        )
        .await);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let rest = ok(client
        .call(
            "run.steps",
            json!({"run_id": ended[0], "page": {"limit": 1, "cursor": page["next_cursor"]}}),
            None,
        )
        .await);
    assert_eq!(rest["items"][0]["step"], "second");
    assert_eq!(rest["next_cursor"], Value::Null);

    // A step run is no flow's run.
    let not_a_flow = client
        .call("run.steps", json!({"run_id": first.run_id}), None)
        .await
        .error
        .unwrap();
    assert_eq!(
        (not_a_flow.code.as_str(), not_a_flow.field.as_deref()),
        ("invalid_params", Some("/params/run_id"))
    );
    assert_eq!(not_a_flow.details["reason"], "not_a_flow");
    running.stop().await;
}

/// `run.cancel` with `step` cancels that step's run in flight and settles nothing itself: the
/// cancelled run fails its step, `on_failure: stop` skips the next, and the flow fails. A step
/// the flow doesn't declare, item indexes that don't fit the step, and items without a step are
/// refused; once the flow ended, nothing of the step is in flight.
#[tokio::test]
async fn a_step_is_cancelled_by_naming_it() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}{}", step("wait", "0002"), step("after", "0001"));
    approve_flow(
        &temp,
        &mut store,
        "waits",
        &flow(FLOW, "waits", &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0002"), grant("after", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut changes = running.run_changes();
    let mut client = local(&temp, &running).await;
    let flow_run = ok(request(&mut client, FLOW, "hi", "w-1").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let step_run = reaches(&mut changes, &child_id("0002"), "running").await;

    let listed = steps(&mut client, &flow_run).await;
    assert_eq!(listed.state.as_str(), "running");
    let (wait, after) = (&listed.items[0], &listed.items[1]);
    assert_eq!(wait.lane.as_str(), "active");
    assert_eq!(wait.run_id.as_deref(), Some(step_run.as_str()));
    assert_eq!(after.lane.as_str(), "pending");
    assert_eq!(
        after.waiting.as_ref().map(|waiting| waiting.on.as_str()),
        Some("steps")
    );

    for (params, field) in [
        (
            json!({"run_id": flow_run, "step": "nowhere"}),
            "/params/step",
        ),
        (
            json!({"run_id": flow_run, "step": "wait", "items": [0]}),
            "/params/items",
        ),
        (json!({"run_id": flow_run, "items": [0]}), "/params/items"),
        (
            json!({"run_id": flow_run, "step": "wait", "items": [1000]}),
            "/params/items",
        ),
        (
            json!({"run_id": flow_run, "step": "wait", "items": [0, 0, 0]}),
            "/params/items",
        ),
        (
            json!({"run_id": step_run, "step": "wait"}),
            "/params/run_id",
        ),
    ] {
        let refused = client
            .call("run.cancel", params.clone(), None)
            .await
            .error
            .unwrap();
        assert_eq!(
            (refused.code.as_str(), refused.field.as_deref()),
            ("invalid_params", Some(field)),
            "{params}"
        );
    }

    let cancelled = ok(client
        .call(
            "run.cancel",
            json!({"run_id": flow_run, "step": "wait", "items": null}),
            None,
        )
        .await);
    assert_eq!(cancelled["run_id"], flow_run.as_str());
    assert_eq!(cancelled["cancel"], "requested");
    assert_eq!(cancelled["before_dispatch"], Value::Null);
    assert_eq!(
        cancelled["step_runs"],
        json!([{"run_id": step_run, "state": "running", "cancel": "requested", "before_dispatch": false}])
    );
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    let listed = steps(&mut client, &flow_run).await;
    let settled: Vec<_> = listed
        .items
        .iter()
        .map(|row| {
            (
                row.step.as_str(),
                row.settled.map(|settled| settled.as_str()),
                row.reason.as_deref(),
                row.failed,
                row.run_state.map(|state| state.as_str()),
            )
        })
        .collect();
    assert_eq!(
        settled,
        [
            ("wait", Some("ran"), None, Some(true), Some("cancelled")),
            (
                "after",
                Some("skipped"),
                Some("stopped_by_failure"),
                Some(false),
                None
            ),
        ]
    );

    let again = ok(client
        .call(
            "run.cancel",
            json!({"run_id": flow_run, "step": "wait"}),
            None,
        )
        .await);
    assert_eq!(again["cancel"], "not_needed");
    assert_eq!(again["step_runs"], json!([]));
    running.stop().await;
}

/// An agent that reads and cancels only its own runs can't name a step of a flow another
/// principal requested, by reading its rows or by stopping it, and stops its own flow's step by
/// naming it; a step run's record names the flow's run it belongs to.
#[tokio::test]
async fn a_flows_runs_are_read_and_stopped_as_their_origin() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp));
    approve_flow(
        &temp,
        &mut store,
        "waits",
        &flow(FLOW, "waits", &format!("steps:\n{}", step("wait", "0002"))),
        vec![held_pin],
        vec![grant("wait", "0002")],
    );
    enroll_agent(&mut store);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut changes = running.run_changes();
    let mut client = local(&temp, &running).await;
    let mut agent = agent(&running).await;

    let others = ok(request(&mut client, FLOW, "hi", "o-1").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let other_step = reaches(&mut changes, &child_id("0002"), "running").await;
    for (op, params) in [
        ("run.steps", json!({"run_id": others})),
        ("run.cancel", json!({"run_id": others, "step": "wait"})),
        ("run.cancel", json!({"run_id": other_step})),
    ] {
        let refused = agent.call(op, params.clone(), None).await.error.unwrap();
        assert_eq!(refused.code, "run_not_found", "{op} {params}");
    }
    ok(client
        .call("run.cancel", json!({"run_id": others}), None)
        .await);
    assert_eq!(client.wait_for_run(&others).await["state"], "cancelled");

    let own = ok(request(&mut agent, FLOW, "hi", "a-1").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let own_step = reaches(&mut changes, &child_id("0002"), "running").await;
    let status = ok(agent
        .call("run.status", json!({"run_id": own_step}), None)
        .await);
    assert_eq!(status["run"]["parent"]["run_id"], own.as_str());
    let stopped = ok(agent
        .call("run.cancel", json!({"run_id": own, "step": "wait"}), None)
        .await);
    assert_eq!(stopped["step_runs"][0]["run_id"], own_step.as_str());
    assert_eq!(agent.wait_for_run(&own).await["state"], "failed");
    running.stop().await;
}

/// The cases of `flow-observation.json` whose runs rest on what the coordinator doesn't do, each
/// with why.
const OBSERVATION_CASES_NOT_DRIVEN: &[(&str, &str)] = &[];

/// The `flow-observation.json` case `tests/it/person_steps.rs` drives, in a world whose flow makes
/// the offer the app takes.
const OBSERVATION_CASES_DRIVEN_APART: &[&str] = &["taken-from-own-flows-offer"];

/// The runs of `flow-observation.json` the coordinator makes: a flow's run the principal
/// requested (`own`), its step run, a run a flow the principal requested handed off, a step
/// run of a flow another principal requested, and a flow's run a schedule requested
/// (`scheduled`), with its step run and the run it handed off.
const DRIVEN_RUNS: &[&str] = &[
    "own",
    "own_flow_step",
    "own_flow_detached",
    "other_flow_step",
    "scheduled",
    "scheduled_flow_step",
    "scheduled_flow_detached",
];

/// `spec/protocol/fixtures/flow-observation.json` over the real socket, each case as a client
/// enrolled with the case's capabilities: the operation is served or refused with the case's
/// code and capability, a watch sends output only where the case says, and `history.list`
/// lists, of the runs the coordinator makes, those the case lists. The cases resting on what the
/// coordinator doesn't do are named in `OBSERVATION_CASES_NOT_DRIVEN`, and the one another test
/// drives in `OBSERVATION_CASES_DRIVEN_APART`.
#[tokio::test]
async fn flow_observation_cases_over_the_socket() {
    let manifest = overcoil_fixtures::Manifest::load("protocol", "flow-observation").unwrap();
    let names: Vec<&str> = manifest
        .cases
        .iter()
        .map(|case| case.name.as_str())
        .collect();
    for (name, _) in OBSERVATION_CASES_NOT_DRIVEN {
        assert!(names.contains(name), "no case {name}");
    }
    for name in OBSERVATION_CASES_DRIVEN_APART {
        assert!(names.contains(name), "no case {name}");
    }
    let driven: Vec<_> = manifest
        .cases
        .iter()
        .filter(|case| {
            !OBSERVATION_CASES_DRIVEN_APART.contains(&case.name.as_str())
                && !OBSERVATION_CASES_NOT_DRIVEN
                    .iter()
                    .any(|(name, _)| *name == case.name)
        })
        .collect();

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    approve_flow(
        &temp,
        &mut store,
        "greet",
        &flow(FLOW, "greet", &format!("steps:\n{}", step("first", "0001"))),
        vec![say_pin.clone()],
        vec![grant("first", "0001")],
    );
    // A flow that hands its one step off, once for each word.
    approve_flow(
        &temp,
        &mut store,
        "hands",
        &flow(
            THIRD_FLOW,
            "hands",
            &format!(
                "steps:\n{}    detach: {{dedupe_key: {{input: word}}, max_live: 8, max_per_day: 50}}\n",
                step("fix", "0001")
            ),
        ),
        vec![say_pin.clone()],
        vec![grant("fix", "0001")],
    );
    // A flow a schedule requests: its first step, then one it hands off.
    approve_flow(
        &temp,
        &mut store,
        "both",
        &support::file_schedules::with_schedule(
            &flow(
                SCHEDULED_FLOW,
                "both",
                &format!(
                    "steps:\n{}{}    detach: {{dedupe_key: {{input: word}}, max_live: 8, max_per_day: 50}}\n",
                    step("first", "0001"),
                    step("fix", "0001")
                ),
            ),
            &json!([{"timing": {"kind": "daily", "times": ["09:10"], "time_zone": "UTC"}}]),
        ),
        vec![say_pin],
        vec![grant("first", "0001"), grant("fix", "0001")],
    );
    let principals: Vec<(String, [u8; 32])> = (0..driven.len())
        .map(|index| {
            let key = [u8::try_from(100 + index).unwrap(); 32];
            (format!("prn_01j8x3n1b3c5d7e9f1g3h5j7{index:02}"), key)
        })
        .collect();
    for (case, (principal, key)) in driven.iter().zip(&principals) {
        let held: Vec<Capability> =
            serde_json::from_value(case.input().unwrap()["json"]["capabilities"].clone()).unwrap();
        enroll(&mut store, principal, *key, &held);
    }
    drop(store);

    // A clock the test moves to the schedule's due instant, and a waiter it wakes the scheduler
    // with.
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let waiter = GateWaiter::new();
    let mut config = temp.config_with(support::FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let others = ok(request(&mut client, FLOW, "hi", "other").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    client.wait_for_run(&others).await;
    let other_step = steps(&mut client, &others).await.items[0]
        .run_id
        .clone()
        .unwrap();
    let (scheduled, scheduled_step, scheduled_detached) =
        scheduled_run(&temp, &running, &clock, &waiter).await;

    for (case, (principal, key)) in driven.iter().zip(&principals) {
        let input = &case.input().unwrap()["json"];
        let expected = case.expected().unwrap();
        let mut session = session(&running, principal, *key).await;
        let own = ok(request(&mut session, FLOW, "hi", &case.name).await)["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        session.wait_for_run(&own).await;
        let own_step = steps(&mut session, &own).await.items[0]
            .run_id
            .clone()
            .unwrap();
        let hands = ok(request(
            &mut session,
            THIRD_FLOW,
            &case.name,
            &format!("{}-h", case.name),
        )
        .await)["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        session.wait_for_run(&hands).await;
        let own_detached = succeeded_hand_off(&temp, &hands).await;
        let runs = [
            ("own", own.as_str()),
            ("own_flow_step", own_step.as_str()),
            ("own_flow_detached", own_detached.as_str()),
            ("other_flow_step", other_step.as_str()),
            ("scheduled", scheduled.as_str()),
            ("scheduled_flow_step", scheduled_step.as_str()),
            ("scheduled_flow_detached", scheduled_detached.as_str()),
        ];
        let op = input["operation"].as_str().unwrap();
        if op == "history.list" {
            let history = ok(session
                .call("history.list", json!({"kinds": ["run"]}), None)
                .await);
            // Of the runs this world holds, those the case's world names.
            let named = |kind: &&str| {
                input["runs"]
                    .as_array()
                    .is_none_or(|runs| runs.iter().any(|run| run == *kind))
            };
            let mut listed: Vec<&str> = history["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| {
                    runs.iter()
                        .find(|(_, run_id)| item["run_id"] == *run_id)
                        .map(|(kind, _)| *kind)
                })
                .filter(named)
                .collect();
            listed.sort_unstable();
            let mut expected: Vec<&str> = expected["listed"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .filter(|kind| DRIVEN_RUNS.contains(kind))
                .collect();
            expected.sort_unstable();
            assert_eq!(listed, expected, "{}", case.name);
            continue;
        }
        let kind = input["run"].as_str().unwrap();
        let run_id = runs
            .iter()
            .find(|(named, _)| *named == kind)
            .unwrap_or_else(|| panic!("{}: no {kind} run", case.name))
            .1;
        let mut params = json!({"run_id": run_id});
        if let Some(include) = input.get("include_output") {
            params["include_output"] = include.clone();
        }
        let response = session.call(op, params, None).await;
        let actual = match response.error {
            None => {
                let output_events = if op == "run.watch" {
                    let events = tokio::time::timeout(BOUND, async {
                        let mut events = Vec::new();
                        loop {
                            let frame = session.next_object().await.expect("an event");
                            let event = frame["event"].as_str().unwrap_or_default().to_owned();
                            if event == "subscription.ended" {
                                return events;
                            }
                            events.push(event);
                        }
                    })
                    .await
                    .expect("the subscription ends within the bound");
                    json!(events.iter().any(|event| event == "run.output"))
                } else {
                    Value::Null
                };
                json!({"served": true, "code": null, "capability": null, "output_events": output_events})
            }
            Some(error) => json!({
                "served": false,
                "code": error.code,
                "capability": error.details.get("capability").cloned().unwrap_or(Value::Null),
                "output_events": null
            }),
        };
        assert_eq!(&actual, expected, "{}", case.name);
    }
    running.stop().await;
}

/// An active step row says what its run waits on: a run of its command outside the flow ahead of
/// it, named, and the person's answer to its confirmation, until that expires.
#[tokio::test]
async fn a_waiting_step_says_what_it_waits_on() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp));
    let say_pin = child(&temp, &mut store, "say", &say());
    approve_flow(
        &temp,
        &mut store,
        "behind",
        &flow(FLOW, "behind", &format!("steps:\n{}", step("wait", "0002"))),
        vec![held_pin],
        vec![grant("wait", "0002")],
    );
    approve_flow(
        &temp,
        &mut store,
        "asks",
        &flow(
            UNAPPROVED,
            "asks",
            &format!("steps:\n{}", step("ask", "0001")),
        ),
        vec![say_pin],
        vec![StepGrant {
            policy: Policy::Confirm,
            scope: None,
            ..grant("ask", "0001")
        }],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut changes = running.run_changes();
    let mut client = local(&temp, &running).await;

    // A run of the child outside the flow holds its command; the step's run queues behind it.
    let outside = ok(request(&mut client, &child_id("0002"), "hi", "h-1").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    reaches(&mut changes, &child_id("0002"), "running").await;
    let behind = ok(request(&mut client, FLOW, "hi", "b-1").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let queued = reaches(&mut changes, &child_id("0002"), "queued").await;
    let row = steps(&mut client, &behind).await.items.remove(0);
    assert_eq!(row.lane.as_str(), "active");
    assert_eq!(row.run_id.as_deref(), Some(queued.as_str()));
    let waiting = row.waiting.unwrap();
    assert_eq!(waiting.on.as_str(), "run_ahead");
    assert_eq!(waiting.until, None);
    assert_eq!(waiting.run_ids, std::slice::from_ref(&outside));
    ok(client
        .call("run.cancel", json!({"run_id": behind}), None)
        .await);
    ok(client
        .call("run.cancel", json!({"run_id": outside}), None)
        .await);
    client.wait_for_run(&behind).await;

    // A step no grant covers waits for the person's answer to its run's confirmation.
    let asking = ok(request(&mut client, UNAPPROVED, "hi", "a-1").await)["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let waits = reaches(&mut changes, &child_id("0001"), "awaiting_confirmation").await;
    let row = steps(&mut client, &asking).await.items.remove(0);
    let waiting = row.waiting.unwrap();
    assert_eq!(waiting.on.as_str(), "confirmation");
    assert!(waiting.until.is_some());
    assert_eq!(waiting.run_ids, [waits]);
    ok(client
        .call("run.cancel", json!({"run_id": asking}), None)
        .await);
    client.wait_for_run(&asking).await;
    running.stop().await;
}

/// A version 2 work command is requested as any command is: one approved at version 1 whose file
/// now declares version 2 has the digests of its version 2 canonical form, which no approval
/// names, so its request, by ID, path and name, is recorded with its inputs and refused with
/// `not_approved` and `changed_since_approval`. Each refusal names its run, and its request ID
/// replays it.
#[tokio::test]
async fn a_command_moved_to_version_2_is_recorded_and_refused_until_approved_again() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "say", &say());
    temp.write_command("say", &work(&child_id("0001"), "say"));
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let inputs_of = |run_id: &str| -> String {
        temp.db()
            .query_row(
                "SELECT inputs_json FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    };
    let before = runs(&temp);
    for (index, reference) in [
        child_id("0001"),
        "fixtures/say.md".to_owned(),
        "fixtures/say".to_owned(),
        "say".to_owned(),
    ]
    .iter()
    .enumerate()
    {
        let request_id = format!("u-{index}");
        let refused = request(&mut client, reference, "hi", &request_id)
            .await
            .error
            .unwrap();
        assert_eq!(refused.code, "not_approved", "{reference}");
        assert_eq!(refused.details["reason"], "changed_since_approval");
        let run_id = refused.details["run_id"].as_str().unwrap().to_owned();
        assert_eq!(client.wait_for_run(&run_id).await["state"], "rejected");
        assert_eq!(inputs_of(&run_id), r#"{"word":"hi"}"#);
        let replayed = request(&mut client, reference, "hi", &request_id).await;
        assert_eq!(replayed.deduplicated, Some(true), "{reference}");
        assert_eq!(replayed.error.unwrap().details["run_id"], run_id.as_str());
    }
    assert_eq!(runs(&temp), before + 4);
    running.stop().await;
}

/// A flow that declares a `json` parameter is requested like any other flow: its run records the
/// value the client sent as itself, runs its step and reports the value as itself on
/// `run.status`. A value the parameter's schema refuses records nothing.
#[tokio::test]
async fn a_flow_declaring_a_json_parameter_is_requested_with_its_value() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let declaring_json = String::from_utf8(flow(
        FLOW,
        "shaped",
        &format!("steps:\n{}", step("first", "0001")),
    ))
    .unwrap()
    .replace(
        "    default: hello\n",
        "    default: hello\n  - name: shape\n    type: json\n    default: {}\n    schema: {type: object}\n",
    );
    approve_flow(
        &temp,
        &mut store,
        "shaped",
        declaring_json.as_bytes(),
        vec![say_pin],
        vec![grant("first", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let requested = ok(client
        .call(
            "run.request",
            json!({
                "command": "shaped",
                "inputs": {"word": "hi", "shape": {"a": [1, "x"]}},
                "expected_schema_digest": null,
            }),
            Some("j-1"),
        )
        .await);
    assert_eq!(requested["state"], "queued");
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    let ended = client.wait_for_run(&run_id).await;
    assert_eq!(ended["state"], "succeeded");
    assert_eq!(
        ended["inputs"],
        json!({"word": "hi", "shape": {"a": [1, "x"]}})
    );

    let before = runs(&temp);
    let refused = client
        .call(
            "run.request",
            json!({"command": "shaped", "inputs": {"shape": [1]}, "expected_schema_digest": null}),
            Some("j-2"),
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "invalid_input", "{refused:?}");
    assert_eq!(runs(&temp), before);
    running.stop().await;
}

/// A name that names a flow and a command, or flows with different IDs, is `ambiguous_command`
/// with every candidate, and nothing is recorded.
#[tokio::test]
async fn a_name_shared_with_a_flow_is_ambiguous() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("first", "0001"));
    temp.write_command("also-say", &flow(FLOW, "say", &block));
    temp.write_command("twin-a", &flow(UNAPPROVED, "twin", &block));
    temp.write_command("twin-b", &flow(THIRD_FLOW, "twin", &block));
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    for (index, (reference, ids)) in [
        ("say", [child_id("0001"), FLOW.to_owned()]),
        ("fixtures/say", [child_id("0001"), FLOW.to_owned()]),
        ("twin", [UNAPPROVED.to_owned(), THIRD_FLOW.to_owned()]),
        (
            "fixtures/twin",
            [UNAPPROVED.to_owned(), THIRD_FLOW.to_owned()],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = request(&mut client, reference, "hi", &format!("a-{index}"))
            .await
            .error
            .unwrap();
        assert_eq!(
            (refused.code.as_str(), refused.field.as_deref()),
            ("ambiguous_command", Some("/params/command")),
            "{reference}"
        );
        let mut candidates: Vec<&str> = refused.details["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["id"].as_str().unwrap())
            .collect();
        candidates.sort_unstable();
        let mut expected = ids.iter().map(String::as_str).collect::<Vec<_>>();
        expected.sort_unstable();
        assert_eq!(candidates, expected, "{reference}");
    }
    assert_eq!(runs(&temp), 0);
    running.stop().await;
}

/// A flow is a command in the catalogue: `command.list` lists it `valid` with its identity, and
/// `command.show` describes it with its approval's step grants and verdict. A grant whose child's
/// approval in force it lies within says so, and one whose child has no approval in force
/// doesn't. Its approval pins only `say` of the two children it names, so the pins don't hold
/// and the flow is back to review (`spec/policy/flows.md`, child revisions).
#[tokio::test]
async fn a_flow_is_listed_and_shown_with_its_approval() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    temp.write_command(
        "echo",
        &variant(
            "0003",
            "echo",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        ),
    );
    let block = format!(
        "steps:\n{}{}result: first\n",
        step("first", "0001"),
        step("second", "0003")
    );
    approve_flow(
        &temp,
        &mut store,
        "greet",
        &flow(FLOW, "greet", &block),
        vec![say_pin],
        vec![grant("first", "0001"), grant("second", "0003")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let listing = ok(client
        .call("command.list", json!({"query": "greet"}), None)
        .await);
    let listed = &listing["items"][0];
    assert_eq!(
        (
            &listed["id"],
            &listed["catalogue_state"],
            &listed["review_state"]
        ),
        (&json!(FLOW), &json!("valid"), &json!("needs_review"))
    );
    assert_eq!(
        listed["authored"],
        json!({"title": "A flow", "risk": "low"})
    );

    let shown = ok(client
        .call("command.show", json!({"command": "greet"}), None)
        .await);
    let shown: overcoil_protocol::ops::CommandShowResult =
        overcoil_fixtures::round_trip(&Value::Object(shown)).unwrap();
    let authored = shown.authored.unwrap();
    assert_eq!(authored.runner.as_str(), "flow");
    assert_eq!(authored.timeout_seconds, u64::from(OUTLASTING_SECONDS));
    assert_eq!(authored.params[0].name(), "word");
    let flow = shown.core.approval.unwrap().flow.unwrap();
    let grants: Vec<(&str, &str, bool)> = flow
        .step_grants
        .iter()
        .map(|grant| {
            (
                grant.step.as_str(),
                grant.policy.as_str(),
                grant.lies_within,
            )
        })
        .collect();
    assert_eq!(
        grants,
        [
            ("first", "allow_scoped", true),
            ("second", "allow_scoped", false)
        ]
    );
    assert_eq!(
        serde_json::to_value(&flow.step_grants[0].scope).unwrap(),
        json!({"kind": "mixed", "exact": {}, "any_valid": ["word"]})
    );
    assert_eq!(
        Value::Object(flow.verdict),
        json!({"effective_risk": "low", "unattended": {"eligible": true, "reasons": []}})
    );
    let child = ok(client
        .call("command.show", json!({"command": "say"}), None)
        .await);
    assert!(
        child["approval"].get("flow").is_none(),
        "only a flow's approval carries flow"
    );
    running.stop().await;
}

/// `command.graph` describes a flow from its current file and the catalogue: its steps in
/// written order with what each follows, each child once with what the approval in force pins of
/// it and whether an agent routine is the child, the places the block reads a step's run, an
/// agent-fed one marked, and the steps that share the scratch folder. `command.dependents` lists
/// the flows whose files name a command and the flow whose approval only pins it, a page at a
/// time.
#[tokio::test]
async fn a_flows_graph_and_dependents_are_read_from_its_file_and_approval() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    // An agent routine: it lists the profile of an agent CLI's recipe.
    let ask = String::from_utf8(variant(
        "0003",
        "ask",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    ))
    .unwrap()
    .replace("risk: low\n", "risk: low\nprofiles: [claude-code]\n");
    temp.write_command("ask", ask.as_bytes());
    let block = format!(
        "steps:\n  - id: ask\n    command: {{id: \"{}\", name: ask}}\n    inputs: {{word: {{input: word}}}}\n\
         \x20 - id: say\n    when: {{step: ask, process: [succeeded]}}\n    command: {{id: \"{}\"}}\n\
         \x20   inputs: {{word: {{input: word}}}}\n",
        child_id("0003"),
        child_id("0001")
    );
    approve_flow(
        &temp,
        &mut store,
        "greet",
        &flow(FLOW, "greet", &block),
        vec![say_pin.clone()],
        vec![grant("ask", "0003"), grant("say", "0001")],
    );
    temp.write_command(
        "other",
        &flow(
            UNAPPROVED,
            "other",
            &format!("steps:\n{}", step("one", "0001")),
        ),
    );
    // A flow whose approval pins `say` though its file no longer names it.
    approve_flow(
        &temp,
        &mut store,
        "pinner",
        &flow(
            THIRD_FLOW,
            "pinner",
            &format!(
                "steps:\n  - id: only\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{input: word}}}}\n",
                child_id("0003")
            ),
        ),
        vec![say_pin.clone()],
        vec![grant("only", "0003")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let graph = ok(client
        .call("command.graph", json!({"command": "greet"}), None)
        .await);
    let graph: overcoil_protocol::ops::CommandGraphResult =
        overcoil_fixtures::round_trip(&Value::Object(graph)).unwrap();
    assert_eq!(graph.command.id, FLOW);
    assert_eq!(graph.flow["steps"][0]["command"]["name"], "ask");
    let steps: Vec<(&str, &str, Option<&str>, Vec<String>)> = graph
        .steps
        .iter()
        .map(|step| {
            (
                step.step.as_str(),
                step.kind.as_str(),
                step.child.as_deref(),
                step.follows.clone(),
            )
        })
        .collect();
    let ask_id = child_id("0003");
    let say_id = child_id("0001");
    assert_eq!(
        steps,
        [
            ("ask", "call", Some(ask_id.as_str()), Vec::new()),
            ("say", "call", Some(say_id.as_str()), vec!["ask".to_owned()]),
        ]
    );
    let children: Vec<Value> = graph
        .children
        .iter()
        .map(|child| {
            json!([
                child.command_id,
                child.name,
                child.review_state,
                child.agent_routine,
                child.pin.as_ref().map(|pin| pin.holds)
            ])
        })
        .collect();
    assert_eq!(
        children,
        [
            json!([say_id, "say", "approved", false, true]),
            json!([ask_id, "ask", "proposed", true, null]),
        ]
    );
    assert_eq!(
        serde_json::to_value(&graph.edges).unwrap(),
        json!([{"from": "ask", "to": "say", "via": "condition", "field": "/steps/1/when",
                "agent_fed": true}])
    );
    assert_eq!(graph.scratch, ["ask", "say"]);

    let refused = client
        .call("command.graph", json!({"command": "say"}), None)
        .await
        .error
        .unwrap();
    assert_eq!(
        (refused.code.as_str(), refused.field.as_deref()),
        ("invalid_params", Some("/params/command"))
    );
    assert_eq!(refused.details["reason"], "not_a_flow");

    let first = ok(client
        .call(
            "command.dependents",
            json!({"command": "say", "page": {"limit": 2, "cursor": null}}),
            None,
        )
        .await);
    let rest = ok(client
        .call(
            "command.dependents",
            json!({"command": "say", "page": {"limit": 2, "cursor": first["next_cursor"]}}),
            None,
        )
        .await);
    assert_eq!(rest["next_cursor"], Value::Null);
    let listed: Vec<Value> = [&first, &rest]
        .into_iter()
        .flat_map(|page| page["items"].as_array().unwrap().clone())
        .map(|item| {
            json!([
                item["flow"]["name"],
                item["review_state"],
                item["steps"],
                item["pin"]["holds"],
                item["schedules"]
            ])
        })
        .collect();
    assert_eq!(
        listed,
        [
            // Each approval pins `say` alone, not every child its file names, so neither flow's
            // pins hold and both are back to review, though the pin of `say` holds.
            json!(["greet", "needs_review", ["say"], true, []]),
            json!(["other", "proposed", ["one"], null, []]),
            json!(["pinner", "needs_review", [], true, []]),
        ]
    );
    let asked = ok(client
        .call("command.dependents", json!({"command": "ask"}), None)
        .await);
    assert_eq!(asked["command_id"], ask_id.as_str());
    let names: Vec<&str> = asked["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["flow"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["greet", "pinner"]);
    running.stop().await;

    // A flow whose file is now invalid declares no ID, so the catalogue lists no file for it,
    // yet its approval in force still pins `say`: it is named from the source it admitted.
    temp.write_command(
        "pinner",
        b"---\novercoil: 2\nname: pinner\n---\n\nNo run block.\n",
    );
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let after = ok(client
        .call("command.dependents", json!({"command": "say"}), None)
        .await);
    let pinner = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["flow"]["id"] == THIRD_FLOW)
        .unwrap();
    assert_eq!(
        json!([
            pinner["flow"]["root"],
            pinner["flow"]["name"],
            pinner["review_state"],
            pinner["steps"],
            pinner["pin"]["holds"]
        ]),
        json!(["fixtures", "pinner", "needs_review", [], true])
    );
    running.stop().await;
}
