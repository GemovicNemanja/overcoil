//! The flow coordinator with a real runtime (`ARCHITECTURE.md` §3.10, §4.9, §5.5 and §10.2;
//! `spec/policy/flows.md`, `spec/results/flows.md`, `spec/storage/transactions.md`, flows): a
//! flow's run requested in process, as only a debug build can, over children and a flow the test
//! approves by writing their admissions, runs each step through every gate of a run of its child
//! from the source the flow's boundary captured, stops as its steps, a cancellation, its deadline
//! or a restart say, and ends with the result composed from its rows.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_protocol::decisions::{
    PendingDispatch, PendingRequester, PendingRun, RunPendingResult, StepRequester,
};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::instant::to_time;
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, RunPolicyRecord, StepGrant,
    UnattendedReason, UnattendedReasonKind, UnattendedVerdict,
};
use support::{
    BOUND, Client, FakeClock, FakeVerifier, GateWaiter, HeldClock, Hold, NOW_MS,
    OUTLASTING_SECONDS, RecordingNotifier, Temp, outlasting, scratch, scratch_removed, variant,
};

/// The flows' IDs: each test writes the one flow it requests, or two.
const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3";
const OTHER_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b4";
const IDLE_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b5";

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A child's command ID from its suffix, as `support::variant` writes it.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// A flow named `name` with the ID `id`, its timeout and its `flow` block's steps, declaring
    /// the text parameter `word`.
    pub fn flow(id: &str, name: &str, timeout_seconds: u32, block: &str) -> Vec<u8> {
        flow_declaring(
            id,
            name,
            timeout_seconds,
            "  - name: word\n    type: text\n    default: hello\n",
            block,
        )
    }

    /// A flow named `name` with the ID `id`, its timeout, its parameters as YAML list items and
    /// its `flow` block's steps.
    pub fn flow_declaring(
        id: &str,
        name: &str,
        timeout_seconds: u32,
        params: &str,
        block: &str,
    ) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {timeout_seconds}\nparams:\n{params}---\n\n# A flow\n\n\
             Runs its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step of a flow block calling the child `suffix` with `word` bound to `binding`.
    pub fn step(name: &str, suffix: &str, binding: &str, on_failure: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: {binding}}}\n    on_failure: {on_failure}\n",
            child_id(suffix)
        )
    }

    /// A child that waits for `release` to exist and then exits 0, [`outlasting`] any test.
    pub fn held(temp: &Temp, suffix: &str, name: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                release(temp).display()
            ),
        ]))
        .unwrap();
        outlasting(variant(suffix, name, &argv))
    }

    pub fn release(temp: &Temp) -> std::path::PathBuf {
        temp.support.parent().unwrap().join("release")
    }

    /// A child that waits for the file `file` beside the support directory to exist and then
    /// exits 0, [`outlasting`] any test.
    pub fn held_on(temp: &Temp, suffix: &str, name: &str, file: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                temp.support.parent().unwrap().join(file).display()
            ),
        ]))
        .unwrap();
        outlasting(variant(suffix, name, &argv))
    }

    /// `bytes` with the declaration of `word` changed by `declared`, YAML lines in place of its
    /// default.
    pub fn declaring(bytes: &[u8], declared: &str) -> Vec<u8> {
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .replace("    default: hello\n", declared)
            .into_bytes()
    }

    /// A child running `script` under `/bin/sh`.
    pub fn shell(suffix: &str, name: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        variant(suffix, name, &argv)
    }

    /// The child that prints the word it is given.
    pub fn say() -> Vec<u8> {
        variant(
            "0001",
            "say",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        )
    }

    fn next_generation(store: &Store, command_id: &str) -> u64 {
        store
            .records()
            .unwrap()
            .iter()
            .filter(|record| {
                matches!(&record.payload, Payload::Admission(admission)
                    if admission.command_id == command_id)
            })
            .count() as u64
            + 1
    }

    /// Writes a child and admits it under `allow_scoped` with `any_valid`, answering its pin.
    pub fn child(temp: &Temp, store: &mut Store, name: &str, bytes: &[u8]) -> ChildPin {
        child_under(
            temp,
            store,
            name,
            bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        )
    }

    /// Writes a child and admits it under `policy` and `scope`, answering its pin.
    pub fn child_under(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        policy: Policy,
        scope: Option<Scope>,
    ) -> ChildPin {
        temp.write_command(name, bytes);
        temp.admit(store, &format!("{name}.md"), bytes, policy, scope);
        let command = overcoil_format::parse(bytes).command.unwrap();
        ChildPin {
            command_id: command.frontmatter.id.clone(),
            executable_digest: overcoil_format::executable_digest(&command),
            generation: next_generation(store, &command.frontmatter.id) - 1,
        }
    }

    /// The pin of a child at its first generation.
    pub fn child_pin_of(bytes: &[u8]) -> ChildPin {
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

    /// Writes a flow and admits it under `allow_scoped` with `any_valid`, with its pins and
    /// step grants, as the app's flow approval would.
    pub fn approve_flow(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        pins: Vec<ChildPin>,
        step_grants: Vec<StepGrant>,
    ) {
        approve_flow_with(temp, store, name, bytes, pins, step_grants, true);
    }

    /// [`approve_flow`], recording whether the engine found the flow can run unattended.
    pub fn approve_flow_with(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        mut pins: Vec<ChildPin>,
        step_grants: Vec<StepGrant>,
        eligible: bool,
    ) {
        temp.write_command(name, bytes);
        let Some(Document::V2(flow)) = parse_document(bytes).document else {
            panic!("the flow is valid");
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
                    generation: next_generation(store, &flow.frontmatter.id),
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
                        step_grants: step_grants.clone(),
                        unattended: UnattendedVerdict {
                            eligible,
                            reasons: step_grants
                                .iter()
                                .filter(|_| !eligible)
                                .map(|grant| UnattendedReason {
                                    reason: UnattendedReasonKind::StepGrant,
                                    step: grant.step.clone(),
                                })
                                .collect(),
                        },
                    })),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// Narrows the flow `id`'s approval in force to `confirm` with a run policy, so each of its
    /// runs waits for the person.
    pub fn ask_first(store: &mut Store, id: &str) {
        let generation = next_generation(store, id) - 1;
        store
            .append(
                Payload::RunPolicy(RunPolicyRecord {
                    command_id: id.to_owned(),
                    generation,
                    policy: Policy::Confirm,
                    scope: None,
                    target: None,
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// The grant of a step that asks the person first.
    pub fn asking(step: &str, suffix: &str) -> StepGrant {
        StepGrant {
            policy: Policy::Confirm,
            scope: None,
            ..grant(step, suffix)
        }
    }

    /// The runs `run.pending` lists, read as the protocol's own shape.
    pub async fn pending(app: &mut Client) -> Vec<PendingRun> {
        let listed = app.call("run.pending", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        let result = Value::Object(listed.result.unwrap());
        overcoil_fixtures::round_trip::<RunPendingResult>(&result)
            .unwrap()
            .runs
    }

    /// Answers the waiting run `run_id` with the fingerprint `run.pending` showed for it.
    pub async fn answer(app: &mut Client, run_id: &str, answer: &str) -> Value {
        let listed = pending(app).await;
        let run = listed
            .iter()
            .find(|run| run.run_id == run_id)
            .unwrap_or_else(|| panic!("{run_id} isn't waiting"));
        let fingerprint = Value::from(run.invocation_fingerprint.clone());
        let presence = if answer == "confirm" {
            app.run_presence(run_id, &fingerprint).await
        } else {
            Value::Null
        };
        let answered = app
            .call(
                "decision.confirm_run",
                json!({
                    "run_id": run_id,
                    "answer": answer,
                    "invocation_fingerprint": fingerprint,
                    "target": null,
                    "presence": presence
                }),
                None,
            )
            .await;
        assert!(answered.ok, "{:?}", answered.error);
        Value::Object(answered.result.unwrap())
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    pub fn run_state(temp: &Temp, run_id: &str) -> String {
        db(temp)
            .query_row(
                "SELECT state FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// The state of the run's confirmation.
    pub fn confirmation_state(temp: &Temp, run_id: &str) -> String {
        db(temp)
            .query_row(
                "SELECT state FROM confirmations WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub fn rejection(temp: &Temp, run_id: &str) -> Value {
        let text: Option<String> = db(temp)
            .query_row(
                "SELECT rejection_json FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&text.unwrap_or_else(|| "null".to_owned())).unwrap()
    }

    /// Each step run of the flow in claim order: its step, its state and what stopped it.
    pub fn step_runs(temp: &Temp, flow_run_id: &str) -> Vec<(String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.step, r.state, s.stopped_by FROM flow_step_runs s
                 JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The run ID of the flow's latest step run of `step`, once there is one in `state`.
    pub async fn step_run_in(temp: &Temp, flow_run_id: &str, step: &str, state: &str) -> String {
        for _ in 0..400 {
            let found: Option<String> = db(temp)
                .query_row(
                    "SELECT s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                     WHERE s.flow_run_id = ?1 AND s.step = ?2 AND r.state = ?3
                     ORDER BY r.rowid DESC LIMIT 1",
                    [flow_run_id, step, state],
                    |row| row.get(0),
                )
                .ok();
            if let Some(run_id) = found {
                return run_id;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no step run of {step} reached {state}");
    }

    /// How each step settled: its settlement and its reason.
    pub fn settled(temp: &Temp, flow_run_id: &str) -> Vec<(String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT step, settled, reason FROM flow_steps WHERE flow_run_id = ?1
                 ORDER BY began_at, rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The flow result its end recorded.
    pub fn flow_result(temp: &Temp, flow_run_id: &str) -> Value {
        let text: String = db(temp)
            .query_row(
                "SELECT result_json FROM run_results WHERE run_id = ?1",
                [flow_run_id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    pub fn inputs(word: &str) -> Map<String, Value> {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from(word));
        inputs
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// Waits until the run `run_id` is in `state`, on a watch of its own: the state the
    /// `run.watch` response reports, or a later `run.state` event's. A watch that ends first, or
    /// is silent past `BOUND`, fails the test.
    pub async fn watched_into(temp: &Temp, running: &Running, run_id: &str, state: &str) {
        let mut watching = local(temp, running).await;
        let watched = watching
            .call(
                "run.watch",
                json!({"run_id": run_id, "include_output": false}),
                None,
            )
            .await;
        assert!(watched.ok, "{:?}", watched.error);
        let mut now = watched.result.unwrap()["state"]
            .as_str()
            .unwrap()
            .to_owned();
        while now != state {
            let event = watching.next_object_within(BOUND).await.expect("an event");
            assert_ne!(
                event["event"], "subscription.ended",
                "{run_id} ended in {now}, never {state}"
            );
            if event["event"] == "run.state" {
                now = event["data"]["state"].as_str().unwrap().to_owned();
            }
        }
    }

    /// Requests the flow `id` as the built-in principal, answering its run's ID once the request
    /// queued it.
    pub async fn request(temp: &Temp, running: &Running, id: &str, request_id: &str) -> String {
        let (run_id, state) = running
            .request_flow(
                &temp.credential().principal_id,
                id,
                &inputs("hi"),
                request_id,
            )
            .await
            .unwrap();
        assert_eq!(state, "queued", "{:?}", rejection(temp, &run_id));
        run_id
    }

    /// Requests a run of the command `command` outside any flow, answering its run's ID.
    pub async fn request_command(client: &mut Client, command: &str, request_id: &str) -> String {
        let requested = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Requests the flow `id` as `requester`, answering its run's ID once the request left it
    /// waiting for the person.
    pub async fn waiting(running: &Running, requester: &str, id: &str, request_id: &str) -> String {
        let (run_id, state) = running
            .request_flow(requester, id, &inputs("hi"), request_id)
            .await
            .unwrap();
        assert_eq!(state, "awaiting_confirmation");
        run_id
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: a flow runs only its pinned children, each through every gate of a run of
/// it, and a step runs the source the flow's boundary captured, which an edit since can't reach.
/// The first step breaks the second's file on disk; the second still runs, and a run of that
/// child outside the flow is refused. The flow takes the result step's report, and its scratch
/// folder is gone once it ends.
#[tokio::test]
async fn a_flow_runs_each_step_from_the_source_its_boundary_captured() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let breaker = shell(
        "0002",
        "breaker",
        &format!(
            "printf 'not a command' > '{}'",
            temp.root.join("say.md").display()
        ),
    );
    let breaker_pin = child(&temp, &mut store, "breaker", &breaker);
    let block = format!(
        "steps:\n{}{}result: [second]\n",
        step("first", "0002", "hi", "stop"),
        step("second", "0001", "{input: word}", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "two-steps", OUTLASTING_SECONDS, &block),
        vec![say_pin, breaker_pin],
        vec![grant("first", "0002"), grant("second", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    assert_eq!(
        step_runs(&temp, &flow_run),
        [
            ("first".to_owned(), "succeeded".to_owned(), None),
            ("second".to_owned(), "succeeded".to_owned(), None),
        ]
    );
    assert_eq!(
        std::fs::read(temp.root.join("say.md")).unwrap(),
        b"not a command"
    );
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["state"], "succeeded");
    assert_eq!(result["result_step"], "second");
    assert_eq!(result["steps"]["second"]["inputs"], json!({"word": "hi"}));
    assert_eq!(result["continued_past_failure"], false);
    scratch_removed(&temp, &flow_run).await;
    running.stop().await;
}

/// `result.get` serves a flow's run its flow result: none of a process's outcome, file or
/// diagnostics, the flow result null and no task outcome while it runs, and once it ends the flow
/// result its end recorded with the task outcome `composed` from it, until retention removes it.
/// A step run's answer has no flow result at all.
#[tokio::test]
async fn result_get_serves_a_flows_run_its_flow_result_once_it_ends() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}result: [after]\n",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "served", OUTLASTING_SECONDS, &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0003"), grant("after", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "wait", "running").await;
    let get = |run_id: &str| json!({"run_id": run_id});
    let live = client.call("result.get", get(&flow_run), None).await;
    assert!(live.ok, "{:?}", live.error);
    let live = live.result.unwrap();
    assert_eq!(live["state"], "running");
    assert_eq!(live["flow_result"], Value::Null);
    assert!(live.contains_key("flow_result"));
    assert_eq!(live["process_outcome"], Value::Null);
    assert_eq!(live["task_outcome"], Value::Null);
    assert_eq!(live["result"], Value::Null);
    assert_eq!(live["result_diagnostics"], json!([]));

    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let ended = client.call("result.get", get(&flow_run), None).await;
    assert!(ended.ok, "{:?}", ended.error);
    let ended = ended.result.unwrap();
    let recorded = flow_result(&temp, &flow_run);
    assert_eq!(ended["flow_result"], recorded);
    assert_eq!(recorded["result_step"], "after");
    assert_eq!(ended["process_outcome"], Value::Null);
    assert_eq!(ended["result"], Value::Null);
    assert_eq!(ended["result_diagnostics"], json!([]));
    assert_eq!(ended["task_outcome"]["result_file"], "composed");
    assert_eq!(ended["task_outcome"]["status"], recorded["task_status"]);

    let step_run = step_run_in(&temp, &flow_run, "after", "succeeded").await;
    let stepped = client.call("result.get", get(&step_run), None).await;
    assert!(stepped.ok, "{:?}", stepped.error);
    assert!(!stepped.result.unwrap().contains_key("flow_result"));

    // Once retention removes the flow result, the answer is `payload_expired` naming the result,
    // as for any other run's.
    let removed = db(&temp)
        .execute(
            "UPDATE run_results SET result_json = NULL, result_expired_at = 1 WHERE run_id = ?1",
            [&flow_run],
        )
        .unwrap();
    assert_eq!(removed, 1);
    let expired = client.call("result.get", get(&flow_run), None).await;
    let error = expired.error.expect("an expired flow result");
    assert_eq!(error.code, "payload_expired");
    assert_eq!(error.details["payload"], "result");
    running.stop().await;
}

#[cfg(test)]
mod watches {
    use super::*;

    /// A watch's event: its name and its data.
    pub type Watched = (String, Map<String, Value>);

    /// Opens a `run.watch` of the flow's run on a session of its own, answering the client and the
    /// state its response reports.
    pub async fn watch_flow(temp: &Temp, running: &Running, flow_run: &str) -> (Client, String) {
        let mut watching = local(temp, running).await;
        let watched = watching
            .call("run.watch", json!({"run_id": flow_run}), None)
            .await;
        assert!(watched.ok, "{:?}", watched.error);
        let state = watched.result.unwrap()["state"]
            .as_str()
            .unwrap()
            .to_owned();
        (watching, state)
    }

    /// The watch's next event, which follows what the runtime does on its own.
    pub async fn next_event(watching: &mut Client) -> Watched {
        let event = watching.next_object_within(BOUND).await.expect("an event");
        assert_eq!(event["type"], "event", "{event:?}");
        let data = event["data"].as_object().unwrap().clone();
        (event["event"].as_str().unwrap().to_owned(), data)
    }

    /// The watch's events through `subscription.ended`.
    pub async fn events_to_the_end(
        watching: &mut Client,
        mut events: Vec<Watched>,
    ) -> Vec<Watched> {
        while events
            .last()
            .is_none_or(|(name, _)| name != "subscription.ended")
        {
            events.push(next_event(watching).await);
        }
        events
    }

    /// A `run.step` event's row, read as the protocol's own shape.
    pub fn step_row(data: &Map<String, Value>) -> overcoil_protocol::ops::StepRow {
        overcoil_fixtures::round_trip::<overcoil_protocol::ops::RunStepEvent>(&Value::Object(
            data.clone(),
        ))
        .unwrap()
        .row
    }

    /// The flow's step rows as `run.steps` reads them, by step.
    pub async fn rows_by_step(client: &mut Client, flow_run: &str) -> Map<String, Value> {
        let read = client
            .call("run.steps", json!({"run_id": flow_run}), None)
            .await;
        assert!(read.ok, "{:?}", read.error);
        read.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["step"].as_str().unwrap().to_owned(), row.clone()))
            .collect()
    }

    /// What a watch of a flow's run reported, checked against the rule: only `run.step` precedes the
    /// run's end but its `run.state` events, each carrying a row of its flow's run that differs
    /// from what the watch held, the rows as the subscription opened in `opened`; none follows the
    /// terminal `run.state`, which `run.ended` and `subscription.ended` follow; and each row's last
    /// event is the row `run.steps` reads once the run ended, in `ended`. Answers the rows the
    /// events carried, in order.
    pub fn check_steps(
        flow_run: &str,
        events: &[Watched],
        opened: &Map<String, Value>,
        ended: &Map<String, Value>,
    ) -> Vec<overcoil_protocol::ops::StepRow> {
        let names: Vec<&str> = events.iter().map(|(name, _)| name.as_str()).collect();
        let end = names
            .iter()
            .position(|name| *name == "run.ended")
            .expect("run.ended");
        assert_eq!(names[end + 1..], ["subscription.ended"], "{names:?}");
        assert_eq!(names[end - 1], "run.state", "{names:?}");
        assert_eq!(events[end - 1].1["state"], "succeeded");
        let mut held = opened.clone();
        let mut rows = Vec::new();
        for (name, data) in &events[..end - 1] {
            match name.as_str() {
                "run.state" => continue,
                "run.step" => {}
                other => panic!("a flow's watch sends no {other}"),
            }
            assert_eq!(data["run_id"], flow_run);
            let row = step_row(data);
            let as_sent = data["row"].clone();
            assert_ne!(
                held.get(&row.step),
                Some(&as_sent),
                "{} sent unchanged",
                row.step
            );
            held.insert(row.step.clone(), as_sent);
            rows.push(row);
        }
        for (step, row) in &held {
            if opened.get(step) != Some(row) {
                assert_eq!(ended.get(step), Some(row), "{step}'s last event is its row");
            }
        }
        rows
    }

    /// A flow whose first step's run is held on a file, its run waiting for the person, so nothing
    /// changes its rows until the app confirms it: the runtime, a client of its own, the app and
    /// the flow's run.
    pub async fn a_held_flow() -> (Temp, Running, Client, Client, String) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
        let say_pin = child(&temp, &mut store, "say", &say());
        let block = format!(
            "steps:\n{}{}result: [after]\n",
            step("wait", "0003", "hi", "stop"),
            step("after", "0001", "hi", "stop"),
        );
        approve_flow(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "watched", OUTLASTING_SECONDS, &block),
            vec![held_pin, say_pin],
            vec![grant("wait", "0003"), grant("after", "0001")],
        );
        ask_first(&mut store, FLOW);
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let client = local(&temp, &running).await;
        let app = app(&running).await;
        let flow_run = waiting(&running, &temp.credential().principal_id, FLOW, "f-1").await;
        (temp, running, client, app, flow_run)
    }

    /// Confirms the held flow's run and answers the events its watch `watching` sent through the
    /// held step's run reaching `running`, which changes its row with no change to the flow's own
    /// tables.
    pub async fn until_the_held_step_runs(
        app: &mut Client,
        watching: &mut Client,
        flow_run: &str,
    ) -> Vec<Watched> {
        use overcoil_protocol::ops::{RunState, StepLane};

        answer(app, flow_run, "confirm").await;
        let mut events = Vec::new();
        loop {
            let event = next_event(watching).await;
            let running_now = event.0 == "run.step" && {
                let row = step_row(&event.1);
                row.step == "wait"
                    && row.lane == StepLane::Active
                    && row.run_state == Some(RunState::Running)
            };
            events.push(event);
            if running_now {
                return events;
            }
        }
    }

    /// The steps the rows `rows` settled, in the order they settled, with how.
    pub fn settled_in(
        rows: &[overcoil_protocol::ops::StepRow],
    ) -> Vec<(&str, Option<overcoil_protocol::ops::StepSettled>)> {
        rows.iter()
            .filter(|row| row.lane == overcoil_protocol::ops::StepLane::Settled)
            .map(|row| (row.step.as_str(), row.settled))
            .collect()
    }
}

use watches::*;

/// `run.watch` of a flow's run sends a `run.step` event each time one of its step rows changes,
/// carrying the row as it stands after the change and never one the watch already holds, the
/// last of them before the run's end; a step run's own state changes reach the flow's watch only
/// as its row. Each watch opens while the rows can't change, the flow's run waiting for the
/// person and then its first step's run held, and sends nothing until they do, the rows as it
/// opened being `run.steps`'.
#[tokio::test]
async fn a_flows_watch_sends_each_step_row_as_it_changes() {
    use overcoil_protocol::ops::StepSettled;

    let (temp, running, mut client, mut app, flow_run) = a_held_flow().await;
    let (mut first, state) = watch_flow(&temp, &running, &flow_run).await;
    assert_eq!(state, "awaiting_confirmation");
    let opened_first = rows_by_step(&mut client, &flow_run).await;
    let early = until_the_held_step_runs(&mut app, &mut first, &flow_run).await;

    let (mut second, state) = watch_flow(&temp, &running, &flow_run).await;
    assert_eq!(state, "running");
    let opened_second = rows_by_step(&mut client, &flow_run).await;
    std::fs::write(release(&temp), b"").unwrap();
    let first_events = events_to_the_end(&mut first, early).await;
    let second_events = events_to_the_end(&mut second, Vec::new()).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let ended = rows_by_step(&mut client, &flow_run).await;

    let from_first = check_steps(&flow_run, &first_events, &opened_first, &ended);
    let from_second = check_steps(&flow_run, &second_events, &opened_second, &ended);
    for rows in [&from_first, &from_second] {
        assert_eq!(
            settled_in(rows),
            [
                ("wait", Some(StepSettled::Ran)),
                ("after", Some(StepSettled::Ran))
            ]
        );
    }
    assert_ne!(
        Some(&serde_json::to_value(&from_second[0]).unwrap()),
        opened_second.get(&from_second[0].step),
        "the second watch begins with a change after it opened"
    );
    running.stop().await;
}

/// A flow's watch that falls behind the run changes reads its run and rows again and goes on as
/// one that kept up: each row that changed once, the last before the run's end, which the
/// subscription completes with.
#[tokio::test]
async fn a_flows_watch_that_falls_behind_reads_its_rows_again() {
    use overcoil_protocol::ops::StepSettled;
    use tokio::sync::broadcast::error::TryRecvError;

    let (temp, running, mut client, mut app, flow_run) = a_held_flow().await;
    let (mut watching, _) = watch_flow(&temp, &running, &flow_run).await;
    let opened = rows_by_step(&mut client, &flow_run).await;
    let early = until_the_held_step_runs(&mut app, &mut watching, &flow_run).await;

    let mut changes = running.run_changes();
    running.overflow_run_changes(&flow_run).await;
    assert!(
        matches!(changes.try_recv(), Err(TryRecvError::Lagged(_))),
        "more changes than the broadcast keeps"
    );
    std::fs::write(release(&temp), b"").unwrap();
    let events = events_to_the_end(&mut watching, early).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let ended = rows_by_step(&mut client, &flow_run).await;
    let rows = check_steps(&flow_run, &events, &opened, &ended);
    assert_eq!(
        settled_in(&rows),
        [
            ("wait", Some(StepSettled::Ran)),
            ("after", Some(StepSettled::Ran))
        ]
    );
    assert_eq!(
        events.last().unwrap().1["reason"],
        "completed",
        "it kept up after falling behind"
    );
    running.stop().await;
}

/// A failed step under `on_failure: stop` skips every step after it and the flow fails; under
/// `continue` the next step runs and the flow says it continued past a failure.
#[tokio::test]
async fn a_failed_step_stops_the_list_unless_it_continues() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let fail_pin = child(&temp, &mut store, "fail", &shell("0002", "fail", "exit 3"));
    for (id, name, on_failure) in [(FLOW, "stops", "stop"), (OTHER_FLOW, "goes-on", "continue")] {
        let block = format!(
            "steps:\n{}{}result: [after]\n",
            step("broken", "0002", "hi", on_failure),
            step("after", "0001", "{input: word}", "stop"),
        );
        approve_flow(
            &temp,
            &mut store,
            name,
            &flow(id, name, OUTLASTING_SECONDS, &block),
            vec![say_pin.clone(), fail_pin.clone()],
            vec![grant("broken", "0002"), grant("after", "0001")],
        );
    }
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let stopped = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&stopped).await["state"], "failed");
    assert_eq!(
        settled(&temp, &stopped),
        [
            ("broken".to_owned(), "ran".to_owned(), None),
            (
                "after".to_owned(),
                "skipped".to_owned(),
                Some("stopped_by_failure".to_owned())
            ),
        ]
    );
    assert_eq!(step_runs(&temp, &stopped).len(), 1);
    // A flow's run starts no process of its own, so its history says a step failed, never that
    // no process started.
    let listed = client
        .call("history.list", json!({"kinds": ["run"]}), None)
        .await;
    assert!(listed.ok, "{:?}", listed.error);
    let listed = listed.result.unwrap();
    let entry = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["run_id"] == json!(stopped))
        .unwrap();
    assert_eq!(
        entry["summary"],
        "Run of stops failed because a step failed."
    );

    let continued = request(&temp, &running, OTHER_FLOW, "f-2").await;
    assert_eq!(client.wait_for_run(&continued).await["state"], "succeeded");
    let result = flow_result(&temp, &continued);
    assert_eq!(result["continued_past_failure"], true);
    assert_eq!(result["steps"]["broken"]["run_state"], "failed");
    assert_eq!(result["steps"]["after"]["run_state"], "succeeded");
    running.stop().await;
}

/// A step run waits in `queued` behind a run of its command outside its flow instead of being
/// refused with `already_running`, and dispatches once that run ends.
#[tokio::test]
async fn a_step_waits_behind_a_run_of_its_command_outside_the_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let block = format!("steps:\n{}", step("wait", "0003", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "waits", OUTLASTING_SECONDS, &block),
        vec![held_pin],
        vec![grant("wait", "0003")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let outside = outside.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let step_run = step_run_in(&temp, &flow_run, "wait", "queued").await;
    assert_eq!(run_state(&temp, &outside), "running");

    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &step_run), "succeeded");
    running.stop().await;
}

/// Runs outside flows and flows' step runs take the running limit's places in the order they
/// were recorded, whichever path takes them to their boundaries. With one place, held by a run
/// outside any flow: a step run recorded before a run outside its flow takes the place that run
/// frees, and the run outside waits for it; and the reverse.
#[tokio::test]
async fn a_freed_place_goes_to_the_run_recorded_first() {
    for step_first in [true, false] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
        // The step's child and the run outside each hold the place until `second` exists, so
        // the one that took it is still running when the test looks.
        let step_pin = child(
            &temp,
            &mut store,
            "inside",
            &held_on(&temp, "0004", "inside", "second"),
        );
        child(
            &temp,
            &mut store,
            "outside",
            &held_on(&temp, "0005", "outside", "second"),
        );
        let block = format!("steps:\n{}", step("only", "0004", "hi", "stop"));
        approve_flow(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "ordered", OUTLASTING_SECONDS, &block),
            vec![step_pin],
            vec![grant("only", "0004")],
        );
        drop(store);

        let limits = overcoil_runtime::gates::Limits {
            running: 1,
            ..overcoil_runtime::gates::Limits::default()
        };
        let running = start(config(
            &temp,
            HeldClock::at(NOW_MS),
            GateWaiter::new(),
            limits,
        ))
        .await
        .unwrap();
        let mut client = local(&temp, &running).await;
        let mut request_outside = async |command: &str, request_id: &str| {
            let requested = client
                .call(
                    "run.request",
                    json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                    Some(request_id),
                )
                .await;
            assert!(requested.ok, "{:?}", requested.error);
            requested.result.unwrap()["run_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let holding = request_outside("held", "o-1").await;
        watched_into(&temp, &running, &holding, "running").await;
        let (step_run, outside) = if step_first {
            let flow_run = request(&temp, &running, FLOW, "f-1").await;
            let step_run = step_run_in(&temp, &flow_run, "only", "queued").await;
            (step_run, request_outside("outside", "o-2").await)
        } else {
            let outside = request_outside("outside", "o-2").await;
            let flow_run = request(&temp, &running, FLOW, "f-1").await;
            (
                step_run_in(&temp, &flow_run, "only", "queued").await,
                outside,
            )
        };
        assert_eq!(
            run_state(&temp, &outside),
            "queued",
            "step first: {step_first}"
        );

        std::fs::write(release(&temp), b"").unwrap();
        let (first, second) = if step_first {
            (&step_run, &outside)
        } else {
            (&outside, &step_run)
        };
        watched_into(&temp, &running, first, "running").await;
        assert_eq!(
            run_state(&temp, second),
            "queued",
            "step first: {step_first}"
        );

        std::fs::write(temp.support.parent().unwrap().join("second"), b"").unwrap();
        for run_id in [first, second] {
            assert_eq!(
                client.wait_for_run(run_id).await["state"],
                "succeeded",
                "step first: {step_first}"
            );
        }
        running.stop().await;
    }
}

/// A step's run counts toward the limit of the client that requested its flow
/// (`spec/policy/decisions.md`, the running cap): at that limit it waits, though the running
/// limit has a place, another client's run recorded after it takes that place, and it starts
/// once the client's own run ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_waits_for_its_flows_clients_place_and_holds_up_no_other_client() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let step_pin = child(
        &temp,
        &mut store,
        "inside",
        &held_on(&temp, "0004", "inside", "second"),
    );
    child(
        &temp,
        &mut store,
        "outside",
        &held_on(&temp, "0005", "outside", "second"),
    );
    let block = format!("steps:\n{}", step("only", "0004", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "capped", OUTLASTING_SECONDS, &block),
        vec![step_pin],
        vec![grant("only", "0004")],
    );
    let agent = support::enroll_agent_host(&mut store, false);
    drop(store);
    let running = start(config(
        &temp,
        HeldClock::at(NOW_MS),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut client = local(&temp, &running).await;
    temp.saved_settings(
        &mut client,
        "runs:\n  at_the_same_time: 2\nclients:\n  local:\n    runs:\n      at_the_same_time: 1\n",
        |status| {
            status["runs"]["running_limit"] == 2 && status["settings"]["problems"] == json!([])
        },
    )
    .await;
    let mut other = Client::connect(&running.protocol_socket()).await;
    assert!(other.authenticate(&agent).await.ok);

    let holding = request_command(&mut client, "held", "o-1").await;
    watched_into(&temp, &running, &holding, "running").await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let step_run = step_run_in(&temp, &flow_run, "only", "queued").await;
    // The later run reaching its boundary shows the pass went over the step's run before it.
    let passed = request_command(&mut other, "outside", "a-1").await;
    other.wait_until_running(&passed).await;
    assert_eq!(run_state(&temp, &step_run), "queued");

    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&holding).await["state"], "succeeded");
    watched_into(&temp, &running, &step_run, "running").await;
    assert_eq!(run_state(&temp, &passed), "running");
    std::fs::write(temp.support.parent().unwrap().join("second"), b"").unwrap();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    assert_eq!(other.wait_for_run(&passed).await["state"], "succeeded");
    running.stop().await;
}

/// A step run waiting for a place when its flow is stopped, by its deadline or by lockdown, ends
/// as that stop ends it, whichever of the queue's ordered pass and its flow's coordinator meets
/// it first: at the deadline it is cancelled before its boundary with `stopped_by`
/// `flow_deadline`, and the flow ends `timed_out` with its deadline's stop; in lockdown the
/// integrity gate refuses it, and the flow ends `cancelled` with the lockdown as its stop. The
/// run holding the place goes on.
#[tokio::test]
async fn a_step_run_waiting_for_a_place_ends_with_its_flows_stop() {
    for lockdown in [false, true] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
        let say_pin = child(&temp, &mut store, "say", &say());
        let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
        approve_flow(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "stopped", 60, &block),
            vec![say_pin],
            vec![grant("only", "0001")],
        );
        drop(store);

        let limits = overcoil_runtime::gates::Limits {
            running: 1,
            ..overcoil_runtime::gates::Limits::default()
        };
        let clock = HeldClock::at(NOW_MS);
        let running = start(config(&temp, clock.clone(), GateWaiter::new(), limits))
            .await
            .unwrap();
        let mut client = local(&temp, &running).await;
        let mut app = app(&running).await;
        let requested = client
            .call(
                "run.request",
                json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
                Some("o-1"),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        let holding = requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        watched_into(&temp, &running, &holding, "running").await;
        let flow_run = request(&temp, &running, FLOW, "f-1").await;
        let step_run = step_run_in(&temp, &flow_run, "only", "queued").await;

        if lockdown {
            // The key goes; the next run requested verifies the chain and observes the lockdown.
            clock.advance(2_000);
            temp.keys.remove(overcoil_store::keys::KeyItem::Key);
            let refused = client
                .call(
                    "run.request",
                    json!({"command": "say", "inputs": {}, "expected_schema_digest": null}),
                    Some("locked"),
                )
                .await;
            assert_eq!(refused.error.unwrap().code, "integrity_lockdown");
            let ended = app.wait_for_run(&flow_run).await;
            assert_eq!(ended["state"], "cancelled");
            assert_eq!(
                ended["flow"]["stop"],
                json!({"cause": "lockdown", "at": to_time(NOW_MS + 2_000), "command_id": null})
            );
            assert_eq!(rejection(&temp, &step_run)["code"], "integrity_lockdown");
            assert_eq!(
                step_runs(&temp, &flow_run),
                [("only".to_owned(), "rejected".to_owned(), None)]
            );
        } else {
            clock.advance(61_000);
            let ended = client.wait_for_run(&flow_run).await;
            assert_eq!(ended["state"], "timed_out");
            let stopped_at: i64 = db(&temp)
                .query_row(
                    "SELECT deadline_stopped_at FROM flow_runs WHERE run_id = ?1",
                    [&flow_run],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(stopped_at, NOW_MS + 61_000);
            assert_eq!(
                ended["flow"]["stop"],
                json!({"cause": "deadline", "at": to_time(stopped_at), "command_id": null})
            );
            assert_eq!(
                step_runs(&temp, &flow_run),
                [(
                    "only".to_owned(),
                    "cancelled".to_owned(),
                    Some("flow_deadline".to_owned())
                )]
            );
        }
        assert_eq!(
            settled(&temp, &flow_run),
            [("only".to_owned(), "ran".to_owned(), None)],
            "lockdown: {lockdown}"
        );
        assert_eq!(
            run_state(&temp, &holding),
            "running",
            "lockdown: {lockdown}"
        );

        std::fs::write(release(&temp), b"").unwrap();
        assert_eq!(
            app.wait_for_run(&holding).await["state"],
            "succeeded",
            "lockdown: {lockdown}"
        );
        running.stop().await;
    }
}

/// No surface starts a flow without its approval in force: a flow never approved, one whose
/// child was approved again since the flow pinned it, and one whose child's file no longer has
/// the pinned digest are each refused at the flow's own gates.
#[tokio::test]
async fn a_flow_runs_only_while_its_approval_and_every_pin_hold() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    temp.write_command(
        "other",
        &flow(OTHER_FLOW, "unapproved", OUTLASTING_SECONDS, &block),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "pinned", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    // The child approved again: its generation is no longer the pinned one.
    temp.admit(
        &mut store,
        "say.md",
        &say(),
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let principal = temp.credential().principal_id;
    let refused = |run_id: &str| rejection(&temp, run_id);

    let (never, state) = running
        .request_flow(&principal, OTHER_FLOW, &inputs("hi"), "f-1")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    assert_eq!(refused(&never)["code"], "not_approved");
    assert_eq!(refused(&never)["details"]["reason"], "never_approved");

    let (changed, state) = running
        .request_flow(&principal, FLOW, &inputs("hi"), "f-2")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    assert_eq!(refused(&changed)["code"], "not_approved");
    assert_eq!(refused(&changed)["details"]["reason"], "child_changed");
    running.stop().await;

    // The flow pins the current generation again, and the child's file then changes what it
    // runs.
    let mut store = temp.open_store();
    let say_pin = ChildPin {
        generation: 2,
        ..child_pin_of(&say())
    };
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "pinned", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    drop(store);
    temp.write_command(
        "say",
        &variant(
            "0001",
            "say",
            "[\"/usr/bin/printf\", \"%s!\", {\"param\": \"word\"}]",
        ),
    );
    let running = start(temp.config()).await.unwrap();
    let (edited, state) = running
        .request_flow(&principal, FLOW, &inputs("hi"), "f-3")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    assert_eq!(
        rejection(&temp, &edited)["details"]["reason"],
        "child_changed"
    );
    running.stop().await;
}

/// Cancelling a flow's run cancels its step run in flight, skips every step it hadn't begun,
/// and ends the flow `cancelled`, whose first stop is the cancellation, at its `requested_at`.
#[tokio::test]
async fn cancelling_a_flow_stops_its_step_and_skips_the_rest() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "cancelled", OUTLASTING_SECONDS, &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0003"), grant("after", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "wait", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(cancelled.result.unwrap()["cancel"], "requested");

    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "cancelled");
    assert_eq!(
        ended["flow"]["stop"],
        json!({
            "cause": "cancellation",
            "at": ended["cancellation"]["requested_at"],
            "command_id": null
        })
    );
    assert_eq!(
        step_runs(&temp, &flow_run),
        [(
            "wait".to_owned(),
            "cancelled".to_owned(),
            Some("cancellation".to_owned())
        )]
    );
    assert_eq!(
        settled(&temp, &flow_run)[1],
        (
            "after".to_owned(),
            "skipped".to_owned(),
            Some("flow_stopped".to_owned())
        )
    );
    scratch_removed(&temp, &flow_run).await;
    running.stop().await;
}

/// A flow's deadline, kept on its own clock, stops the step run in flight, which ends
/// `timed_out`, as the flow does. Its first stop is the deadline at the instant its stop
/// committed, a second after the `deadline_at` its boundary computed, since the clock moved on
/// past it before the coordinator next read it.
#[tokio::test]
async fn a_flows_deadline_times_it_out() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let block = format!("steps:\n{}", step("wait", "0003", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "slow", 5, &block),
        vec![held_pin],
        vec![grant("wait", "0003")],
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let step_run = step_run_in(&temp, &flow_run, "wait", "running").await;
    clock.0.fetch_add(6_000, Ordering::SeqCst);

    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "timed_out");
    let stopped_at: i64 = db(&temp)
        .query_row(
            "SELECT deadline_stopped_at FROM flow_runs WHERE run_id = ?1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stopped_at, NOW_MS + 6_000);
    assert_eq!(
        ended["flow"]["stop"],
        json!({"cause": "deadline", "at": to_time(stopped_at), "command_id": null})
    );
    assert_eq!(ended["flow"]["deadline_at"], json!(to_time(NOW_MS + 5_000)));
    assert_eq!(run_state(&temp, &step_run), "timed_out");
    assert_eq!(flow_result(&temp, &flow_run)["state"], "timed_out");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A flow whose step run was running ends
/// `interrupted_unknown` with that step's run so, and nothing of it runs again; its scratch
/// folder is swept. Its first stop is that step run's, at the instant the restart ended it.
#[tokio::test]
async fn a_restart_ends_a_flow_whose_step_was_running() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "interrupted", OUTLASTING_SECONDS, &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0003"), grant("after", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "wait", "running").await;
    assert!(scratch(&temp, &flow_run).exists());
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    assert_eq!(run_state(&temp, &flow_run), "interrupted_unknown");
    assert_eq!(
        step_runs(&temp, &flow_run),
        [(
            "wait".to_owned(),
            "interrupted_unknown".to_owned(),
            Some("restart".to_owned())
        )]
    );
    let interrupted_at: i64 = db(&temp)
        .query_row(
            "SELECT r.ended_at FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
             WHERE s.flow_run_id = ?1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    let mut client = local(&temp, &running).await;
    let status = client
        .call("run.status", json!({"run_id": flow_run}), None)
        .await;
    assert!(status.ok, "{:?}", status.error);
    assert_eq!(
        status.result.unwrap()["run"]["flow"]["stop"],
        json!({"cause": "interrupted", "at": to_time(interrupted_at), "command_id": null})
    );
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["state"], "interrupted_unknown");
    assert_eq!(result["steps"]["wait"]["run_state"], "interrupted_unknown");
    assert_eq!(result["steps"]["after"]["settled"], "skipped");
    assert!(!scratch(&temp, &flow_run).exists());
    running.stop().await;
}

/// A flow whose step run was still waiting in `queued` at a restart resumes: the recovery ends
/// that run before its boundary, and the coordinator claims the step again under a new run, with
/// the flow's inputs read back from its record.
#[tokio::test]
async fn a_restart_resumes_a_flow_whose_step_waited() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let block = format!("steps:\n{}", step("wait", "0003", "{input: word}", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "resumed", OUTLASTING_SECONDS, &block),
        vec![held_pin],
        vec![grant("wait", "0003")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await
        .result
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let first = step_run_in(&temp, &flow_run, "wait", "queued").await;
    drop(client);
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    assert_eq!(run_state(&temp, &outside), "interrupted_unknown");
    assert_eq!(run_state(&temp, &first), "cancelled");
    std::fs::write(release(&temp), b"").unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let runs = step_runs(&temp, &flow_run);
    assert_eq!(
        runs,
        [
            (
                "wait".to_owned(),
                "cancelled".to_owned(),
                Some("restart".to_owned())
            ),
            ("wait".to_owned(), "succeeded".to_owned(), None),
        ]
    );
    assert_eq!(
        flow_result(&temp, &flow_run)["steps"]["wait"]["inputs"],
        json!({"word": "hi"})
    );
    running.stop().await;
}

/// `run.cancel` of a step run cancels that step through its flow: its run ends `cancelled`, the
/// step fails, and under `on_failure: stop` the steps after it are skipped.
#[tokio::test]
async fn cancelling_a_step_run_fails_its_step() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "step-cancelled", OUTLASTING_SECONDS, &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0003"), grant("after", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let step_run = step_run_in(&temp, &flow_run, "wait", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": step_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let cancelled = cancelled.result.unwrap();
    assert_eq!(cancelled["cancel"], "requested");
    assert_eq!(cancelled["before_dispatch"], false);

    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    assert_eq!(run_state(&temp, &step_run), "cancelled");
    assert_eq!(
        settled(&temp, &flow_run)[1],
        (
            "after".to_owned(),
            "skipped".to_owned(),
            Some("stopped_by_failure".to_owned())
        )
    );
    running.stop().await;
}

/// In a flow started by hand, a flow's run its approval doesn't cover and a step run its grant
/// doesn't cover each wait for the person (`spec/policy/flows.md`, gates): the app is told under
/// the run's item and then the flow's, `run.pending` shows the flow by the children it pins and
/// the step by the flow run and step that requested it, and each runs once the app confirms it.
/// `run.status` names the flow's run's `flow` from its request on, and a step run's requester as
/// the flow with its `parent`, the step its grant let through with the scope kind `mixed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_and_its_step_wait_for_the_persons_confirmation() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("granted", "0001", "{input: word}", "stop"),
        step("asked", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "asks", OUTLASTING_SECONDS, &block),
        vec![say_pin.clone()],
        vec![grant("granted", "0001"), asking("asked", "0001")],
    );
    ask_first(&mut store, FLOW);
    drop(store);

    let notifier = Arc::new(RecordingNotifier::default());
    let mut config = config(
        &temp,
        HeldClock::at(NOW_MS),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    );
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let principal = temp.credential().principal_id;
    let (flow_run, state) = running
        .request_flow(&principal, FLOW, &inputs("hey"), "f-1")
        .await
        .unwrap();
    assert_eq!(state, "awaiting_confirmation");
    assert_eq!(notifier.posted()[0].item, flow_run);
    let status = client
        .call("run.status", json!({"run_id": flow_run}), None)
        .await;
    let record = &status.result.unwrap()["run"];
    assert_eq!(record["requested_by"]["kind"], "principal");
    assert_eq!(
        record["flow"],
        json!({
            "deadline_at": null,
            "continued_past_failure": null,
            "requester_withdrawn_at": null,
            "stop": null
        })
    );
    assert!(record.get("parent").is_none());

    let listed = pending(&mut app).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].run_id, flow_run);
    assert_eq!(
        listed[0].requested_by.principal().map(|p| &p.principal_id),
        Some(&principal)
    );
    let PendingDispatch::Flow(invocation) = &listed[0].invocation else {
        panic!("a flow's run starts no process: {:?}", listed[0].invocation);
    };
    assert_eq!(invocation.timeout_seconds, u64::from(OUTLASTING_SECONDS));
    assert_eq!(invocation.children.len(), 1);
    assert_eq!(invocation.children[0].command_id, say_pin.command_id);
    assert_eq!(invocation.children[0].generation, say_pin.generation);
    assert_eq!(
        serde_json::to_value(&listed[0].inputs).unwrap(),
        json!({"word": "hey"})
    );
    answer(&mut app, &flow_run, "confirm").await;

    // The granted step runs on its own; the asked one waits under the flow's item.
    let granted = step_run_in(&temp, &flow_run, "granted", "succeeded").await;
    let asked = step_run_in(&temp, &flow_run, "asked", "awaiting_confirmation").await;
    // The item is reconciled from the rows once the evaluation that wrote them ends.
    notifier.posted_under(&format!("flow.{flow_run}")).await;
    assert_eq!(
        notifier.posted().last().unwrap().item,
        format!("flow.{flow_run}")
    );
    let listed = pending(&mut app).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].run_id, asked);
    assert_eq!(
        listed[0].requested_by,
        PendingRequester::Step(StepRequester {
            flow_run_id: flow_run.clone(),
            step: "asked".to_owned(),
            items: Vec::new(),
        })
    );
    let Some(process) = listed[0].invocation.process() else {
        panic!("a step run starts its child's process");
    };
    assert_eq!(process.executable, "/usr/bin/printf");
    let status = client
        .call("run.status", json!({"run_id": asked}), None)
        .await;
    let record = &status.result.unwrap()["run"];
    assert_eq!(
        record["requested_by"],
        json!({
            "kind": "flow",
            "principal_id": null,
            "principal_name": null,
            "principal_kind": null,
            "schedule_id": null,
            "verification_id": null
        })
    );
    assert_eq!(
        record["parent"],
        json!({
            "run_id": flow_run,
            "step": "asked",
            "items": [],
            "attempt": 1,
            "claim": 1,
            "detached": false,
            "stopped_by": null
        })
    );
    assert!(record.get("flow").is_none());
    answer(&mut app, &asked, "confirm").await;

    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["flow"]["continued_past_failure"], false);
    assert!(ended["flow"]["deadline_at"].is_string());
    let status = client
        .call("run.status", json!({"run_id": granted}), None)
        .await;
    assert_eq!(status.result.unwrap()["run"]["scope_kind"], "mixed");
    let status = client
        .call("run.status", json!({"run_id": asked}), None)
        .await;
    let record = &status.result.unwrap()["run"];
    assert_eq!(record["scope_kind"], Value::Null);
    assert_eq!(record["confirmation"]["state"], "used");
    running.stop().await;
}

/// "Keep this Mac awake while a step runs" holds the assertion while a step's process runs, and
/// releases it while the flow waits on a step that asks the person: a flow's own run starts no
/// process (`spec/policy/decisions.md`, keeping the Mac awake).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_waiting_on_the_person_keeps_no_mac_awake() {
    use overcoil_runtime::awake::PowerAssertions;
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("granted", "0001", "{input: word}", "stop"),
        step("asked", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "asks", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("granted", "0001"), asking("asked", "0001")],
    );
    drop(store);
    temp.write_settings("runs:\n  keep_mac_awake: true\n");

    let power = Arc::new(support::FakePower::default());
    let mut config = config(
        &temp,
        HeldClock::at(NOW_MS),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    );
    config.power = Arc::clone(&power) as Arc<dyn PowerAssertions>;
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let principal = temp.credential().principal_id;
    let (flow_run, state) = running
        .request_flow(&principal, FLOW, &inputs("hey"), "f-1")
        .await
        .unwrap();
    assert_eq!(state, "queued");
    step_run_in(&temp, &flow_run, "granted", "succeeded").await;
    step_run_in(&temp, &flow_run, "asked", "awaiting_confirmation").await;
    let status = client.call("runtime.status", json!({}), None).await;
    assert_eq!(
        status.result.unwrap()["keep_awake"],
        json!({"on": true, "holding": false}),
        "the flow waits on the person"
    );
    assert_eq!(
        power.counts(),
        (1, 0),
        "the granted step's process took it, and nothing holds it now"
    );
    running.stop().await;
}

/// A step run waiting for the person fails its step when the person declines it or its
/// confirmation expires, and is cancelled with `stopped_by` `flow_stopped` when its flow stops
/// meanwhile; a flow's own run the person declines never starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_step_fails_when_declined_or_expired_and_ends_when_its_flow_stops() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let noop_pin = child(&temp, &mut store, "noop", &shell("0002", "noop", "exit 0"));
    let later_pin = child(
        &temp,
        &mut store,
        "later",
        &shell("0003", "later", "exit 0"),
    );
    approve_flow(
        &temp,
        &mut store,
        "declined",
        &flow(
            FLOW,
            "declined",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", step("asked", "0001", "hi", "stop")),
        ),
        vec![say_pin.clone()],
        vec![asking("asked", "0001")],
    );
    let block = format!(
        "steps:\n{}{}",
        step("asked", "0002", "hi", "stop"),
        step("later", "0003", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "stopped",
        &flow(OTHER_FLOW, "stopped", OUTLASTING_SECONDS, &block),
        vec![noop_pin, later_pin],
        vec![asking("asked", "0002"), grant("later", "0003")],
    );
    let block = format!("steps:\n{}", step("asked", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "idle",
        &flow(IDLE_FLOW, "idle", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("asked", "0001")],
    );
    ask_first(&mut store, IDLE_FLOW);
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let running = start(config(
        &temp,
        clock.clone(),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;

    // Declined: the step fails, and so does the flow.
    let declined = request(&temp, &running, FLOW, "f-1").await;
    let asked = step_run_in(&temp, &declined, "asked", "awaiting_confirmation").await;
    assert_eq!(
        answer(&mut app, &asked, "decline").await["state"],
        "rejected"
    );
    assert_eq!(client.wait_for_run(&declined).await["state"], "failed");
    assert_eq!(rejection(&temp, &asked)["code"], "confirmation_declined");

    // Expired: past its lifetime the confirmation ends, and the step fails.
    let expired = request(&temp, &running, FLOW, "f-2").await;
    let asked = step_run_in(&temp, &expired, "asked", "awaiting_confirmation").await;
    clock.advance(overcoil_runtime::CONFIRMATION_LIFETIME_MS + 1);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(client.wait_for_run(&expired).await["state"], "failed");
    assert_eq!(rejection(&temp, &asked)["code"], "confirmation_expired");

    // Stopped: a disable of another child the flow pins stops it, and its waiting step run is
    // cancelled before its boundary with the stop recorded; the later step is skipped.
    let stopped = request(&temp, &running, OTHER_FLOW, "f-3").await;
    let asked = step_run_in(&temp, &stopped, "asked", "awaiting_confirmation").await;
    let disabled = app
        .call(
            "decision.disable_command",
            json!({"command_id": child_id("0003"), "disabled": true, "presence": null}),
            None,
        )
        .await;
    assert!(disabled.ok, "{:?}", disabled.error);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(client.wait_for_run(&stopped).await["state"], "cancelled");
    assert_eq!(
        step_runs(&temp, &stopped),
        [(
            "asked".to_owned(),
            "cancelled".to_owned(),
            Some("flow_stopped".to_owned())
        )]
    );
    assert_eq!(run_state(&temp, &asked), "cancelled");
    assert_eq!(
        settled(&temp, &stopped)[1],
        (
            "later".to_owned(),
            "skipped".to_owned(),
            Some("flow_stopped".to_owned())
        )
    );

    // A flow's own run the person declines ends before its boundary, and no step of it begins.
    let (idle, state) = running
        .request_flow(
            &temp.credential().principal_id,
            IDLE_FLOW,
            &inputs("hi"),
            "f-4",
        )
        .await
        .unwrap();
    assert_eq!(state, "awaiting_confirmation");
    answer(&mut app, &idle, "decline").await;
    assert_eq!(run_state(&temp, &idle), "rejected");
    assert_eq!(rejection(&temp, &idle)["code"], "confirmation_declined");
    assert!(step_runs(&temp, &idle).is_empty());
    running.stop().await;
}

/// A flow's own run waiting for the person is prepared again as its boundary would prepare it
/// each time the runtime looks (`spec/policy/decisions.md`, when a confirmation ends without an
/// answer): a child it pins approved again since invalidates its confirmation and rejects it, its
/// requester revoked cancels it before its boundary, and past its lifetime its confirmation
/// expires. Nothing of any of them starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_flows_run_ends_when_what_it_was_prepared_from_changes() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    enroll_agent(&mut store);
    for (id, name, suffix, child_name, child_bytes) in [
        (FLOW, "reapproved", "0001", "say", say()),
        (
            OTHER_FLOW,
            "revoked",
            "0002",
            "noop",
            shell("0002", "noop", "exit 0"),
        ),
        (
            IDLE_FLOW,
            "expired",
            "0003",
            "later",
            shell("0003", "later", "exit 0"),
        ),
    ] {
        let pin = child(&temp, &mut store, child_name, &child_bytes);
        let block = format!("steps:\n{}", step("only", suffix, "hi", "stop"));
        approve_flow(
            &temp,
            &mut store,
            name,
            &flow(id, name, OUTLASTING_SECONDS, &block),
            vec![pin],
            vec![grant("only", suffix)],
        );
        ask_first(&mut store, id);
    }
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let running = start(config(
        &temp,
        clock.clone(),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut app = app(&running).await;
    let principal = temp.credential().principal_id;

    // A child the flow pins approved again: the boundary would refuse the flow's run.
    let reapproved = waiting(&running, &principal, FLOW, "f-1").await;
    temp.admit(
        &mut temp.open_store(),
        "say.md",
        &say(),
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(run_state(&temp, &reapproved), "rejected");
    assert_eq!(
        rejection(&temp, &reapproved)["code"],
        "confirmation_expired"
    );
    assert_eq!(confirmation_state(&temp, &reapproved), "invalidated");

    // The requester revoked: the caller gate cancels the flow's run before its boundary.
    let revoked = waiting(&running, AGENT, OTHER_FLOW, "f-2").await;
    let answered = app
        .call(
            "decision.revoke_client",
            json!({"principal_id": AGENT, "running_flows": null}),
            None,
        )
        .await;
    assert!(answered.ok, "{:?}", answered.error);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(run_state(&temp, &revoked), "cancelled");
    assert_eq!(confirmation_state(&temp, &revoked), "invalidated");

    // Past its lifetime, the confirmation expires.
    let expired = waiting(&running, &principal, IDLE_FLOW, "f-3").await;
    clock.advance(overcoil_runtime::CONFIRMATION_LIFETIME_MS + 1);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(run_state(&temp, &expired), "rejected");
    assert_eq!(rejection(&temp, &expired)["code"], "confirmation_expired");
    assert_eq!(confirmation_state(&temp, &expired), "expired");

    for run_id in [&reapproved, &revoked, &expired] {
        assert!(step_runs(&temp, run_id).is_empty());
    }
    running.stop().await;
}

/// A request of a flow ends a confirmation past its lifetime first, as `run.request` of a command
/// does, so the flow's earlier run waiting on it holds no slot: the new run waits for the person
/// instead of being refused with `already_running`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flows_request_ends_an_expired_confirmation_first() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = child(
        &temp,
        &mut store,
        "later",
        &shell("0003", "later", "exit 0"),
    );
    let block = format!("steps:\n{}", step("only", "0003", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "expired",
        &flow(IDLE_FLOW, "expired", OUTLASTING_SECONDS, &block),
        vec![pin],
        vec![grant("only", "0003")],
    );
    ask_first(&mut store, IDLE_FLOW);
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let running = start(config(
        &temp,
        clock.clone(),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let principal = temp.credential().principal_id;
    let first = waiting(&running, &principal, IDLE_FLOW, "f-1").await;
    clock.advance(overcoil_runtime::CONFIRMATION_LIFETIME_MS + 1);
    let second = waiting(&running, &principal, IDLE_FLOW, "f-2").await;
    assert_ne!(first, second);
    assert_eq!(run_state(&temp, &first), "rejected");
    assert_eq!(rejection(&temp, &first)["code"], "confirmation_expired");
    assert_eq!(confirmation_state(&temp, &first), "expired");
    running.stop().await;
}

/// A step run waiting for the person whose own child is disabled, or approved again, is refused
/// by a gate ahead of the flow-run caller gate (`spec/policy/gates.json`), so its confirmation is
/// invalidated and the run rejected with `confirmation_expired`, not cancelled with its flow's
/// stop, and its step fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_step_its_own_child_no_longer_admits_is_rejected() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let noop = shell("0002", "noop", "exit 0");
    let noop_pin = child(&temp, &mut store, "noop", &noop);
    for (id, name, suffix, pin) in [
        (FLOW, "disabled", "0001", say_pin),
        (OTHER_FLOW, "reapproved", "0002", noop_pin),
    ] {
        let block = format!("steps:\n{}", step("asked", suffix, "hi", "stop"));
        approve_flow(
            &temp,
            &mut store,
            name,
            &flow(id, name, OUTLASTING_SECONDS, &block),
            vec![pin],
            vec![asking("asked", suffix)],
        );
    }
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let check = |flow_run: &str, asked: &str| {
        assert_eq!(run_state(&temp, asked), "rejected", "{asked}");
        assert_eq!(rejection(&temp, asked)["code"], "confirmation_expired");
        assert_eq!(confirmation_state(&temp, asked), "invalidated");
        assert_eq!(
            step_runs(&temp, flow_run),
            [("asked".to_owned(), "rejected".to_owned(), None)]
        );
        assert_eq!(
            settled(&temp, flow_run),
            [("asked".to_owned(), "ran".to_owned(), None)]
        );
    };

    let disabled = request(&temp, &running, FLOW, "f-1").await;
    let asked = step_run_in(&temp, &disabled, "asked", "awaiting_confirmation").await;
    let answered = app
        .call(
            "decision.disable_command",
            json!({"command_id": child_id("0001"), "disabled": true, "presence": null}),
            None,
        )
        .await;
    assert!(answered.ok, "{:?}", answered.error);
    assert!(pending(&mut app).await.is_empty());
    client.wait_for_run(&disabled).await;
    check(&disabled, &asked);

    let reapproved = request(&temp, &running, OTHER_FLOW, "f-2").await;
    let asked = step_run_in(&temp, &reapproved, "asked", "awaiting_confirmation").await;
    temp.admit(
        &mut temp.open_store(),
        "noop.md",
        &noop,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    assert!(pending(&mut app).await.is_empty());
    client.wait_for_run(&reapproved).await;
    check(&reapproved, &asked);
    running.stop().await;
}

/// A step run waiting for the person when its flow's deadline passes is cancelled before its
/// boundary with `stopped_by` `flow_deadline`, whether the expire transaction or the deadline's
/// own transaction reaches it first, and the flow ends `timed_out`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_step_ends_at_its_flows_deadline() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("asked", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "deadline", 60, &block),
        vec![say_pin],
        vec![asking("asked", "0001")],
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let running = start(config(
        &temp,
        clock.clone(),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let asked = step_run_in(&temp, &flow_run, "asked", "awaiting_confirmation").await;
    clock.advance(61_000);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "timed_out");
    assert_eq!(run_state(&temp, &asked), "cancelled");
    assert_eq!(confirmation_state(&temp, &asked), "invalidated");
    assert_eq!(
        step_runs(&temp, &flow_run),
        [(
            "asked".to_owned(),
            "cancelled".to_owned(),
            Some("flow_deadline".to_owned())
        )]
    );
    running.stop().await;
}

/// A flow's own run waiting for the person whose request's inputs the runtime no longer holds,
/// which no restart keeps, can't be prepared again, so its confirmation is invalidated and the run
/// rejected; it is never prepared as a run of a version 1 command.
#[tokio::test]
async fn a_waiting_flows_run_without_its_inputs_is_rejected() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    let bytes = flow(FLOW, "held", OUTLASTING_SECONDS, &block);
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &bytes,
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    ask_first(&mut store, FLOW);
    drop(store);

    let running = start(config(
        &temp,
        HeldClock::at(NOW_MS),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut app = app(&running).await;
    // The run is recorded waiting by the store's own request transaction, so the runtime holds
    // none of its inputs.
    let Some(Document::V2(parsed)) = parse_document(&bytes).document else {
        panic!("the flow is valid");
    };
    let document = Document::V2(parsed);
    let principal = temp.credential().principal_id;
    let flow_run = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    temp.open_store()
        .request_run(
            &overcoil_store::runs::Request {
                principal_id: principal.clone(),
                request_id: "f-1".to_owned(),
                op: "run.request".to_owned(),
                params_digest: "0".repeat(64),
                submitted_at: NOW_MS,
            },
            &overcoil_store::runs::NewRun {
                run_id: flow_run.to_owned(),
                command_id: FLOW.to_owned(),
                root_id: temp.root_id.clone(),
                path: "flow.md".to_owned(),
                name: "held".to_owned(),
                title: None,
                principal_id: principal,
                request_id: "f-1".to_owned(),
                requested_at: NOW_MS,
                full_file_revision: overcoil_format::full_file_revision(&bytes),
                executable_digest: document.executable_digest(),
                schema_digest: document.schema_digest(),
                inputs_json: r#"{"word":"hi"}"#.to_owned(),
                flow: true,
            },
            |_| {
                overcoil_store::runs::RequestDecision::AwaitingConfirmation(
                    overcoil_store::runs::NewConfirmation {
                        confirmation_id: "cfm_01j8x3n1b3c5d7e9f1g3h5j7m1".to_owned(),
                        fingerprint: "f".repeat(64),
                        policy: overcoil_store::invocation::ConfirmationPolicy::Confirm,
                        target_json: "null".to_owned(),
                        created_at: NOW_MS,
                        expires_at: NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS,
                    },
                )
            },
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(run_state(&temp, flow_run), "rejected");
    assert_eq!(rejection(&temp, flow_run)["code"], "confirmation_expired");
    assert_eq!(confirmation_state(&temp, flow_run), "invalidated");
    running.stop().await;
}

/// `run.status` says whether a run is a flow's own run from what the run recorded at its request,
/// never from the file that holds its command now (`spec/protocol/operations.md`, where a run
/// came from): a run of a version 1 command whose file later holds a flow with its ID carries no
/// `flow`, and a flow's run its request rejected keeps `flow` after its file is gone.
#[tokio::test]
async fn a_runs_record_says_whether_it_is_a_flows_from_its_request() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "say", &say());
    child(&temp, &mut store, "noop", &shell("0002", "noop", "exit 0"));
    let block = format!("steps:\n{}", step("only", "0002", "hi", "stop"));
    temp.write_command(
        "unapproved",
        &flow(FLOW, "unapproved", OUTLASTING_SECONDS, &block),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let plain = client
        .call(
            "run.request",
            json!({"command": "say", "inputs": {"word": "hi"}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await;
    assert!(plain.ok, "{:?}", plain.error);
    let plain = plain.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    assert_eq!(client.wait_for_run(&plain).await["state"], "succeeded");
    let (rejected, state) = running
        .request_flow(&temp.credential().principal_id, FLOW, &inputs("hi"), "f-1")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    running.stop().await;

    // The command's file now holds a flow with its ID, and the flow's file is gone.
    temp.write_command(
        "say",
        &flow(&child_id("0001"), "say", OUTLASTING_SECONDS, &block),
    );
    std::fs::remove_file(temp.root.join("unapproved.md")).unwrap();
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let record = |result: Option<Map<String, Value>>| result.unwrap()["run"].clone();
    let status = client
        .call("run.status", json!({"run_id": plain}), None)
        .await;
    assert!(record(status.result).get("flow").is_none());
    let status = client
        .call("run.status", json!({"run_id": rejected}), None)
        .await;
    assert_eq!(
        record(status.result)["flow"],
        json!({
            "deadline_at": null,
            "continued_past_failure": null,
            "requester_withdrawn_at": null,
            "stop": null
        })
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a process a step started can't open a session of its own, so no step
/// requests a run from inside its flow.
#[tokio::test]
async fn a_process_inside_a_step_is_refused_a_session() {
    const PERL_CLIENT: &str = "use IO::Socket::UNIX; \
        my ($socket, $hello, $go) = @ARGV; \
        select(undef, undef, undef, 0.05) until -e $go; \
        my $s = IO::Socket::UNIX->new(Peer => $socket) or die qq{connect: $!}; \
        print $s pack(q{N}, length $hello) . $hello; \
        read($s, my $head, 4) == 4 or die q{no answer}; \
        read($s, my $body, unpack(q{N}, $head)); \
        open(my $out, q{>}, $go . q{.answer}) or die; print $out $body;";
    let temp = Temp::new();
    let go = temp.support.parent().unwrap().join("go");
    let socket = overcoil_runtime::support::Paths::under(&temp.support).protocol_socket;
    let hello = json!({
        "protocol": 1,
        "type": "request",
        "id": "1",
        "op": "session.hello",
        "params": {
            "versions": [1],
            "client": {"kind": "cli", "name": null, "version": "0"},
            "caller": {"run_context": null},
        },
    })
    .to_string();
    let argv = serde_json::to_string(&json!([
        "/usr/bin/perl",
        "-e",
        PERL_CLIENT,
        socket.to_string_lossy(),
        hello,
        go.to_string_lossy(),
    ]))
    .unwrap();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let inside_pin = child(
        &temp,
        &mut store,
        "inside",
        &outlasting(variant("0004", "inside", &argv)),
    );
    let block = format!("steps:\n{}", step("inside", "0004", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "nested", OUTLASTING_SECONDS, &block),
        vec![inside_pin],
        vec![grant("inside", "0004")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    // The step's run is past its start before its process connects, so the runtime has recorded
    // the process the connection comes from.
    step_run_in(&temp, &flow_run, "inside", "running").await;
    std::fs::write(&go, b"").unwrap();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let answer: Value =
        serde_json::from_slice(&std::fs::read(go.with_extension("answer")).unwrap()).unwrap();
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["code"], "nested_runs_unsupported");
    running.stop().await;
}

/// A step grant runs a step only while it lies within its child's policy in force: the same
/// policy or a stricter one, a scope that covers nothing the child's doesn't, and the child's
/// target. A mixed scope covers bound inputs only when every one is named, the `exact` ones
/// with their saved values.
#[test]
fn a_step_grant_lies_within_its_child_and_covers_what_it_names() {
    use overcoil_engine::bind::{Bound, BoundInput, Value as InputValue};
    use overcoil_runtime::gates::{covers_mixed, lies_within};
    use overcoil_store::invocation::BoundValue;

    let any_valid = grant("step", "0001");
    let mut exact = any_valid.clone();
    let mut saved = BoundInputs::new();
    saved.insert("word".to_owned(), BoundValue::Text("hi".to_owned()));
    exact.scope = Some(MixedScope {
        any_valid: Vec::new(),
        exact: saved.clone(),
        kind: MixedKind::Mixed,
    });
    let mut confirming = any_valid.clone();
    confirming.policy = Policy::Confirm;
    confirming.scope = None;

    assert!(lies_within(
        &any_valid,
        &Policy::AllowScoped,
        Some(&Scope::AnyValid),
        None
    ));
    assert!(!lies_within(
        &any_valid,
        &Policy::AllowScoped,
        Some(&Scope::Exact {
            inputs: saved.clone()
        }),
        None
    ));
    assert!(lies_within(
        &exact,
        &Policy::AllowScoped,
        Some(&Scope::Exact { inputs: saved }),
        None
    ));
    assert!(lies_within(
        &confirming,
        &Policy::AllowScoped,
        Some(&Scope::AnyValid),
        None
    ));
    assert!(!lies_within(&any_valid, &Policy::Confirm, None, None));

    let bound = |word: &str| -> Bound {
        [(
            "word".to_owned(),
            BoundInput {
                value: InputValue::Text(word.to_owned()),
                sensitive: false,
                defaulted: false,
            },
        )]
        .into_iter()
        .collect()
    };
    let scope_of = |grant: &StepGrant| grant.scope.clone().unwrap();
    assert!(covers_mixed(
        &scope_of(&any_valid),
        &bound("anything"),
        "c",
        &[0; 32]
    ));
    assert!(covers_mixed(&scope_of(&exact), &bound("hi"), "c", &[0; 32]));
    assert!(!covers_mixed(
        &scope_of(&exact),
        &bound("bye"),
        "c",
        &[0; 32]
    ));
    let mut extra = bound("hi");
    extra.insert(
        "count".to_owned(),
        BoundInput {
            value: InputValue::Integer(2),
            sensitive: false,
            defaulted: true,
        },
    );
    assert!(!covers_mixed(&scope_of(&any_valid), &extra, "c", &[0; 32]));
}

#[cfg(test)]
mod harness {
    use super::*;

    use overcoil_protocol::credential::Credential;
    use overcoil_protocol::ops::{Capability, ClientKind};
    use overcoil_runtime::clock::Clock;
    use overcoil_runtime::gates::Limits;
    use overcoil_runtime::serve::Config;
    use overcoil_store::policy::ClientEnrollment;
    use overcoil_store::runs::PrincipalRow;

    /// An enrolled `mcp` agent that reads and cancels only its own runs.
    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7ma";
    const AGENT_KEY: [u8; 32] = [9; 32];
    const AGENT_ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7ma";

    pub fn enroll_agent(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "agent".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Agent".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: AGENT_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![
                        Capability::CatalogueRead,
                        Capability::RunsRequest,
                        Capability::RunsObserveOwn,
                        Capability::RunsCancelOwn,
                    ],
                    client_kind: ClientKind::Mcp,
                    enrollment_id: AGENT_ENROLLMENT.to_owned(),
                    name: "agent".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    pub async fn agent(running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        let credential = Credential {
            overcoil_credential: 1,
            principal_id: AGENT.to_owned(),
            name: "agent".to_owned(),
            key: overcoil_runtime::base64::encode_url(&AGENT_KEY),
            enrollment_id: AGENT_ENROLLMENT.to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        };
        let authenticated = client.authenticate(&credential).await;
        assert!(authenticated.ok, "{:?}", authenticated.error);
        client
    }

    /// The app, on the approval endpoint, which the accepting verifier lets through.
    pub async fn app(running: &Running) -> Client {
        let mut client = Client::connect(&running.approval_socket()).await;
        assert!(client.hello().await.ok);
        client
    }

    /// Holds the flow's run `FLOW` at its boundary: every read of `clock` waits while a run of it
    /// is `queued`, the executor's included, until the test releases the hold or drops it.
    pub fn hold_flows_at_their_boundary(clock: &Arc<HeldClock>, temp: &Temp) -> Hold {
        clock.hold_while_queued(temp, FLOW)
    }

    /// Waits until the waiter was armed with a deadline `armed` accepts, within [`BOUND`].
    pub async fn armed_with(waiter: &GateWaiter, armed: impl FnMut(&Vec<i64>) -> bool) {
        let mut receiver = waiter.armed();
        tokio::time::timeout(BOUND, receiver.wait_for(armed))
            .await
            .expect("the scheduler armed its waiter")
            .unwrap();
    }

    pub fn config(
        temp: &Temp,
        clock: Arc<dyn Clock>,
        waiter: Arc<GateWaiter>,
        limits: Limits,
    ) -> Config {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock);
        config.waiter = waiter;
        config.limits = limits;
        config
    }

    /// The gate a refusal's code belongs to, or the boundary check, as `spec/policy/gates.json`
    /// names them.
    pub fn gate_or_check(code: &str) -> Option<String> {
        overcoil_runtime::gates::gate_of(code).or_else(|| {
            overcoil_fixtures::spec_json("policy/gates.json").unwrap()["boundary_checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|check| check["code"] == code)
                .and_then(|check| check["check"].as_str())
                .map(str::to_owned)
        })
    }

    /// A case's world: its base with its edits applied, as `flow-gates.json` builds one.
    pub fn world(manifest: &overcoil_fixtures::Manifest, input: &Value) -> Value {
        let named = &input["world"];
        let mut built = manifest.document["worlds"][named["base"].as_str().unwrap()].clone();
        for edit in named["edits"].as_array().unwrap() {
            overcoil_fixtures::set_pointer(
                &mut built,
                edit["set"].as_str().unwrap(),
                edit["value"].clone(),
            )
            .unwrap();
        }
        built
    }
}

use harness::*;

#[cfg(test)]
mod drivers {
    use super::*;

    /// The cases of `spec/policy/fixtures/flow-gates.json` no test drives, each with why.
    pub const GATE_CASES_NOT_DRIVEN: &[(&str, &str)] = &[];

    /// The `flow-gates.json` cases another file drives, each in a world of its own:
    /// `tests/it/flow_control.rs` the first four, and `tests/it/scheduled_flows.rs` those whose run
    /// is unattended, which a schedule requests; `tests/it/several_runs.rs` the two of another run
    /// of a flow; `tests/it/flow_low_edits.rs` the last, whose runtime runs commands without
    /// approval.
    pub const GATE_CASES_DRIVEN_APART: &[&str] = &[
        "a-clean-up-step-after-a-cancellation",
        "a-clean-up-step-after-a-revocation",
        "a-run-of-the-same-command-inside-the-flow",
        "an-exclusive-name-held",
        "a-run-inside-another-run-of-a-flow-that-allows-several",
        "a-run-inside-another-run-of-a-flow-that-runs-one-at-a-time",
        "an-unattended-run-of-a-flow-that-cant-run-unattended",
        "a-removal-with-no-choice-stops-the-flow",
        "a-later-stop-ends-a-flow-let-finish",
        "a-clean-up-step-after-the-schedule-paused",
        "an-unattended-step-the-scope-does-not-cover",
        "a-low-risk-child-edited-on-disk",
    ];

    /// The `flow-gates.json` case a test of its own drives, since its world takes a second flow.
    pub const QUEUE_FULL_CASE: &str = "the-queue-full";

    /// What a case of `flow-gates.json` expects: its outcome, and for a refusal its code and reason,
    /// with the gate or boundary check the code belongs to.
    pub fn expect_refusal(case: &str, refusal: &Value, expected: &Value) {
        let code = refusal["code"].as_str().unwrap_or_default();
        assert_eq!(code, expected["code"], "{case}: {refusal}");
        assert_eq!(
            refusal["details"]["reason"], expected["reason"],
            "{case}: {refusal}"
        );
        assert_eq!(
            gate_or_check(code).as_deref(),
            expected["gate"].as_str(),
            "{case}"
        );
    }

    /// The flow's boundary world of `flow-gates.json`: a flow pinning `list` and `notify`, requested
    /// by the agent, with each change the case's world names made while its run waits at its
    /// boundary, so the `flow.dispatch` transaction is what reads it. A composition error is the one
    /// change made before the runtime starts, since the catalogue the composition is read from takes
    /// a child's declarations when the runtime reads its roots; the request's gates, the same as the
    /// boundary's, give its outcome.
    pub async fn drive_flow_boundary(case: &str, world: &Value, expected: &Value) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_agent(&mut store);
        // The world's `list` and `notify` steps, each calling a child of its own.
        let children = [
            ("say", "0001", say()),
            ("notify", "0002", shell("0002", "notify", "exit 0")),
        ];
        let mut pins = Vec::new();
        for (name, _, bytes) in &children {
            pins.push(child(&temp, &mut store, name, bytes));
        }
        let block = format!(
            "steps:\n{}{}",
            step("list", "0001", "hi", "stop"),
            step("notify", "0002", "hi", "stop"),
        );
        approve_flow_with(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "pinned", OUTLASTING_SECONDS, &block),
            pins,
            vec![grant("list", "0001"), grant("notify", "0002")],
            world["flow"]["can_run_unattended"] == true,
        );
        drop(store);
        if world["flow"]["composition_errors"] == true {
            // The child of `list` now takes an integer, which the flow's literal doesn't fit.
            let retyped = String::from_utf8(say()).unwrap().replace(
                "    type: text\n    default: hello\n",
                "    type: integer\n    default: 3\n",
            );
            temp.write_command("say", retyped.as_bytes());
        }

        let clock = HeldClock::at(NOW_MS);
        let running = start(config(
            &temp,
            clock.clone(),
            GateWaiter::new(),
            overcoil_runtime::gates::Limits::default(),
        ))
        .await
        .unwrap();
        let mut app = app(&running).await;
        let mut local = local(&temp, &running).await;
        let held = hold_flows_at_their_boundary(&clock, &temp);
        let (flow_run, state) = running
            .request_flow(AGENT, FLOW, &inputs("hi"), "f-1")
            .await
            .unwrap();
        if state == "rejected" {
            held.release();
            assert_eq!(expected["outcome"], "reject", "{case}");
            expect_refusal(case, &rejection(&temp, &flow_run), expected);
            running.stop().await;
            return;
        }
        assert_eq!(state, "queued", "{case}");

        for (index, child_world) in world["children"].as_array().unwrap().iter().enumerate() {
            let (name, suffix, bytes) = &children[index];
            if child_world["current_generation"] != child_world["pinned_generation"] {
                temp.admit(
                    &mut temp.open_store(),
                    &format!("{name}.md"),
                    bytes,
                    Policy::AllowScoped,
                    Some(Scope::AnyValid),
                );
            }
            if child_world["revoked"] == true {
                temp.open_store()
                    .append(
                        Payload::Revocation(overcoil_store::policy::Revocation {
                            capability: None,
                            command_id: Some(child_id(suffix)),
                            generation: Some(1),
                            output_folder_id: None,
                            principal_id: None,
                            root_id: None,
                            running_flows: None,
                            schedule_id: None,
                            subject: overcoil_store::policy::RevocationSubject::Admission,
                        }),
                        NOW_MS,
                    )
                    .unwrap();
            }
            if child_world["file_has_pinned_digest"] == false {
                temp.write_command(name, &shell(suffix, name, "exit 1"));
            }
            if child_world["disabled"] == true {
                let disabled = app
                    .call(
                        "decision.disable_command",
                        json!({"command_id": child_id(suffix), "disabled": true, "presence": null}),
                        None,
                    )
                    .await;
                assert!(disabled.ok, "{case}: {:?}", disabled.error);
            }
        }
        for withdrawal in world["requester_withdrawn_before_this_boundary"]
            .as_array()
            .unwrap()
        {
            assert_eq!(withdrawal["by"], "revoke_client", "{case}");
            let revoked = app
                .call(
                    "decision.revoke_client",
                    json!({"principal_id": AGENT, "running_flows": withdrawal["running_flows"]}),
                    None,
                )
                .await;
            assert!(revoked.ok, "{case}: {:?}", revoked.error);
        }
        held.release();

        let ended = local.wait_for_run(&flow_run).await;
        match expected["outcome"].as_str().unwrap() {
            "dispatch" => assert_eq!(ended["state"], "succeeded", "{case}: {ended:?}"),
            "cancel" => {
                assert_eq!(ended["state"], "cancelled", "{case}: {ended:?}");
                assert!(step_runs(&temp, &flow_run).is_empty(), "{case}");
            }
            "reject" => {
                assert_eq!(ended["state"], "rejected", "{case}: {ended:?}");
                expect_refusal(case, &rejection(&temp, &flow_run), expected);
            }
            other => panic!("{case}: no flow's run ends {other}"),
        }
        running.stop().await;
    }

    /// A step's boundary world of `flow-gates.json`: the flow's step `target` waits in `queued`
    /// behind a run of its child outside the flow, which holds until the release file exists; the
    /// change the case's world names is made then, so the `step.dispatch` transaction is what reads
    /// it, and the release lets the step reach its boundary.
    pub async fn drive_step_boundary(case: &str, world: &Value, expected: &Value) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_agent(&mut store);
        let target = held(&temp, "0003", "held");
        // A grant outside its child: the child's own approval asks first, which no
        // `allow_scoped` grant lies within, so the step runs under the child's policy.
        let asks = world["grant"]["lies_within"] == false;
        let target_pin = if asks {
            child_under(&temp, &mut store, "held", &target, Policy::Confirm, None)
        } else {
            child(&temp, &mut store, "held", &target)
        };
        let other_pin = child(&temp, &mut store, "say", &say());
        let block = format!(
            "steps:\n{}{}",
            step("target", "0003", "hi", "stop"),
            step("later", "0001", "hi", "stop"),
        );
        approve_flow(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "steps", 60, &block),
            vec![target_pin, other_pin],
            vec![grant("target", "0003"), grant("later", "0001")],
        );
        drop(store);

        let clock = HeldClock::at(NOW_MS);
        let running = start(config(
            &temp,
            clock.clone(),
            GateWaiter::new(),
            overcoil_runtime::gates::Limits::default(),
        ))
        .await
        .unwrap();
        let mut app = app(&running).await;
        let mut local = local(&temp, &running).await;
        let outside = local
            .call(
                "run.request",
                json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
                Some("o-1"),
            )
            .await;
        assert!(outside.ok, "{case}: {:?}", outside.error);
        let (flow_run, state) = running
            .request_flow(AGENT, FLOW, &inputs("hi"), "f-1")
            .await
            .unwrap();
        assert_eq!(state, "queued", "{case}");
        if asks {
            // The step waits for the person, who confirms it and the run outside the flow.
            assert_eq!(world["confirmation_used"], true, "{case}");
            let step_run = step_run_in(&temp, &flow_run, "target", "awaiting_confirmation").await;
            let outside = outside.result.as_ref().unwrap()["run_id"]
                .as_str()
                .unwrap()
                .to_owned();
            for waiting in [&outside, &step_run] {
                answer(&mut app, waiting, "confirm").await;
            }
        }
        let step_run = step_run_in(&temp, &flow_run, "target", "queued").await;

        if world["child"]["file_on_disk_changed_since_capture"] == true {
            temp.write_command("held", &shell("0003", "held", "exit 1"));
        }
        if world["child"]["current_generation"] != world["child"]["pinned_generation"] {
            temp.admit(
                &mut temp.open_store(),
                "held.md",
                &target,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
        if world["other_children"]["disabled"] == true {
            let disabled = app
                .call(
                    "decision.disable_command",
                    json!({"command_id": child_id("0001"), "disabled": true, "presence": null}),
                    None,
                )
                .await;
            assert!(disabled.ok, "{case}: {:?}", disabled.error);
        }
        for withdrawal in world["requester_withdrawn_since_the_flows_boundary"]
            .as_array()
            .unwrap()
        {
            assert_eq!(withdrawal["by"], "revoke_client", "{case}");
            let revoked = app
                .call(
                    "decision.revoke_client",
                    json!({"principal_id": AGENT, "running_flows": withdrawal["running_flows"]}),
                    None,
                )
                .await;
            assert!(revoked.ok, "{case}: {:?}", revoked.error);
        }
        match world["flow"]["stopped_by"].as_str() {
            Some("cancellation") => {
                let cancelled = local
                    .call("run.cancel", json!({"run_id": flow_run}), None)
                    .await;
                assert!(cancelled.ok, "{case}: {:?}", cancelled.error);
            }
            Some("deadline") => clock.advance(61_000),
            _ => {}
        }
        if world["lockdown"] == true {
            temp.keys.remove(overcoil_store::keys::KeyItem::Key);
        }
        if expected["outcome"] == "queue" {
            assert_eq!(expected["gate"], "conflict", "{case}");
            assert_eq!(run_state(&temp, &step_run), "queued", "{case}");
        }
        std::fs::write(release(&temp), b"").unwrap();

        match expected["outcome"].as_str().unwrap() {
            "dispatch" | "queue" => {
                step_run_in(&temp, &flow_run, "target", "succeeded").await;
                let used: Option<String> = db(&temp)
                    .query_row(
                        "SELECT state FROM confirmations WHERE run_id = ?1",
                        [&step_run],
                        |row| row.get(0),
                    )
                    .ok();
                let confirmed = world["confirmation_used"] == true;
                assert_eq!(used.as_deref(), confirmed.then_some("used"), "{case}");
            }
            "cancel" => {
                step_run_in(&temp, &flow_run, "target", "cancelled").await;
                let stopped_by = &step_runs(&temp, &flow_run)[0].2;
                let by = if world["flow"]["stopped_by"] == "deadline" {
                    "flow_deadline"
                } else if world["flow"]["stopped_by"] == "cancellation" {
                    "cancellation"
                } else {
                    "flow_stopped"
                };
                assert_eq!(stopped_by.as_deref(), Some(by), "{case}");
            }
            "reject" => {
                step_run_in(&temp, &flow_run, "target", "rejected").await;
                expect_refusal(case, &rejection(&temp, &step_run), expected);
            }
            other => panic!("{case}: no step run ends {other}"),
        }
        running.stop().await;
    }

    /// The cases of `spec/policy/fixtures/flow-recovery.json` no test here drives, each with why.
    pub const RECOVERY_CASES_NOT_DRIVEN: &[(&str, &str)] = &[
        (
            "a-step-starting",
            "a step run between its dispatch and its start is left only by a runtime killed there, \
             which `tests/it/restart.rs` does for a run outside a flow",
        ),
        (
            "a-step-running-after-the-deadline",
            "a step run the deadline's stop committed for is ended by that stop, so a stopped \
             runtime leaves none running",
        ),
    ];

    /// The `flow-recovery.json` cases another file drives, each in a world of its own:
    /// `tests/it/person_steps.rs` those of a waiting step, whose step parks on the person,
    /// `tests/it/flow_polls.rs` the poll between its attempts, `tests/it/detached.rs` the detached
    /// run, and `tests/it/sub_flows.rs` those of a flow over a sub-flow.
    pub const RECOVERY_CASES_DRIVEN_APART: &[&str] = &[
        "a-waiting-step-the-person-opened",
        "a-waiting-step-parked",
        "a-poll-between-attempts",
        "a-detached-run-running",
        "a-sub-flow-with-nothing-past-its-boundary",
        "a-sub-flow-with-a-step-running",
    ];
    /// Drives one `flow-recovery.json` case: the flow in the state the case's input names when the
    /// runtime stops, then a start on the same support directory, and what the case expects of it.
    /// The case's open offers are made by offering steps written before its steps, each of which
    /// settles once it offers, and are counted after the start.
    pub async fn drive_recovery(case: &str, input: &Value, expected: &Value) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_agent(&mut store);
        assert_eq!(input["deadline_committed"], false, "{case}");
        // A step that waits for its confirmation runs a child whose own approval asks first.
        let asks = input["steps"][0]["run_state"] == "awaiting_confirmation";
        let held_pin = child_under(
            &temp,
            &mut store,
            "held",
            &held(&temp, "0003", "held"),
            if asks {
                Policy::Confirm
            } else {
                Policy::AllowScoped
            },
            (!asks).then_some(Scope::AnyValid),
        );
        let slot_pin = child(&temp, &mut store, "slot", &held(&temp, "0004", "slot"));
        // A flow that never passed its boundary began no step; it still names one.
        let only = [json!({"step": "only", "run_state": null})];
        let steps = match input["steps"].as_array().unwrap().as_slice() {
            [] => &only[..],
            steps => steps,
        };
        let offers = input["open_offers"].as_u64().unwrap();
        let mut block = String::from("steps:\n");
        for index in 0..offers {
            block.push_str(&step(&format!("offer_{index}"), "0004", "hi", "stop"));
            block.push_str("    person: offer\n");
        }
        for (index, step_world) in steps.iter().enumerate() {
            let name = step_world["step"].as_str().unwrap();
            let suffix = if index == 0 { "0003" } else { "0004" };
            block.push_str(&step(name, suffix, "hi", "stop"));
        }
        let grants = steps
            .iter()
            .enumerate()
            .map(|(index, step_world)| {
                grant(
                    step_world["step"].as_str().unwrap(),
                    if index == 0 { "0003" } else { "0004" },
                )
            })
            .collect();
        let bytes = flow(FLOW, "recovered", OUTLASTING_SECONDS, &block);
        let pins = if steps.len() > 1 || offers > 0 {
            vec![held_pin, slot_pin]
        } else {
            vec![held_pin]
        };
        approve_flow(&temp, &mut store, "flow", &bytes, pins, grants);

        let flow_run = if input["flow_state"] == "queued" {
            // The flow's run as its request recorded it, queued, when the runtime stopped.
            let Some(Document::V2(parsed)) = parse_document(&bytes).document else {
                panic!("the flow is valid");
            };
            let document = Document::V2(parsed);
            let flow_run = "run_01j8x3n1b3c5d7e9f1g3h5j7ma".to_owned();
            let outcome = store
                .request_run(
                    &overcoil_store::runs::Request {
                        principal_id: AGENT.to_owned(),
                        request_id: "f-1".to_owned(),
                        op: "run.request".to_owned(),
                        params_digest: "0".repeat(64),
                        submitted_at: NOW_MS,
                    },
                    &overcoil_store::runs::NewRun {
                        run_id: flow_run.clone(),
                        command_id: FLOW.to_owned(),
                        root_id: temp.root_id.clone(),
                        path: "flow.md".to_owned(),
                        name: "recovered".to_owned(),
                        title: None,
                        principal_id: AGENT.to_owned(),
                        request_id: "f-1".to_owned(),
                        requested_at: NOW_MS,
                        full_file_revision: overcoil_format::full_file_revision(&bytes),
                        executable_digest: document.executable_digest(),
                        schema_digest: document.schema_digest(),
                        inputs_json: r#"{"word":"hi"}"#.to_owned(),
                        flow: true,
                    },
                    |_| overcoil_store::runs::RequestDecision::Queued,
                    &mut overcoil_store::runs::never,
                )
                .unwrap();
            assert!(
                matches!(
                    outcome,
                    overcoil_store::runs::RequestOutcome::Created { .. }
                ),
                "{case}"
            );
            drop(store);
            flow_run
        } else {
            drop(store);
            // A step `queued` waits for the one running place, which a run outside the flow,
            // recorded first and so dispatched first, holds.
            let limits = overcoil_runtime::gates::Limits {
                running: 1,
                ..overcoil_runtime::gates::Limits::default()
            };
            let running = start(config(
                &temp,
                HeldClock::at(NOW_MS),
                GateWaiter::new(),
                limits,
            ))
            .await
            .unwrap();
            let mut client = local(&temp, &running).await;
            let first = &steps[0];
            let first_state = first["run_state"].as_str().unwrap();
            if first_state == "queued" {
                let outside = client
                    .call(
                        "run.request",
                        json!({"command": "slot", "inputs": {}, "expected_schema_digest": null}),
                        Some("o-1"),
                    )
                    .await;
                assert!(outside.ok, "{case}: {:?}", outside.error);
            }
            let flow_run = request(&temp, &running, FLOW, "f-1").await;
            step_run_in(
                &temp,
                &flow_run,
                first["step"].as_str().unwrap(),
                first_state,
            )
            .await;
            for later in &steps[1..] {
                assert_eq!(later["run_state"], Value::Null, "{case}");
            }
            drop(client);
            running.stop().await;
            flow_run
        };

        // The same clock as before the stop, so the flow's deadline is as far off as it was.
        let running = start(config(
            &temp,
            HeldClock::at(NOW_MS),
            GateWaiter::new(),
            overcoil_runtime::gates::Limits::default(),
        ))
        .await
        .unwrap();
        let expected_flow = expected["flow_state"].as_str().unwrap();
        assert_eq!(run_state(&temp, &flow_run), expected_flow, "{case}");
        let open_offers: i64 = db(&temp)
            .query_row(
                "SELECT count(*) FROM offers WHERE flow_run_id = ?1 AND state = 'open'",
                [&flow_run],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            Some(open_offers),
            expected["open_offers"].as_i64(),
            "{case}: the open offers"
        );
        let runs = step_runs(&temp, &flow_run);
        for step_expected in expected["steps"].as_array().unwrap() {
            let name = step_expected["step"].as_str().unwrap();
            let first_run = runs.iter().find(|(step, _, _)| step == name);
            assert_eq!(
                first_run.map(|(_, state, _)| state.as_str()),
                step_expected["run_state"].as_str(),
                "{case}: {name}"
            );
            // A step the flow's end settled is as its composed result says; a ready one is claimed
            // again, below.
            match step_expected["step_state"].as_str().unwrap() {
                "ready" => {}
                "interrupted_unknown" => assert_eq!(
                    flow_result(&temp, &flow_run)["steps"][name]["run_state"],
                    "interrupted_unknown",
                    "{case}: {name}"
                ),
                "skipped" => assert_eq!(
                    flow_result(&temp, &flow_run)["steps"][name]["settled"],
                    "skipped",
                    "{case}: {name}"
                ),
                other => panic!("{case}: no step is {other} here"),
            }
        }
        if expected["may_dispatch"] == true {
            // The step is claimed again under a new run, which reaches its boundary, once the
            // person confirms it when it asks.
            let name = expected["steps"][0]["step"].as_str().unwrap();
            if asks {
                let again = step_run_in(&temp, &flow_run, name, "awaiting_confirmation").await;
                answer(&mut app(&running).await, &again, "confirm").await;
            }
            step_run_in(&temp, &flow_run, name, "running").await;
            assert_eq!(
                step_runs(&temp, &flow_run)
                    .iter()
                    .filter(|(step, _, _)| step == name)
                    .count(),
                2,
                "{case}"
            );
            std::fs::write(release(&temp), b"").unwrap();
            let mut client = local(&temp, &running).await;
            assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        } else {
            assert!(
                step_runs(&temp, &flow_run).len() == runs.len(),
                "{case}: nothing of the flow ran again"
            );
        }
        running.stop().await;
    }
}

use drivers::*;

/// Every case of `spec/policy/fixtures/flow-gates.json` that rests only on what the coordinator
/// runs, driven through a real runtime from the case's world, at the boundary the case names.
/// Every other case is listed with why, and a case the manifest gains is driven or listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_flow_gate_case_the_coordinator_runs() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-gates").unwrap();
    let names: Vec<&str> = manifest
        .cases
        .iter()
        .map(|case| case.name.as_str())
        .collect();
    for (name, _) in GATE_CASES_NOT_DRIVEN {
        assert!(names.contains(name), "no case {name}");
    }
    for name in GATE_CASES_DRIVEN_APART {
        assert!(names.contains(name), "no case {name}");
    }
    assert!(names.contains(&QUEUE_FULL_CASE));
    for case in &manifest.cases {
        if case.name == QUEUE_FULL_CASE
            || GATE_CASES_DRIVEN_APART.contains(&case.name.as_str())
            || GATE_CASES_NOT_DRIVEN
                .iter()
                .any(|(name, _)| *name == case.name)
        {
            continue;
        }
        let world = world(&manifest, &case.input().unwrap()["json"]);
        let expected = case.expected().unwrap();
        match world["boundary"].as_str().unwrap() {
            "flow" => drive_flow_boundary(&case.name, &world, expected).await,
            "step" => drive_step_boundary(&case.name, &world, expected).await,
            other => panic!("{}: no boundary {other}", case.name),
        }
    }
}

/// The `flow-gates.json` case of a step run that finds the queue full, in a world of its own:
/// the queue holds one run, the first flow's step waiting behind a run of its child outside the
/// flow, so the second flow's next step is refused when its run is claimed and its step fails.
/// A flow's own run that finds the queue full, or another run of its flow active, is refused at
/// its request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_that_finds_the_queue_full_fails() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-gates").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == QUEUE_FULL_CASE)
        .unwrap();
    assert_eq!(
        world(&manifest, &case.input().unwrap()["json"])["queue_full"],
        true
    );
    let expected = case.expected().unwrap();

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let blocked_pin = child(
        &temp,
        &mut store,
        "blocked",
        &held_on(&temp, "0003", "blocked", "a"),
    );
    let first_pin = child(
        &temp,
        &mut store,
        "first",
        &held_on(&temp, "0004", "first", "b"),
    );
    let say_pin = child(&temp, &mut store, "say", &say());
    approve_flow(
        &temp,
        &mut store,
        "waits",
        &flow(
            OTHER_FLOW,
            "waits",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", step("blocked", "0003", "hi", "stop")),
        ),
        vec![blocked_pin],
        vec![grant("blocked", "0003")],
    );
    approve_flow(
        &temp,
        &mut store,
        "idle",
        &flow(
            IDLE_FLOW,
            "idle",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", step("say", "0001", "hi", "stop")),
        ),
        vec![say_pin.clone()],
        vec![grant("say", "0001")],
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "full",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}{}",
                step("first", "0004", "hi", "stop"),
                step("target", "0001", "hi", "stop"),
            ),
        ),
        vec![first_pin, say_pin],
        vec![grant("first", "0004"), grant("target", "0001")],
    );
    drop(store);

    let limits = overcoil_runtime::gates::Limits {
        queued: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config(
        &temp,
        HeldClock::at(NOW_MS),
        GateWaiter::new(),
        limits,
    ))
    .await
    .unwrap();
    let mut client = local(&temp, &running).await;
    let full = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &full, "first", "running").await;
    let principal = temp.credential().principal_id;
    let (again, state) = running
        .request_flow(&principal, FLOW, &inputs("hi"), "f-2")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    assert_eq!(rejection(&temp, &again)["code"], "already_running");

    let outside = client
        .call(
            "run.request",
            json!({"command": "blocked", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    // `run.request` answers with the run queued and the executor dispatches it after; until it
    // does, it fills the queue of one and the next flow's request finds the queue full.
    let outside = outside.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    watched_into(&temp, &running, &outside, "running").await;
    let waits = request(&temp, &running, OTHER_FLOW, "f-3").await;
    step_run_in(&temp, &waits, "blocked", "queued").await;
    let (refused, state) = running
        .request_flow(&principal, IDLE_FLOW, &inputs("hi"), "f-4")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    assert_eq!(rejection(&temp, &refused)["code"], "queue_full");

    // The first flow's first step ends while the other flow's step still fills the queue.
    std::fs::write(temp.support.parent().unwrap().join("b"), b"").unwrap();
    assert_eq!(client.wait_for_run(&full).await["state"], "failed");
    let target = step_run_in(&temp, &full, "target", "rejected").await;
    assert_eq!(expected["outcome"], "reject");
    expect_refusal(QUEUE_FULL_CASE, &rejection(&temp, &target), expected);

    std::fs::write(temp.support.parent().unwrap().join("a"), b"").unwrap();
    assert_eq!(client.wait_for_run(&waits).await["state"], "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: every case of `spec/policy/fixtures/flow-recovery.json` that rests only on
/// what the coordinator runs, driven through a runtime stopped and started again; the cases of a
/// waiting step, a poll and a sub-flow are driven apart, every other case is listed with why, and
/// a case the manifest gains is driven or listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_flow_recovery_case_the_coordinator_runs() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-recovery").unwrap();
    let names: Vec<&str> = manifest
        .cases
        .iter()
        .map(|case| case.name.as_str())
        .collect();
    for name in RECOVERY_CASES_NOT_DRIVEN
        .iter()
        .map(|(name, _)| name)
        .chain(RECOVERY_CASES_DRIVEN_APART)
    {
        assert!(names.contains(name), "no case {name}");
    }
    for name in RECOVERY_CASES_DRIVEN_APART {
        assert!(names.contains(name), "no case {name}");
    }
    let mut driven = 0;
    for case in &manifest.cases {
        if RECOVERY_CASES_DRIVEN_APART.contains(&case.name.as_str())
            || RECOVERY_CASES_NOT_DRIVEN
                .iter()
                .any(|(name, _)| *name == case.name)
        {
            continue;
        }
        drive_recovery(
            &case.name,
            &case.input().unwrap()["json"],
            case.expected().unwrap(),
        )
        .await;
        driven += 1;
    }
    assert_eq!(driven, 4);
}

/// A step the flow's approval holds no grant for was never approved by the person: its run is
/// refused at its admission gate, whatever its child's own policy allows, and the step fails.
#[tokio::test]
async fn a_step_its_flows_approval_grants_nothing_is_refused() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "ungranted", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        Vec::new(),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    let step_run = step_run_in(&temp, &flow_run, "only", "rejected").await;
    let refused = rejection(&temp, &step_run);
    assert_eq!(refused["code"], "not_approved");
    assert_eq!(refused["details"]["reason"], "never_approved");
    running.stop().await;
}

/// Decision 0017, point 5: the scheduler's waiter waits for the flow's deadline too, read on the
/// flow's clock, so the evaluation that stops the flow is woken at it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_scheduler_wakes_at_a_flows_deadline() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let block = format!("steps:\n{}", step("wait", "0003", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "woken", 5, &block),
        vec![held_pin],
        vec![grant("wait", "0003")],
    );
    drop(store);

    let waiter = GateWaiter::new();
    let running = start(config(
        &temp,
        HeldClock::at(NOW_MS),
        waiter.clone(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "wait", "running").await;
    armed_with(&waiter, |armed| armed.contains(&(NOW_MS + 5_000))).await;
    std::fs::write(release(&temp), b"").unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// Reading and cancelling a step run follow its origin (`spec/protocol/operations.md`, whose run
/// it is): the agent that requested the flow reads its step run and cancels it with the
/// capabilities for its own runs alone.
#[tokio::test]
async fn the_flows_requester_reads_and_cancels_its_step_runs_as_its_own() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    enroll_agent(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let block = format!("steps:\n{}", step("wait", "0003", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "own", OUTLASTING_SECONDS, &block),
        vec![held_pin],
        vec![grant("wait", "0003")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut agent = agent(&running).await;
    let (flow_run, state) = running
        .request_flow(AGENT, FLOW, &inputs("hi"), "f-1")
        .await
        .unwrap();
    assert_eq!(state, "queued");
    let step_run = step_run_in(&temp, &flow_run, "wait", "running").await;
    let read = agent
        .call("run.status", json!({"run_id": step_run}), None)
        .await;
    assert!(read.ok, "{:?}", read.error);
    assert_eq!(read.result.unwrap()["run"]["run_id"], step_run.as_str());
    let cancelled = agent
        .call("run.cancel", json!({"run_id": step_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(cancelled.result.unwrap()["cancel"], "requested");
    assert_eq!(agent.wait_for_run(&flow_run).await["state"], "failed");
    assert_eq!(run_state(&temp, &step_run), "cancelled");
    running.stop().await;
}

/// `run.status` reports when the chain recorded the decision that stopped a flow by withdrawing
/// its requester (`spec/protocol/operations.md`, a flow's run): the revocation's own time for a
/// flow it stopped, whether it named `stop` or left `running_flows` out, and null for a flow the
/// revocation let finish, as for one whose requester nobody withdrew; its first stop is that
/// withdrawal, or none. The flow's first step is
/// past its boundary when the revocation commits, so it goes on either way; the step after it
/// dispatches only when the flow goes on. The test's clock moves on once the revocation commits,
/// so the flow ends after the chain recorded it, as the end a stop causes always does.
#[tokio::test]
async fn a_flows_run_reports_when_a_withdrawn_requester_stopped_it() {
    // No revocation; one naming `stop`; one leaving the member out, which means stop; one
    // naming `finish`.
    for running_flows in [
        None,
        Some(Some(json!("stop"))),
        Some(None),
        Some(Some(json!("finish"))),
    ] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_agent(&mut store);
        let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
        let say_pin = child(&temp, &mut store, "say", &say());
        let block = format!(
            "steps:\n{}{}",
            step("wait", "0003", "hi", "stop"),
            step("after", "0001", "hi", "stop"),
        );
        approve_flow(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "withdrawn", OUTLASTING_SECONDS, &block),
            vec![held_pin, say_pin],
            vec![grant("wait", "0003"), grant("after", "0001")],
        );
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
            .await
            .unwrap();
        let mut app = app(&running).await;
        let mut local = local(&temp, &running).await;
        let (flow_run, state) = running
            .request_flow(AGENT, FLOW, &inputs("hi"), "f-1")
            .await
            .unwrap();
        assert_eq!(state, "queued");
        step_run_in(&temp, &flow_run, "wait", "running").await;
        let revoked_at = match &running_flows {
            Some(choice) => {
                let mut params = json!({"principal_id": AGENT});
                if let Some(choice) = choice {
                    params["running_flows"] = choice.clone();
                }
                let revoked = app.call("decision.revoke_client", params, None).await;
                assert!(revoked.ok, "{:?}", revoked.error);
                revoked.result.unwrap()["recorded_at"].clone()
            }
            None => Value::Null,
        };
        clock.0.fetch_add(1_000, Ordering::SeqCst);
        std::fs::write(release(&temp), b"").unwrap();

        let stopped = matches!(&running_flows, Some(choice) if *choice != Some(json!("finish")));
        let ended = local.wait_for_run(&flow_run).await;
        let (state, steps) = if stopped {
            ("cancelled", 1)
        } else {
            ("succeeded", 2)
        };
        assert_eq!(ended["state"], state, "{running_flows:?}");
        assert_eq!(
            step_runs(&temp, &flow_run).len(),
            steps,
            "{running_flows:?}"
        );
        let status = local
            .call("run.status", json!({"run_id": flow_run}), None)
            .await;
        assert!(status.ok, "{:?}", status.error);
        let flow = &status.result.unwrap()["run"]["flow"];
        let expected = if stopped { revoked_at } else { Value::Null };
        assert!(!stopped || expected.is_string());
        assert_eq!(
            flow["requester_withdrawn_at"], expected,
            "{running_flows:?}"
        );
        let stop = if stopped {
            json!({"cause": "requester_withdrawn", "at": expected, "command_id": null})
        } else {
            Value::Null
        };
        assert_eq!(flow["stop"], stop, "{running_flows:?}");
        running.stop().await;
    }
}

/// A change to what a flow's run rests on stops it, and `run.status` names the change as its
/// first stop with the command it changed and when the chain recorded it: its child approved
/// again, the flow approved again, the child's pinned generation revoked and the child turned
/// off. Each flow is cancelled a second later, so the cancellation it also records is no first
/// stop.
#[tokio::test]
async fn a_flows_run_reports_the_change_to_its_approval_that_stopped_it_first() {
    for (cause, changed) in [
        ("new_generation", child_id("0003")),
        ("new_generation", FLOW.to_owned()),
        ("revocation", child_id("0003")),
        ("disable", child_id("0003")),
    ] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let held_bytes = held(&temp, "0003", "held");
        let held_pin = child(&temp, &mut store, "held", &held_bytes);
        let block = format!("steps:\n{}", step("wait", "0003", "hi", "stop"));
        let flow_bytes = flow(FLOW, "changed", OUTLASTING_SECONDS, &block);
        approve_flow(
            &temp,
            &mut store,
            "flow",
            &flow_bytes,
            vec![held_pin.clone()],
            vec![grant("wait", "0003")],
        );
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
            .await
            .unwrap();
        let mut app = app(&running).await;
        let mut local = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, "f-1").await;
        step_run_in(&temp, &flow_run, "wait", "running").await;
        clock.0.fetch_add(500, Ordering::SeqCst);
        match (cause, changed == FLOW) {
            ("new_generation", false) => temp.admit(
                &mut temp.open_store(),
                "held.md",
                &held_bytes,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            ),
            ("new_generation", true) => approve_flow(
                &temp,
                &mut temp.open_store(),
                "flow",
                &flow_bytes,
                vec![held_pin],
                vec![grant("wait", "0003")],
            ),
            ("revocation", _) => {
                temp.open_store()
                    .append(
                        Payload::Revocation(overcoil_store::policy::Revocation {
                            capability: None,
                            command_id: Some(changed.clone()),
                            generation: Some(1),
                            output_folder_id: None,
                            principal_id: None,
                            root_id: None,
                            running_flows: None,
                            schedule_id: None,
                            subject: overcoil_store::policy::RevocationSubject::Admission,
                        }),
                        NOW_MS + 500,
                    )
                    .unwrap();
            }
            _ => {
                let disabled = app
                    .call(
                        "decision.disable_command",
                        json!({"command_id": changed, "disabled": true, "presence": null}),
                        None,
                    )
                    .await;
                assert!(disabled.ok, "{:?}", disabled.error);
            }
        }
        let recorded_at: String = db(&temp)
            .query_row(
                "SELECT json_extract(record_json, '$.recorded_at') FROM policy_records
                 ORDER BY chain_id DESC, seq DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        clock.0.fetch_add(1_000, Ordering::SeqCst);
        let cancelled = local
            .call("run.cancel", json!({"run_id": flow_run}), None)
            .await;
        assert!(cancelled.ok, "{:?}", cancelled.error);

        let ended = local.wait_for_run(&flow_run).await;
        assert_eq!(ended["state"], "cancelled", "{cause} of {changed}");
        assert!(ended["cancellation"].is_object(), "{cause} of {changed}");
        assert_eq!(
            ended["flow"]["stop"],
            json!({"cause": cause, "at": recorded_at, "command_id": changed}),
        );
        running.stop().await;
    }
}

/// Lockdown stops a flow, and the coordinator records it on the flow's run from when the runtime
/// observed it, so `run.status` names it as the flow's first stop in lockdown, on the approval
/// endpoint, and still after the person recovered, when nothing else holds that instant. The
/// step in flight runs to its end, and the step after it is skipped.
#[tokio::test]
async fn a_flows_run_reports_the_lockdown_that_stopped_it_after_a_recovery() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "locked", OUTLASTING_SECONDS, &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0003"), grant("after", "0001")],
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = app(&running).await;
    let mut local = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "wait", "running").await;

    // The key goes; the next run requested verifies the chain and observes the lockdown.
    clock.0.fetch_add(2_000, Ordering::SeqCst);
    temp.keys.remove(overcoil_store::keys::KeyItem::Key);
    let refused = local
        .call(
            "run.request",
            json!({"command": "say", "inputs": {}, "expected_schema_digest": null}),
            Some("locked"),
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "integrity_lockdown");
    let status = app.call("runtime.status", json!({}), None).await;
    let since = status.result.unwrap()["lockdown"]["since"].clone();
    assert_eq!(since, json!(to_time(NOW_MS + 2_000)));
    clock.0.fetch_add(1_000, Ordering::SeqCst);
    std::fs::write(release(&temp), b"").unwrap();

    let ended = app.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "cancelled");
    let stop = json!({"cause": "lockdown", "at": since, "command_id": null});
    assert_eq!(ended["flow"]["stop"], stop);
    assert_eq!(
        settled(&temp, &flow_run),
        [
            ("wait".to_owned(), "ran".to_owned(), None),
            (
                "after".to_owned(),
                "skipped".to_owned(),
                Some("flow_stopped".to_owned())
            ),
        ]
    );

    // The person re-trusts the store: the replaced chain's lockdown is gone from every reading
    // but the flow's own row.
    let issued = app
        .call(
            "decision.challenge",
            json!({"recover": {"resolution": "retrust"}}),
            None,
        )
        .await;
    assert!(issued.ok, "{:?}", issued.error);
    let challenge = issued.result.unwrap()["challenge"].clone();
    let recovered = app
        .call(
            "decision.recover",
            json!({
                "decision": {"resolution": "retrust"},
                "presence": {
                    "presence_assertion": 1,
                    "challenge": challenge["challenge"],
                    "decision_fingerprint": challenge["decision_fingerprint"],
                    "method": "biometry",
                    "authenticated_at": challenge["issued_at"],
                },
            }),
            None,
        )
        .await;
    assert!(recovered.ok, "{:?}", recovered.error);
    let status = app.call("runtime.status", json!({}), None).await;
    assert_eq!(status.result.unwrap()["lockdown"], Value::Null);
    let after = local
        .call("run.status", json!({"run_id": flow_run}), None)
        .await;
    assert!(after.ok, "{:?}", after.error);
    assert_eq!(after.result.unwrap()["run"]["flow"]["stop"], stop);
    running.stop().await;
}

/// `spec/policy/flows.md`, lockdown: no recovery lets a flow go on. The person re-trusts the
/// store while the flow's step is in flight, before the coordinator has found the flow in
/// lockdown, and approves the flow and its children again, each at generation 1 as before. The
/// recovery records the lockdown on the flow's run, the step in flight runs to its end, the step
/// after it is skipped and the flow ends cancelled, reporting the lockdown as its stop.
#[tokio::test]
async fn a_flow_stopped_by_lockdown_stays_stopped_when_approved_again_after_a_recovery() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_bytes = held(&temp, "0003", "held");
    let held_pin = child(&temp, &mut store, "held", &held_bytes);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    let flow_bytes = flow(FLOW, "relocked", OUTLASTING_SECONDS, &block);
    let grants = vec![grant("wait", "0003"), grant("after", "0001")];
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow_bytes,
        vec![held_pin.clone(), say_pin.clone()],
        grants.clone(),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = app(&running).await;
    let mut local = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "wait", "running").await;

    clock.0.fetch_add(2_000, Ordering::SeqCst);
    temp.keys.remove(overcoil_store::keys::KeyItem::Key);
    let refused = local
        .call(
            "run.request",
            json!({"command": "say", "inputs": {}, "expected_schema_digest": null}),
            Some("relocked"),
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "integrity_lockdown");
    let status = app.call("runtime.status", json!({}), None).await;
    let since = status.result.unwrap()["lockdown"]["since"].clone();

    clock.0.fetch_add(1_000, Ordering::SeqCst);
    let issued = app
        .call(
            "decision.challenge",
            json!({"recover": {"resolution": "retrust"}}),
            None,
        )
        .await;
    assert!(issued.ok, "{:?}", issued.error);
    let challenge = issued.result.unwrap()["challenge"].clone();
    let recovered = app
        .call(
            "decision.recover",
            json!({
                "decision": {"resolution": "retrust"},
                "presence": {
                    "presence_assertion": 1,
                    "challenge": challenge["challenge"],
                    "decision_fingerprint": challenge["decision_fingerprint"],
                    "method": "biometry",
                    "authenticated_at": challenge["issued_at"],
                },
            }),
            None,
        )
        .await;
    assert!(recovered.ok, "{:?}", recovered.error);

    // The person approves the flow and both children again in the new chain, which gives each
    // the generation the flow's run pinned.
    let mut store = temp.open_store();
    let pins = vec![
        child(&temp, &mut store, "held", &held_bytes),
        child(&temp, &mut store, "say", &say()),
    ];
    assert_eq!(pins, vec![held_pin, say_pin]);
    approve_flow(&temp, &mut store, "flow", &flow_bytes, pins, grants);
    drop(store);
    std::fs::write(release(&temp), b"").unwrap();

    let ended = local.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "cancelled");
    assert_eq!(
        ended["flow"]["stop"],
        json!({"cause": "lockdown", "at": since, "command_id": null})
    );
    assert_eq!(
        settled(&temp, &flow_run),
        [
            ("wait".to_owned(), "ran".to_owned(), None),
            (
                "after".to_owned(),
                "skipped".to_owned(),
                Some("flow_stopped".to_owned())
            ),
        ]
    );
    running.stop().await;
}

/// `spec/format/flows.md`, when an input isn't available: after a restart a sensitive flow
/// input is gone. A step that had requested a run and needs it for its next one fails without
/// running again; a step that begins after the restart and reads it is skipped.
#[tokio::test]
async fn a_restart_loses_a_sensitive_input_and_the_steps_that_read_it() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let keeper = declaring(&held(&temp, "0005", "keeper"), "    sensitive: true\n");
    let keeper_pin = child(&temp, &mut store, "keeper", &keeper);
    let block = format!(
        "steps:\n{}{}",
        step("lost", "0005", "{input: secret}", "continue"),
        step("later", "0005", "{input: secret}", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow_declaring(
            FLOW,
            "sensitive",
            OUTLASTING_SECONDS,
            "  - name: secret\n    type: text\n    sensitive: true\n",
            &block,
        ),
        vec![keeper_pin],
        vec![grant("lost", "0005"), grant("later", "0005")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = client
        .call(
            "run.request",
            json!({"command": "keeper", "inputs": {"word": "x"}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let mut secret = Map::new();
    secret.insert("secret".to_owned(), Value::from("s3cret"));
    let (flow_run, state) = running
        .request_flow(&temp.credential().principal_id, FLOW, &secret, "f-1")
        .await
        .unwrap();
    assert_eq!(state, "queued", "{:?}", rejection(&temp, &flow_run));
    step_run_in(&temp, &flow_run, "lost", "queued").await;
    drop(client);
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    client.wait_for_run(&flow_run).await;
    assert_eq!(
        settled(&temp, &flow_run),
        [
            ("lost".to_owned(), "ran".to_owned(), None),
            (
                "later".to_owned(),
                "skipped".to_owned(),
                Some("input_unavailable".to_owned())
            ),
        ]
    );
    assert_eq!(
        step_runs(&temp, &flow_run),
        [(
            "lost".to_owned(),
            "cancelled".to_owned(),
            Some("restart".to_owned())
        )],
        "the step that lost its input is not run again"
    );
    running.stop().await;
}

/// A flow input its step binds into a child that refuses the value fails the step without a
/// run, refused for an invalid binding.
#[tokio::test]
async fn a_value_its_child_refuses_fails_the_step() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let short = declaring(
        &variant(
            "0006",
            "short",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        ),
        "    default: hi\n    max_length: 3\n",
    );
    let short_pin = child(&temp, &mut store, "short", &short);
    let block = format!("steps:\n{}", step("only", "0006", "{input: word}", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "refused", OUTLASTING_SECONDS, &block),
        vec![short_pin],
        vec![grant("only", "0006")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let (flow_run, state) = running
        .request_flow(
            &temp.credential().principal_id,
            FLOW,
            &inputs("toolong"),
            "f-1",
        )
        .await
        .unwrap();
    assert_eq!(state, "queued");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    assert_eq!(
        settled(&temp, &flow_run),
        [(
            "only".to_owned(),
            "refused".to_owned(),
            Some("invalid_binding".to_owned())
        )]
    );
    assert!(step_runs(&temp, &flow_run).is_empty());
    running.stop().await;
}

/// A flow whose captured source can no longer be read back dispatches nothing more: its step run
/// in flight is stopped, no later step begins, and it ends `cancelled`.
#[tokio::test]
async fn a_flow_whose_captured_source_is_gone_ends_cancelled() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}",
        step("wait", "0003", "hi", "stop"),
        step("after", "0001", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "unreadable", OUTLASTING_SECONDS, &block),
        vec![held_pin, say_pin],
        vec![grant("wait", "0003"), grant("after", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let step_run = step_run_in(&temp, &flow_run, "wait", "running").await;
    // The flow's stored revision loses its bytes, as an expired source does.
    db(&temp)
        .execute(
            "UPDATE command_revisions SET source = NULL, source_expired_at = ?2
             WHERE command_id = ?1",
            rusqlite::params![FLOW, NOW_MS],
        )
        .unwrap();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    assert_eq!(run_state(&temp, &step_run), "cancelled");
    // Without the source nothing names the steps it hadn't begun, so none begins.
    assert_eq!(
        settled(&temp, &flow_run),
        [("wait".to_owned(), "ran".to_owned(), None)]
    );
    assert_eq!(flow_result(&temp, &flow_run)["state"], "cancelled");
    scratch_removed(&temp, &flow_run).await;
    running.stop().await;
}

/// `run.cancel` of a step run still `queued` cancels it before its boundary: nothing starts, and
/// the step fails.
#[tokio::test]
async fn cancelling_a_queued_step_run_ends_it_before_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    let block = format!("steps:\n{}", step("wait", "0003", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "queued", OUTLASTING_SECONDS, &block),
        vec![held_pin],
        vec![grant("wait", "0003")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let step_run = step_run_in(&temp, &flow_run, "wait", "queued").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": step_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let cancelled = cancelled.result.unwrap();
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["before_dispatch"], true);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    std::fs::write(release(&temp), b"").unwrap();
    running.stop().await;
}

/// `run.cancel` of a flow's run still `queued` at its boundary cancels it there: the flow never
/// passes its boundary and begins no step.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_queued_flow_ends_it_before_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "held", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let running = start(config(
        &temp,
        clock.clone(),
        GateWaiter::new(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut client = local(&temp, &running).await;
    let held = hold_flows_at_their_boundary(&clock, &temp);
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    held.release();
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let cancelled = cancelled.result.unwrap();
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["before_dispatch"], true);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    assert!(settled(&temp, &flow_run).is_empty());
    assert!(!scratch(&temp, &flow_run).exists());
    running.stop().await;
}

/// A flow's run takes no place under the running limit, so it passes its boundary while a run
/// queued before it waits for one; its step then waits for a place like any run.
#[tokio::test]
async fn a_flow_passes_its_boundary_while_a_run_waits_for_a_place() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    child(&temp, &mut store, "say", &say());
    let notify_pin = child(
        &temp,
        &mut store,
        "notify",
        &shell("0002", "notify", "exit 0"),
    );
    let block = format!("steps:\n{}", step("only", "0002", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "unslotted", OUTLASTING_SECONDS, &block),
        vec![notify_pin],
        vec![grant("only", "0002")],
    );
    drop(store);

    let limits = overcoil_runtime::gates::Limits {
        running: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config(
        &temp,
        HeldClock::at(NOW_MS),
        GateWaiter::new(),
        limits,
    ))
    .await
    .unwrap();
    let mut client = local(&temp, &running).await;
    let mut request_outside = async |command: &str, request_id: &str| {
        let requested = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    request_outside("held", "o-1").await;
    let waiting = request_outside("say", "o-2").await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "only", "queued").await;
    assert_eq!(run_state(&temp, &waiting), "queued");

    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&waiting).await["state"], "succeeded");
    running.stop().await;
}

/// A draining runtime takes no new run, a flow's included.
#[tokio::test]
async fn a_draining_runtime_takes_no_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "drained", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut app = app(&running).await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let refused = running
        .request_flow(&temp.credential().principal_id, FLOW, &inputs("hi"), "f-1")
        .await
        .unwrap_err();
    assert_eq!(refused.code, "shutting_down");
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: from the drain's answer on nothing is dispatched, a run
/// outside flows and a flow's run included, even by the executor's pass that was under way when
/// the drain came. The pass is held at the boundary of a flow's run, ahead of a run that waits
/// for the place a held run takes; while it waits a place opens and the runtime drains, and once
/// the pass goes on and ends, both runs are still `queued`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_pass_starts_none_of_its_queued_runs() {
    use overcoil_runtime::clock::Waiter;

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "held", &held(&temp, "0003", "held"));
    child(
        &temp,
        &mut store,
        "notify",
        &shell("0002", "notify", "exit 0"),
    );
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "drained", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let limits = overcoil_runtime::gates::Limits {
        running: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config(&temp, clock.clone(), waiter.clone(), limits))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let held_run = request_command(&mut client, "held", "o-1").await;
    watched_into(&temp, &running, &held_run, "running").await;
    // Recorded a second later on the runtime's clock than the flow's run requested after it, so
    // a pass attempts it after the flow's run; until then it waits for the place `held` takes.
    clock.advance(1_000);
    let waiting = request_command(&mut client, "notify", "o-2").await;
    clock.advance(-1_000);
    // The scheduler armed its waiter as it started, and nothing nudges it from here on.
    waiter.armed_after(0).await;
    let arms = waiter.arms();

    let held = hold_flows_at_their_boundary(&clock, &temp);
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    held.read_waits().await;
    temp.saved_settings(&mut app, "runs:\n  at_the_same_time: 2\n", |status| {
        status["runs"]["running_limit"] == 2
    })
    .await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let drained = drained.result.unwrap();
    assert_eq!(
        (&drained["running"], &drained["queued"]),
        (&json!(1), &json!(2))
    );
    held.release();
    waiter.nudge();
    waiter.armed_after(arms).await;

    assert_eq!(run_state(&temp, &flow_run), "queued");
    assert_eq!(run_state(&temp, &waiting), "queued");
    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&held_run).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &waiting), "queued");
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: a drain answered while the executor's pass moves a
/// running flow on leaves the step run it claimed `queued`. The pass that passes the flow's
/// boundary claims its step and is held at its next read of the flow's clock, before the step
/// run's boundary; the runtime drains, and once the pass goes on and ends, nothing started.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_pass_starts_no_step_run() {
    use overcoil_runtime::clock::Waiter;

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "drained", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let running = start(config(
        &temp,
        clock.clone(),
        waiter.clone(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut app = app(&running).await;
    // The scheduler armed its waiter as it started; the flow's boundary nudges it in the pass
    // under test, whose end its next evaluation waits for.
    waiter.armed_after(0).await;
    let arms = waiter.arms();

    let held = clock.hold_while_queued(&temp, &child_id("0001"));
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    held.read_waits().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    held.release();
    waiter.nudge();
    waiter.armed_after(arms).await;

    assert_eq!(
        step_runs(&temp, &flow_run),
        vec![("only".to_owned(), "queued".to_owned(), None)]
    );
    assert_eq!(run_state(&temp, &flow_run), "running");
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: a drain answered while the executor's pass is under way
/// ends the pass's moves of the running flows, as a later pass makes none. The pass that passes
/// the flow's boundary is held at its next read of the flow's clock, before the flow begins any
/// step; the runtime drains, and once the pass goes on and ends, no step began.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_pass_moves_no_flow_on() {
    use overcoil_runtime::clock::Waiter;

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!("steps:\n{}", step("only", "0001", "hi", "stop"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "drained", OUTLASTING_SECONDS, &block),
        vec![say_pin],
        vec![grant("only", "0001")],
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let running = start(config(
        &temp,
        clock.clone(),
        waiter.clone(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut app = app(&running).await;
    // The scheduler armed its waiter as it started; the flow's boundary nudges it in the pass
    // under test, whose end its next evaluation waits for.
    waiter.armed_after(0).await;
    let arms = waiter.arms();

    let held = clock.hold_while_in(&temp, FLOW, "running");
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    held.read_waits().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    held.release();
    waiter.nudge();
    waiter.armed_after(arms).await;

    assert_eq!(run_state(&temp, &flow_run), "running");
    let began: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_steps WHERE flow_run_id = ?1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(began, 0);
    assert_eq!(step_runs(&temp, &flow_run), Vec::new());
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: from the drain's answer on the runtime takes no runs,
/// so a move of a flow under way when the drain comes claims no step run. Two steps that run
/// side by side under the flow's `max_parallel` both wait to be claimed; the pass claims the first and is held at its next read
/// of the flow's clock, in the move that would claim the second. The runtime drains, and once
/// the pass goes on and ends, the first step's run is still `queued` and the second has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_move_claims_no_step_run() {
    use overcoil_runtime::clock::Waiter;

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say());
    let block = format!(
        "steps:\n{}{}    needs: []\n",
        step("one", "0001", "hi", "stop"),
        step("two", "0001", "hi", "stop"),
    );
    let side_by_side = String::from_utf8(flow(FLOW, "drained", OUTLASTING_SECONDS, &block))
        .unwrap()
        .replace(
            &format!("timeout_seconds: {OUTLASTING_SECONDS}\n"),
            &format!("timeout_seconds: {OUTLASTING_SECONDS}\nmax_parallel: 2\n"),
        );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        side_by_side.as_bytes(),
        vec![say_pin],
        vec![grant("one", "0001"), grant("two", "0001")],
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let running = start(config(
        &temp,
        clock.clone(),
        waiter.clone(),
        overcoil_runtime::gates::Limits::default(),
    ))
    .await
    .unwrap();
    let mut app = app(&running).await;
    // The scheduler armed its waiter as it started; the flow's boundary nudges it in the pass
    // under test, whose end its next evaluation waits for.
    waiter.armed_after(0).await;
    let arms = waiter.arms();

    let held = clock.hold_while_queued(&temp, &child_id("0001"));
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    held.read_waits().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    held.release();
    waiter.nudge();
    waiter.armed_after(arms).await;

    assert_eq!(
        step_runs(&temp, &flow_run),
        vec![("one".to_owned(), "queued".to_owned(), None)]
    );
    assert_eq!(run_state(&temp, &flow_run), "running");
    running.stop().await;
}
