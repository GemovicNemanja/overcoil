//! A flow's order, conditions, failure handling, clean-up steps, bounded fan-out, running places
//! and `exclusive` names, with a real runtime (`spec/format/flows.md`, steps, conditions and
//! fan-out; `spec/policy/flows.md`, the flow-run caller and conflicts and `exclusive`;
//! `spec/results/flows.md`, the flow's state): steps run beside each other within the flow's
//! `max_parallel`, a condition decides whether a step runs, a failure under `on_failure: stop`
//! keeps the rest of its list from starting but not its clean-up steps, which run after a
//! cancellation and after no other stop unless the person skips them in the app, a fan-out runs one
//! step run per item within its bounds and a list over its maximum runs none, the reads of a
//! flow at each move don't grow with its step runs, and no two runs sharing an `exclusive` name
//! run at once, of one command or two. The flows and children are approved by writing their
//! admissions, as the app's approval would, and the flows are requested in process, as only a
//! debug build can.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_protocol::ops::{Capability, ClientKind, RunStepsResult, StepRow, WaitingOn};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, ClientEnrollment, FlowAdmission, Payload, Policy, Revocation,
    RevocationSubject, StepGrant, UnattendedVerdict,
};
use overcoil_store::runs::PrincipalRow;
use support::{
    BOUND, Client, FakeClock, FakeVerifier, NOW_MS, OUTLASTING_SECONDS, Temp, outlasting,
    rows_as_reported, variant,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d1";
const OTHER_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d2";
const THIRD_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d3";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child's command ID from its suffix, as `support::variant` writes it.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory a test's children wait on.
    pub fn file(temp: &Temp, name: &str) -> std::path::PathBuf {
        temp.support.parent().unwrap().join(name)
    }

    /// Lets every child waiting on `name` go on.
    pub fn release(temp: &Temp, name: &str) {
        std::fs::write(file(temp, name), b"").unwrap();
    }

    /// A version 1 child running `script` under `/bin/sh`, with the base command's `word`.
    pub fn shell(suffix: &str, name: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        variant(suffix, name, &argv)
    }

    /// A version 1 child that waits for the file `name` beside the support directory and then
    /// exits with `code`, [`outlasting`] any test.
    pub fn held(temp: &Temp, suffix: &str, child: &str, name: &str, code: u8) -> Vec<u8> {
        outlasting(shell(
            suffix,
            child,
            &format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; exit {code}",
                file(temp, name).display()
            ),
        ))
    }

    /// A version 2 work command declaring the parameters, outputs and other members given as
    /// YAML, running `script` under `/bin/sh`.
    pub fn work(suffix: &str, name: &str, members: &str, script: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 30\n{members}---\n\n# A child\n\nRuns one process.\n\n## Run\n\n\
             ```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
        .into_bytes()
    }

    /// A flow with the ID `id`, its `max_parallel` when it declares one and its `flow` block,
    /// declaring the text parameter `word`, within a deadline no test reaches.
    pub fn flow(id: &str, name: &str, max_parallel: Option<u32>, block: &str) -> Vec<u8> {
        flow_within(id, name, max_parallel, OUTLASTING_SECONDS, block)
    }

    /// A flow as [`flow`] writes it, its deadline `timeout_seconds`.
    pub fn flow_within(
        id: &str,
        name: &str,
        max_parallel: Option<u32>,
        timeout_seconds: u32,
        block: &str,
    ) -> Vec<u8> {
        let max_parallel = max_parallel
            .map(|max| format!("max_parallel: {max}\n"))
            .unwrap_or_default();
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {timeout_seconds}\n{max_parallel}params:\n  - name: word\n    \
             type: text\n    default: hello\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n\
             ```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step of a flow block calling the child `suffix`, with the YAML lines `members` after
    /// it, binding its `word` when `word` is some.
    pub fn step(name: &str, suffix: &str, word: Option<&str>, members: &str) -> String {
        let inputs = word
            .map(|word| format!("    inputs: {{word: {word}}}\n"))
            .unwrap_or_default();
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n{inputs}{members}",
            child_id(suffix)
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

    /// Writes a command file of either version and admits it as the app would, under
    /// `allow_scoped` with `any_valid` and, for a flow, its pins and step grants, answering its
    /// pin.
    pub fn approve(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        flow: Option<(Vec<ChildPin>, Vec<StepGrant>)>,
    ) -> ChildPin {
        temp.write_command(name, bytes);
        let document = parse_document(bytes)
            .document
            .unwrap_or_else(|| panic!("{name}: {:?}", parse_document(bytes).diagnostics));
        let id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        let generation = next_generation(store, &id);
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: id.clone(),
                    executable_digest: document.executable_digest(),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation,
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
                    flow: flow.map(|(mut children, step_grants)| {
                        children.sort_by(|a, b| a.command_id.cmp(&b.command_id));
                        children.dedup();
                        Box::new(FlowAdmission {
                            children,
                            effective_risk: Risk::Low,
                            step_grants,
                            unattended: UnattendedVerdict {
                                eligible: true,
                                reasons: Vec::new(),
                            },
                        })
                    }),
                }),
                NOW_MS,
            )
            .unwrap();
        ChildPin {
            command_id: id,
            executable_digest: document.executable_digest(),
            generation,
        }
    }

    /// A step's `allow_scoped` grant covering any valid value of each parameter named.
    pub fn grant(step: &str, suffix: &str, any_valid: &[&str]) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: any_valid.iter().map(|name| (*name).to_owned()).collect(),
                exact: BoundInputs::new(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    /// The grant of a step whose child declares the base command's `word`.
    pub fn word_grant(step: &str, suffix: &str) -> StepGrant {
        grant(step, suffix, &["word"])
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    /// The run ID of the flow's latest step run of `step`, items given, once there is one in
    /// `state`.
    pub async fn item_in(
        temp: &Temp,
        flow_run_id: &str,
        step: &str,
        items: &str,
        state: &str,
    ) -> String {
        tokio::time::timeout(BOUND, async {
            loop {
                let found: Option<String> = db(temp)
                    .query_row(
                        "SELECT s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                         WHERE s.flow_run_id = ?1 AND s.step = ?2 AND s.items_json = ?3
                           AND r.state = ?4
                         ORDER BY r.rowid DESC LIMIT 1",
                        [flow_run_id, step, items, state],
                        |row| row.get(0),
                    )
                    .ok();
                if let Some(run_id) = found {
                    return run_id;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no step run of {step} {items} reached {state}"))
    }

    /// The run ID of the flow's latest step run of `step` once there is one in `state`.
    pub async fn step_run_in(temp: &Temp, flow_run_id: &str, step: &str, state: &str) -> String {
        item_in(temp, flow_run_id, step, "[]", state).await
    }

    /// How each instance settled: its step, its items, its settlement and its reason, in the
    /// order the rows were recorded.
    pub fn settled(
        temp: &Temp,
        flow_run_id: &str,
    ) -> Vec<(String, String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT step, items_json, settled, reason FROM flow_steps WHERE flow_run_id = ?1
                 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The settlement and reason of the instance of `step` with `items`.
    pub fn settled_as(
        temp: &Temp,
        flow_run_id: &str,
        step: &str,
        items: &str,
    ) -> (String, Option<String>) {
        settled(temp, flow_run_id)
            .into_iter()
            .find(|(named, path, _, _)| named == step && path == items)
            .map(|(_, _, settled, reason)| (settled, reason))
            .unwrap_or_else(|| panic!("no instance of {step} {items}"))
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

    /// When a run started and ended, in milliseconds.
    pub fn span(temp: &Temp, run_id: &str) -> (i64, i64) {
        db(temp)
            .query_row(
                "SELECT started_at, ended_at FROM runs WHERE run_id = ?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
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

    /// The app, on the approval endpoint, which the accepting verifier lets through.
    pub async fn app(running: &Running) -> Client {
        let mut client = Client::connect(&running.approval_socket()).await;
        assert!(client.hello().await.ok);
        client
    }

    /// Requests the flow `id` as `principal`, answering its run's ID once it queued.
    pub async fn request_as(
        running: &Running,
        principal: &str,
        id: &str,
        request_id: &str,
    ) -> String {
        let (run_id, state) = running
            .request_flow(principal, id, &inputs("hi"), request_id)
            .await
            .unwrap();
        assert_eq!(state, "queued", "{id}");
        run_id
    }

    /// Requests the flow `id` as the built-in principal.
    pub async fn request(temp: &Temp, running: &Running, id: &str, request_id: &str) -> String {
        request_as(running, &temp.credential().principal_id, id, request_id).await
    }

    /// The flow's step rows, as `run.steps` lists them.
    pub async fn steps(client: &mut Client, run_id: &str) -> Vec<StepRow> {
        let listed = client
            .call("run.steps", json!({"run_id": run_id}), None)
            .await;
        assert!(listed.ok, "{:?}", listed.error);
        overcoil_fixtures::round_trip::<RunStepsResult>(&Value::Object(listed.result.unwrap()))
            .unwrap()
            .items
    }

    /// The flow's step rows once `until` holds of them.
    pub async fn steps_once(
        client: &mut Client,
        run_id: &str,
        until: impl Fn(&[StepRow]) -> bool,
    ) -> Vec<StepRow> {
        tokio::time::timeout(BOUND, async {
            loop {
                let rows = steps(client, run_id).await;
                if until(&rows) {
                    return rows;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the steps of {run_id} never reached what the test waits for"))
    }

    /// What the row of `step` with `items` waits on.
    pub fn waits_on(rows: &[StepRow], step: &str, items: &[u16]) -> Option<WaitingOn> {
        rows.iter()
            .find(|row| row.step == step && row.items == items)
            .and_then(|row| row.waiting.as_ref())
            .map(|waiting| waiting.on)
    }

    /// An enrolled `mcp` agent the app can revoke.
    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7mb";

    pub fn enroll_agent(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "agent".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Agent".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [11; 32],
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
                    ],
                    client_kind: ClientKind::Mcp,
                    enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mb".to_owned(),
                    name: "agent".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// A `flow-gates.json` case of the step boundary, by name, with what it expects. The cases the
    /// tests here drive are those `tests/it/flows.rs` names as driven apart.
    pub fn gate_case(name: &str) -> (Value, Value) {
        let manifest = overcoil_fixtures::Manifest::load("policy", "flow-gates").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("no case {name}"));
        let input = &case.input().unwrap()["json"]["world"];
        let mut world = manifest.document["worlds"][input["base"].as_str().unwrap()].clone();
        for edit in input["edits"].as_array().unwrap() {
            overcoil_fixtures::set_pointer(
                &mut world,
                edit["set"].as_str().unwrap(),
                edit["value"].clone(),
            )
            .unwrap();
        }
        (world, case.expected().unwrap().clone())
    }

    /// Drives one `flow-outcomes.json` case: each step a child that exits as the case says it
    /// failed, under its `on_failure` and `always`, and, for a case with a stop, the first step held
    /// while the stop commits; the flow's state, flag and each step's `failed` are the case's.
    pub async fn drive_outcome(case: &str, input: &Value, expected: &Value) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_agent(&mut store);
        let stops: Vec<&str> = input["stops"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stop| stop.as_str().unwrap())
            .collect();
        let mut block = String::from("steps:\n");
        let mut pins = Vec::new();
        let mut grants = Vec::new();
        for (index, each) in input["steps"].as_array().unwrap().iter().enumerate() {
            let name = each["step"].as_str().unwrap();
            let suffix = format!("02{index:02}");
            let code = u8::from(each["failed"] == true);
            let child = if index == 0 && !stops.is_empty() {
                held(&temp, &suffix, name, "first", code)
            } else {
                shell(&suffix, name, &format!("exit {code}"))
            };
            pins.push(approve(&temp, &mut store, name, &child, None));
            grants.push(word_grant(name, &suffix));
            let always = if each["always"] == true {
                "    always: true\n"
            } else {
                ""
            };
            block.push_str(&step(
                name,
                &suffix,
                Some("hi"),
                &format!(
                    "    on_failure: {}\n{always}",
                    each["on_failure"].as_str().unwrap()
                ),
            ));
        }
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "outcome", None, &block),
            Some((pins, grants)),
        );
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running).await;
        let flow_run = request_as(&running, AGENT, FLOW, "f-1").await;
        let first = input["steps"][0]["step"].as_str().unwrap();
        if !stops.is_empty() {
            step_run_in(&temp, &flow_run, first, "running").await;
            let mut app = app(&running).await;
            for stop in &stops {
                let decided = match *stop {
                    "cancellation" => {
                        client
                            .call("run.cancel", json!({"run_id": flow_run}), None)
                            .await
                    }
                    "withdrawn_requester" => {
                        app.call(
                            "decision.revoke_client",
                            json!({"principal_id": AGENT}),
                            None,
                        )
                        .await
                    }
                    other => panic!("{case}: no stop {other}"),
                };
                assert!(decided.ok, "{case}: {:?}", decided.error);
            }
            release(&temp, "first");
        }
        client.wait_for_run(&flow_run).await;
        let result = flow_result(&temp, &flow_run);
        assert_eq!(
            json!({
                "state": result["state"],
                "continued_past_failure": result["continued_past_failure"]
            }),
            *expected,
            "{case}"
        );
        for each in input["steps"].as_array().unwrap() {
            let name = each["step"].as_str().unwrap();
            assert_eq!(
                result["steps"][name]["failed"], each["failed"],
                "{case}: {name}"
            );
        }
        running.stop().await;
    }
}

use helpers::*;

/// `spec/format/flows.md`, order: a step with `needs: []` runs beside the step before it, as
/// many at once as the flow's `max_parallel` allows, and a step that needs both waits for both
/// to settle. Under the default `max_parallel` of 1 the step beside waits for a place, and
/// `run.steps` says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steps_run_beside_each_other_within_the_flows_max_parallel() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let mut pins = Vec::new();
    for (suffix, name, waits) in [
        ("0101", "slow", "a"),
        ("0102", "side", "b"),
        ("0104", "lone", "c"),
        ("0105", "waits", "d"),
    ] {
        pins.push(approve(
            &temp,
            &mut store,
            name,
            &held(&temp, suffix, name, waits, 0),
            None,
        ));
    }
    pins.push(approve(
        &temp,
        &mut store,
        "after",
        &shell("0103", "after", "exit 0"),
        None,
    ));
    let block = format!(
        "steps:\n{}{}{}",
        step("slow", "0101", Some("hi"), ""),
        step("side", "0102", Some("hi"), "    needs: []\n"),
        step("after", "0103", Some("hi"), "    needs: [slow, side]\n"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "beside", Some(2), &block),
        Some((
            pins[..2].iter().chain(&pins[4..]).cloned().collect(),
            vec![
                word_grant("slow", "0101"),
                word_grant("side", "0102"),
                word_grant("after", "0103"),
            ],
        )),
    );
    let one_place = format!(
        "steps:\n{}{}",
        step("lone", "0104", Some("hi"), ""),
        step("waits", "0105", Some("hi"), "    needs: []\n"),
    );
    approve(
        &temp,
        &mut store,
        "single",
        &flow(OTHER_FLOW, "single", None, &one_place),
        Some((
            pins[2..4].to_vec(),
            vec![word_grant("lone", "0104"), word_grant("waits", "0105")],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let beside = request(&temp, &running, FLOW, "f-1").await;
    let slow = step_run_in(&temp, &beside, "slow", "running").await;
    let side = step_run_in(&temp, &beside, "side", "running").await;
    let rows = steps(&mut client, &beside).await;
    assert_eq!(waits_on(&rows, "after", &[]), Some(WaitingOn::Steps));

    let single = request(&temp, &running, OTHER_FLOW, "f-2").await;
    step_run_in(&temp, &single, "lone", "running").await;
    let rows = steps_once(&mut client, &single, |rows| {
        waits_on(rows, "waits", &[]) == Some(WaitingOn::MaxParallel)
    })
    .await;
    assert!(
        rows.iter()
            .any(|row| row.step == "waits" && row.run_id.is_none())
    );

    release(&temp, "a");
    assert_eq!(client.wait_for_run(&slow).await["state"], "succeeded");
    assert!(
        steps(&mut client, &beside)
            .await
            .iter()
            .all(|row| row.step != "after" || row.run_id.is_none()),
        "the step that needs both still waits for the other"
    );
    release(&temp, "b");
    assert_eq!(client.wait_for_run(&side).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&beside).await["state"], "succeeded");
    assert_eq!(
        settled_as(&temp, &beside, "after", "[]"),
        ("ran".to_owned(), None)
    );

    release(&temp, "c");
    release(&temp, "d");
    assert_eq!(client.wait_for_run(&single).await["state"], "succeeded");
    let (_, lone_ended) = span(
        &temp,
        &step_run_in(&temp, &single, "lone", "succeeded").await,
    );
    let (waits_started, _) = span(
        &temp,
        &step_run_in(&temp, &single, "waits", "succeeded").await,
    );
    assert!(
        waits_started >= lone_ended,
        "one place: the steps never overlapped"
    );
    running.stop().await;
}

/// `spec/format/flows.md`, conditions: a step runs only when its `when` holds over the steps it
/// follows, read from their latest runs; one whose condition doesn't hold is skipped for it, and
/// a condition over a step that didn't run doesn't hold, so its `not` does.
#[tokio::test]
async fn a_condition_decides_whether_a_step_runs() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let report = shell(
        "0111",
        "report",
        "printf '{\"overcoil_result\": 1, \"status\": \"incomplete\"}' > \"$OC_RESULT\"",
    );
    let pins = vec![
        approve(&temp, &mut store, "report", &report, None),
        approve(
            &temp,
            &mut store,
            "follow",
            &shell("0112", "follow", "exit 0"),
            None,
        ),
    ];
    let block = format!(
        "steps:\n{}{}{}{}",
        step("report", "0111", Some("hi"), ""),
        step(
            "unfinished",
            "0112",
            Some("hi"),
            "    when: {step: report, task: [incomplete]}\n"
        ),
        step(
            "broken",
            "0112",
            Some("hi"),
            "    needs: [report]\n    when: {step: report, process: [failed]}\n"
        ),
        step(
            "unless",
            "0112",
            Some("hi"),
            "    needs: [broken]\n    when: {not: {step: broken, process: [succeeded]}}\n"
        ),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "conditions", None, &block),
        Some((
            pins,
            vec![
                word_grant("report", "0111"),
                word_grant("unfinished", "0112"),
                word_grant("broken", "0112"),
                word_grant("unless", "0112"),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &flow_run)
            .into_iter()
            .map(|(step, _, settled, reason)| (step, settled, reason))
            .collect::<Vec<_>>(),
        [
            ("report".to_owned(), "ran".to_owned(), None),
            ("unfinished".to_owned(), "ran".to_owned(), None),
            (
                "broken".to_owned(),
                "skipped".to_owned(),
                Some("condition".to_owned())
            ),
            ("unless".to_owned(), "ran".to_owned(), None),
        ]
    );
    running.stop().await;
}

/// `spec/format/flows.md`, conditions: a condition over the flow's own input reads the value the
/// request bound, so a dry run skips the step that acts for its condition, with no run of it, and
/// a run that isn't one runs it.
#[tokio::test]
async fn a_condition_over_a_flow_input_decides_whether_a_step_runs() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![approve(
        &temp,
        &mut store,
        "follow",
        &shell("0112", "follow", "exit 0"),
        None,
    )];
    let block = format!(
        "steps:\n{}{}",
        step("list", "0112", Some("{input: word}"), ""),
        step(
            "act",
            "0112",
            Some("acted"),
            "    when: {not: {input: dry_run, assert: {check: equals, path: \"\", value: true}}}\n"
        ),
    );
    let bytes = String::from_utf8(flow(FLOW, "dry-runs", None, &block))
        .unwrap()
        .replace(
            "    default: hello\n",
            "    default: hello\n  - name: dry_run\n    type: boolean\n    default: true\n",
        );
    approve(
        &temp,
        &mut store,
        "flow",
        bytes.as_bytes(),
        Some((
            pins,
            vec![word_grant("list", "0112"), word_grant("act", "0112")],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let mut settlements = Vec::new();
    for (dry_run, request_id) in [(true, "f-1"), (false, "f-2")] {
        let mut given = inputs("hi");
        given.insert("dry_run".to_owned(), Value::Bool(dry_run));
        let (flow_run, state) = running
            .request_flow(&temp.credential().principal_id, FLOW, &given, request_id)
            .await
            .unwrap();
        assert_eq!(state, "queued");
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        let result = flow_result(&temp, &flow_run);
        settlements.push(
            settled(&temp, &flow_run)
                .into_iter()
                .map(|(step, _, settled, reason)| {
                    let ran = result["steps"][&step]["run_state"] == "succeeded";
                    (step, ran, settled, reason)
                })
                .collect::<Vec<_>>(),
        );
    }
    let ran = |step: &str| (step.to_owned(), true, "ran".to_owned(), None);
    assert_eq!(
        settlements,
        [
            vec![
                ran("list"),
                (
                    "act".to_owned(),
                    false,
                    "skipped".to_owned(),
                    Some("condition".to_owned())
                ),
            ],
            vec![ran("list"), ran("act")],
        ]
    );
    running.stop().await;
}

/// `spec/format/flows.md`, failure and clean-up steps: a failed step under `on_failure: stop`
/// keeps the rest of its list from starting, a step beside it that already started goes on, and
/// the clean-up step still runs once the others settled. The flow ends `failed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_stops_its_list_but_not_its_clean_up_steps() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![
        approve(
            &temp,
            &mut store,
            "fetch",
            &held(&temp, "0115", "fetch", "a", 1),
            None,
        ),
        approve(
            &temp,
            &mut store,
            "beside",
            &held(&temp, "0116", "beside", "b", 0),
            None,
        ),
        approve(
            &temp,
            &mut store,
            "fine",
            &shell("0117", "fine", "exit 0"),
            None,
        ),
    ];
    let block = format!(
        "steps:\n{}{}{}{}",
        step("fetch", "0115", Some("hi"), ""),
        step("beside", "0116", Some("hi"), "    needs: []\n"),
        step("report", "0117", Some("hi"), "    needs: [fetch]\n"),
        step("tidy", "0117", Some("hi"), "    always: true\n"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "fails", Some(2), &block),
        Some((
            pins,
            vec![
                word_grant("fetch", "0115"),
                word_grant("beside", "0116"),
                word_grant("report", "0117"),
                word_grant("tidy", "0117"),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let fetch = step_run_in(&temp, &flow_run, "fetch", "running").await;
    let beside = step_run_in(&temp, &flow_run, "beside", "running").await;
    release(&temp, "a");
    assert_eq!(client.wait_for_run(&fetch).await["state"], "failed");
    let rows = steps_once(&mut client, &flow_run, |rows| {
        rows.iter()
            .any(|row| row.step == "report" && row.settled.is_some())
    })
    .await;
    assert!(
        rows.iter()
            .any(|row| row.step == "tidy" && row.run_id.is_none()),
        "the clean-up step waits for the step beside"
    );
    release(&temp, "b");
    assert_eq!(client.wait_for_run(&beside).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    assert_eq!(
        settled_as(&temp, &flow_run, "report", "[]"),
        ("skipped".to_owned(), Some("stopped_by_failure".to_owned()))
    );
    assert_eq!(
        settled_as(&temp, &flow_run, "tidy", "[]"),
        ("ran".to_owned(), None)
    );
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["steps"]["tidy"]["run_state"], "succeeded");
    assert_eq!(result["continued_past_failure"], false);
    running.stop().await;
}

/// The cases of `spec/results/fixtures/flow-outcomes.json` no test here drives, each with why.
const OUTCOME_CASES_NOT_DRIVEN: &[(&str, &str)] = &[
    (
        "deadline-after-a-cancellation",
        "a cancellation stops the step run in flight, which fails, where the case has every step \
         succeed",
    ),
    (
        "deadline-before-an-unknown-outcome",
        "an unknown outcome is a restart's, which `tests/it/flows.rs` drives with the recovery \
         cases",
    ),
    (
        "unknown-outcome-with-no-deadline",
        "an unknown outcome is a restart's, which `tests/it/flows.rs` drives with the recovery \
         cases",
    ),
];

/// Every case of `spec/results/fixtures/flow-outcomes.json` a flow's own steps and stops can
/// make, through a real runtime: the state and flag the flow ends with, and each step's
/// `failed`, are the case's. Every other case is listed with why, and a case the manifest gains
/// is driven or listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_flow_outcome_case_a_flow_can_make() {
    let manifest = overcoil_fixtures::Manifest::load("results", "flow-outcomes").unwrap();
    let names: Vec<&str> = manifest
        .cases
        .iter()
        .map(|case| case.name.as_str())
        .collect();
    for (name, _) in OUTCOME_CASES_NOT_DRIVEN {
        assert!(names.contains(name), "no case {name}");
    }
    for case in &manifest.cases {
        if OUTCOME_CASES_NOT_DRIVEN
            .iter()
            .any(|(name, _)| *name == case.name)
        {
            continue;
        }
        drive_outcome(
            &case.name,
            &case.input().unwrap()["json"],
            case.expected().unwrap(),
        )
        .await;
    }
}

/// `flow-gates.json`, a clean-up step after a cancellation: the flow's first step is cancelled
/// while it runs, and the clean-up step, claimed after the cancellation, still passes its
/// boundary and runs. The flow ends `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_up_step_runs_after_a_cancellation() {
    let (world, expected) = gate_case("a-clean-up-step-after-a-cancellation");
    assert_eq!(world["flow"]["stopped_by"], "cancellation");
    assert_eq!(world["step_is_cleanup"], true);
    assert_eq!(expected["outcome"], "dispatch");

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![
        approve(
            &temp,
            &mut store,
            "first",
            &held(&temp, "0121", "first", "a", 0),
            None,
        ),
        approve(
            &temp,
            &mut store,
            "target",
            &shell("0122", "target", "exit 0"),
            None,
        ),
    ];
    let block = format!(
        "steps:\n{}{}",
        step("first", "0121", Some("hi"), ""),
        step("target", "0122", Some("hi"), "    always: true\n"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "cleans", None, &block),
        Some((
            pins,
            vec![word_grant("first", "0121"), word_grant("target", "0122")],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let first = step_run_in(&temp, &flow_run, "first", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(client.wait_for_run(&first).await["state"], "cancelled");
    let target = step_run_in(&temp, &flow_run, "target", "succeeded").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    let used: Option<String> = db(&temp)
        .query_row(
            "SELECT confirmation_id FROM dispatch_records WHERE run_id = ?1",
            [&target],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        used, None,
        "its grant let it through, as the case's scope covers it"
    );
    assert_eq!(
        flow_result(&temp, &flow_run)["steps"]["target"]["run_state"],
        "succeeded"
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`, `decision.skip_cleanup`: the person stops a running flow and skips
/// its clean-up steps in one decision on the approval endpoint, so the step in flight is
/// cancelled, no clean-up step runs, each settles skipped with `person_skipped` and the flow ends
/// `cancelled`. After a cancellation the decision cancels nothing more: a clean-up step already
/// claimed runs to its end, and only the ones not yet claimed are skipped. A run that names no
/// run, and a run that is no running flow's, are refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_skips_a_flows_clean_up_steps_in_the_app() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let first = approve(
        &temp,
        &mut store,
        "first",
        &held(&temp, "0161", "first", "a", 0),
        None,
    );
    let slow = approve(
        &temp,
        &mut store,
        "slow",
        &held(&temp, "0162", "slow", "b", 0),
        None,
    );
    let tidy = approve(
        &temp,
        &mut store,
        "tidy",
        &shell("0163", "tidy", "exit 0"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "skips",
            None,
            &format!(
                "steps:\n{}{}",
                step("first", "0161", Some("hi"), ""),
                step("tidy", "0163", Some("hi"), "    always: true\n"),
            ),
        ),
        Some((
            vec![first.clone(), tidy.clone()],
            vec![word_grant("first", "0161"), word_grant("tidy", "0163")],
        )),
    );
    approve(
        &temp,
        &mut store,
        "after",
        &flow(
            OTHER_FLOW,
            "after",
            None,
            &format!(
                "steps:\n{}{}{}",
                step("first", "0161", Some("hi"), ""),
                step("slow", "0162", Some("hi"), "    always: true\n"),
                step("tidy", "0163", Some("hi"), "    always: true\n"),
            ),
        ),
        Some((
            vec![first, slow, tidy],
            vec![
                word_grant("first", "0161"),
                word_grant("slow", "0162"),
                word_grant("tidy", "0163"),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let first_run = step_run_in(&temp, &flow_run, "first", "running").await;
    let skipped = app
        .call("decision.skip_cleanup", json!({"run_id": flow_run}), None)
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    let result = skipped.result.unwrap();
    assert_eq!(result["run_id"], flow_run.as_str());
    assert_eq!(result["cancel"], "requested");
    assert_eq!(result["skipped"], json!(["tidy"]));
    assert!(result["decided_at"].is_string());
    assert_eq!(client.wait_for_run(&first_run).await["state"], "cancelled");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    assert_eq!(
        settled_as(&temp, &flow_run, "tidy", "[]"),
        ("skipped".to_owned(), Some("person_skipped".to_owned()))
    );
    let tidy_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'tidy'",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tidy_runs, 0, "no clean-up step ran");

    // An ended flow, a step run and an unknown run are refused.
    for (run_id, code) in [
        (flow_run.as_str(), "invalid_params"),
        (first_run.as_str(), "invalid_params"),
        ("run_01j8x3n1b3c5d7e9f1g3h5j7k9", "run_not_found"),
    ] {
        let refused = app
            .call("decision.skip_cleanup", json!({"run_id": run_id}), None)
            .await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, code, "{run_id}");
        if code == "invalid_params" {
            assert_eq!(error.field.as_deref(), Some("/params/run_id"), "{run_id}");
        }
    }

    // After a cancellation: the clean-up step claimed since runs to its end, the next is skipped.
    let after = request(&temp, &running, OTHER_FLOW, "f-2").await;
    let first_run = step_run_in(&temp, &after, "first", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": after}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(client.wait_for_run(&first_run).await["state"], "cancelled");
    let slow_run = step_run_in(&temp, &after, "slow", "running").await;
    let skipped = app
        .call("decision.skip_cleanup", json!({"run_id": after}), None)
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    let result = skipped.result.unwrap();
    assert_eq!(result["cancel"], "already_requested");
    assert_eq!(result["skipped"], json!(["tidy"]));
    release(&temp, "b");
    assert_eq!(client.wait_for_run(&slow_run).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&after).await["state"], "cancelled");
    assert_eq!(
        settled_as(&temp, &after, "tidy", "[]"),
        ("skipped".to_owned(), Some("person_skipped".to_owned()))
    );
    running.stop().await;
}

/// `flow-gates.json`, a clean-up step after a revocation: the clean-up step's run waits at its
/// boundary behind a run of its child outside the flow while the admission of another child
/// the flow pins is revoked, so its caller gate cancels it, recording the flow's stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_clean_up_step_runs_after_any_other_stop() {
    let (world, expected) = gate_case("a-clean-up-step-after-a-revocation");
    assert_eq!(world["other_children"]["pins_hold"], false);
    assert_eq!(world["step_is_cleanup"], true);
    assert_eq!(
        (expected["outcome"].as_str(), expected["gate"].as_str()),
        (Some("cancel"), Some("caller"))
    );

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![
        approve(
            &temp,
            &mut store,
            "target",
            &held(&temp, "0123", "target", "go", 0),
            None,
        ),
        approve(
            &temp,
            &mut store,
            "other",
            &shell("0124", "other", "exit 0"),
            None,
        ),
    ];
    let block = format!(
        "steps:\n{}{}",
        step("target", "0123", Some("hi"), "    always: true\n"),
        step("other", "0124", Some("hi"), "    always: true\n"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "cleans", None, &block),
        Some((
            pins,
            vec![word_grant("target", "0123"), word_grant("other", "0124")],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = client
        .call(
            "run.request",
            json!({"command": "target", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let target = step_run_in(&temp, &flow_run, "target", "queued").await;
    temp.open_store()
        .append(
            Payload::Revocation(Revocation {
                capability: None,
                command_id: Some(child_id("0124")),
                generation: Some(1),
                output_folder_id: None,
                principal_id: None,
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: RevocationSubject::Admission,
            }),
            NOW_MS,
        )
        .unwrap();
    release(&temp, "go");
    assert_eq!(client.wait_for_run(&target).await["state"], "cancelled");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    let stopped_by: Option<String> = db(&temp)
        .query_row(
            "SELECT stopped_by FROM flow_step_runs WHERE run_id = ?1",
            [&target],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stopped_by.as_deref(), Some("flow_stopped"));
    assert_eq!(
        settled_as(&temp, &flow_run, "other", "[]"),
        ("skipped".to_owned(), Some("flow_stopped".to_owned()))
    );
    running.stop().await;
}

/// `flow-gates.json`, a run of the same command inside the flow: two steps of one flow run the
/// same child at once, within the flow's `max_parallel`, and neither waits for the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flows_own_runs_of_one_command_dont_conflict() {
    let (world, expected) = gate_case("a-run-of-the-same-command-inside-the-flow");
    assert_eq!(world["conflict"], "inside_flow");
    assert_eq!(expected["outcome"], "dispatch");

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "target",
        &held(&temp, "0125", "target", "a", 0),
        None,
    );
    let block = format!(
        "steps:\n{}{}",
        step("target", "0125", Some("hi"), ""),
        step("twin", "0125", Some("hi"), "    needs: []\n"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "twins", Some(2), &block),
        Some((
            vec![pin],
            vec![word_grant("target", "0125"), word_grant("twin", "0125")],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "target", "running").await;
    step_run_in(&temp, &flow_run, "twin", "running").await;
    release(&temp, "a");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §4.9 and `flow-gates.json`, an `exclusive` name held: a step whose child declares a
/// name waits in `queued` while a run of another command declaring it is past its boundary, in
/// another flow or its own, and `run.steps` names that run as the one ahead of it. Runs sharing
/// a name never overlap.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn commands_sharing_an_exclusive_name_never_run_at_once() {
    let (world, expected) = gate_case("an-exclusive-name-held");
    assert_eq!(world["exclusive_name_held_by_another_command"], true);
    assert_eq!(
        (expected["outcome"].as_str(), expected["gate"].as_str()),
        (Some("queue"), Some("exclusive"))
    );

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let disk = "exclusive: [disk]\n";
    let wait = |name: &str| {
        format!(
            "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
            file(&temp, name).display()
        )
    };
    let holder = approve(
        &temp,
        &mut store,
        "holder",
        &outlasting(work("0131", "holder", disk, &wait("a"))),
        None,
    );
    let target = approve(
        &temp,
        &mut store,
        "target",
        &work("0132", "target", disk, "exit 0"),
        None,
    );
    let apart = approve(
        &temp,
        &mut store,
        "apart",
        &work("0133", "apart", "exclusive: [other]\n", "exit 0"),
        None,
    );
    let first = approve(
        &temp,
        &mut store,
        "first",
        &outlasting(work("0134", "first", disk, &wait("b"))),
        None,
    );
    approve(
        &temp,
        &mut store,
        "holds",
        &flow(
            OTHER_FLOW,
            "holds",
            None,
            &format!("steps:\n{}", step("holder", "0131", None, "")),
        ),
        Some((vec![holder], vec![grant("holder", "0131", &[])])),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "waits",
            Some(2),
            &format!(
                "steps:\n{}{}",
                step("target", "0132", None, ""),
                step("apart", "0133", None, "    needs: []\n"),
            ),
        ),
        Some((
            vec![target.clone(), apart],
            vec![grant("target", "0132", &[]), grant("apart", "0133", &[])],
        )),
    );
    approve(
        &temp,
        &mut store,
        "inside",
        &flow(
            THIRD_FLOW,
            "inside",
            Some(2),
            &format!(
                "steps:\n{}{}",
                step("first", "0134", None, ""),
                step("second", "0132", None, "    needs: []\n"),
            ),
        ),
        Some((
            vec![first, target],
            vec![grant("first", "0134", &[]), grant("second", "0132", &[])],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let holds = request(&temp, &running, OTHER_FLOW, "f-1").await;
    let held_run = step_run_in(&temp, &holds, "holder", "running").await;
    let waits = request(&temp, &running, FLOW, "f-2").await;
    let target_run = step_run_in(&temp, &waits, "target", "queued").await;
    // A step whose child declares another name runs beside it.
    step_run_in(&temp, &waits, "apart", "succeeded").await;
    let rows = steps(&mut client, &waits).await;
    let row = rows.iter().find(|row| row.step == "target").unwrap();
    let waiting = row.waiting.as_ref().unwrap();
    assert_eq!(waiting.on, WaitingOn::RunAhead);
    assert_eq!(waiting.run_ids, std::slice::from_ref(&held_run));
    release(&temp, "a");
    assert_eq!(client.wait_for_run(&waits).await["state"], "succeeded");
    let (_, holder_ended) = span(&temp, &held_run);
    let (target_started, _) = span(&temp, &target_run);
    assert!(target_started >= holder_ended, "the runs never overlapped");

    // Inside one flow too: the second step waits for the first, which holds the name.
    let inside = request(&temp, &running, THIRD_FLOW, "f-3").await;
    let first_run = step_run_in(&temp, &inside, "first", "running").await;
    let second_run = step_run_in(&temp, &inside, "second", "queued").await;
    let rows = steps(&mut client, &inside).await;
    let row = rows.iter().find(|row| row.step == "second").unwrap();
    assert_eq!(
        row.waiting.as_ref().map(|waiting| waiting.run_ids.clone()),
        Some(vec![first_run.clone()])
    );
    release(&temp, "b");
    assert_eq!(client.wait_for_run(&inside).await["state"], "succeeded");
    let (_, first_ended) = span(&temp, &first_run);
    let (second_started, _) = span(&temp, &second_run);
    assert!(second_started >= first_ended, "the runs never overlapped");
    running.stop().await;
}

/// `spec/policy/flows.md`, conflicts and `exclusive`: a name is a one-at-a-time resource, so two
/// runs of one child declaring it never run at once either, though a flow's own runs of one
/// command don't conflict: two steps naming the child wait for each other, and so do a fan-out's
/// items, each queued behind the run that holds the name with `run.steps` naming it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_command_holding_an_exclusive_name_runs_once_at_a_time() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held = |suffix: &str, name: &str, members: &str, release: &str| {
        outlasting(work(
            suffix,
            name,
            &format!("{members}exclusive: [disk]\n"),
            &format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                file(&temp, release).display()
            ),
        ))
    };
    let twice = approve(
        &temp,
        &mut store,
        "twice",
        &held("0151", "twice", "", "a"),
        None,
    );
    let each = approve(
        &temp,
        &mut store,
        "each",
        &held(
            "0152",
            "each",
            "params:\n  - name: word\n    type: text\n",
            "b",
        ),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "twice",
            Some(2),
            &format!(
                "steps:\n{}{}",
                step("one", "0151", None, ""),
                step("two", "0151", None, "    needs: []\n"),
            ),
        ),
        Some((
            vec![twice],
            vec![grant("one", "0151", &[]), grant("two", "0151", &[])],
        )),
    );
    approve(
        &temp,
        &mut store,
        "fans",
        &flow(
            OTHER_FLOW,
            "fans",
            Some(2),
            &format!(
                "steps:\n{}",
                step(
                    "each",
                    "0152",
                    None,
                    "    for_each: {over: {literal: [a, b]}, as: name, max_items: 2, max_parallel: 2}\n    inputs: {word: {each: name, path: \"\"}}\n",
                )
            ),
        ),
        Some((vec![each], vec![grant("each", "0152", &["word"])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let twice = request(&temp, &running, FLOW, "f-1").await;
    let one_run = step_run_in(&temp, &twice, "one", "running").await;
    let two_run = step_run_in(&temp, &twice, "two", "queued").await;
    let rows = steps_once(&mut client, &twice, |rows| {
        waits_on(rows, "two", &[]) == Some(WaitingOn::RunAhead)
    })
    .await;
    let row = rows.iter().find(|row| row.step == "two").unwrap();
    assert_eq!(
        row.waiting.as_ref().map(|waiting| waiting.run_ids.clone()),
        Some(vec![one_run.clone()])
    );
    release(&temp, "a");
    assert_eq!(client.wait_for_run(&twice).await["state"], "succeeded");
    let (_, one_ended) = span(&temp, &one_run);
    let (two_started, _) = span(&temp, &two_run);
    assert!(two_started >= one_ended, "the steps never overlapped");

    let fans = request(&temp, &running, OTHER_FLOW, "f-2").await;
    let first = item_in(&temp, &fans, "each", "[0]", "running").await;
    let second = item_in(&temp, &fans, "each", "[1]", "queued").await;
    let rows = steps_once(&mut client, &fans, |rows| {
        waits_on(rows, "each", &[1]) == Some(WaitingOn::RunAhead)
    })
    .await;
    let row = rows
        .iter()
        .find(|row| row.step == "each" && row.items == [1])
        .unwrap();
    assert_eq!(
        row.waiting.as_ref().map(|waiting| waiting.run_ids.clone()),
        Some(vec![first.clone()])
    );
    release(&temp, "b");
    assert_eq!(client.wait_for_run(&fans).await["state"], "succeeded");
    let (_, first_ended) = span(&temp, &first);
    let (second_started, _) = span(&temp, &second);
    assert!(second_started >= first_ended, "the items never overlapped");
    running.stop().await;
}

/// `spec/format/flows.md`, fan-out, and `ARCHITECTURE.md` §10.2: a fan-out runs one step run per item of
/// its list, at most its `max_parallel` live at once, each binding its item, and the flow
/// collects their outputs. A list longer than `max_items` fails the step without running any
/// item, and an empty list runs none and fails nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fan_out_runs_each_item_within_its_bounds() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let list = approve(
        &temp,
        &mut store,
        "list",
        &work(
            "0141",
            "list",
            "outputs:\n  type: object\n  required: [names]\n  properties:\n    names: {type: array, maxItems: 8, items: {type: string, maxLength: 8}}\n",
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"names\": [\"a\", \"b\", \"c\"]}}' > \"$OC_RESULT\"",
        ),
        None,
    );
    let each = approve(
        &temp,
        &mut store,
        "each",
        &outlasting(work(
            "0142",
            "each",
            "params:\n  - name: word\n    type: text\noutputs:\n  type: object\n  required: [said]\n  properties:\n    said: {type: string, maxLength: 8}\n",
            &format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {{\"said\": \"%s\"}}}}' \"$OC_WORD\" > \"$OC_RESULT\"",
                file(&temp, "go").display()
            ),
        )),
        None,
    );
    let fan_out = |over: &str| {
        format!(
            "    for_each: {{over: {over}, as: name, max_items: 3, max_parallel: 2}}\n    inputs: {{word: {{each: name, path: \"\"}}}}\n"
        )
    };
    let block = format!(
        "steps:\n{}{}outputs:\n  said: {{from: each, collect: /said}}\n",
        step("list", "0141", None, ""),
        step(
            "each",
            "0142",
            None,
            &format!(
                "    when: {{step: list, assert: {{check: count, path: /names, min: 1}}}}\n{}",
                fan_out("{from: list, output: /names}")
            ),
        ),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "fans", Some(4), &block),
        Some((
            vec![list, each.clone()],
            vec![grant("list", "0141", &[]), grant("each", "0142", &["word"])],
        )),
    );
    approve(
        &temp,
        &mut store,
        "over",
        &flow(
            OTHER_FLOW,
            "over",
            Some(4),
            &format!(
                "steps:\n{}",
                step("each", "0142", None, &fan_out("{literal: [a, b, c, d]}"))
            ),
        ),
        Some((vec![each.clone()], vec![grant("each", "0142", &["word"])])),
    );
    approve(
        &temp,
        &mut store,
        "none",
        &flow(
            THIRD_FLOW,
            "none",
            None,
            &format!(
                "steps:\n{}",
                step("each", "0142", None, &fan_out("{literal: []}"))
            ),
        ),
        Some((vec![each], vec![grant("each", "0142", &["word"])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let fans = request(&temp, &running, FLOW, "f-1").await;
    item_in(&temp, &fans, "each", "[0]", "running").await;
    item_in(&temp, &fans, "each", "[1]", "running").await;
    let rows = steps_once(&mut client, &fans, |rows| {
        waits_on(rows, "each", &[2]) == Some(WaitingOn::MaxParallel)
    })
    .await;
    assert!(
        rows.iter()
            .any(|row| row.step == "each" && row.items.is_empty() && row.fans_out),
        "the step's row as a whole comes before its items'"
    );
    // Each item is labelled by its element of the list `list` reported, which the flow holds
    // while it runs; the row as a whole names no item.
    let labels = |rows: &[StepRow]| {
        rows.iter()
            .filter(|row| row.step == "each")
            .map(|row| (row.items.clone(), row.item_label.clone()))
            .collect::<Vec<_>>()
    };
    let named = |label: &str| Some(label.to_owned());
    assert_eq!(
        labels(&rows),
        [
            (vec![], None),
            (vec![0], named("a")),
            (vec![1], named("b")),
            (vec![2], named("c")),
        ]
    );
    release(&temp, "go");
    assert_eq!(client.wait_for_run(&fans).await["state"], "succeeded");
    // Once the flow ended, what `list` reported is gone, and with it the labels.
    assert!(
        labels(&steps(&mut client, &fans).await)
            .iter()
            .all(|(_, label)| label.is_none())
    );
    let result = flow_result(&temp, &fans);
    assert_eq!(result["outputs"], json!({"said": ["a", "b", "c"]}));
    let items = result["steps"]["each"]["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| (item["run_state"].clone(), item["inputs"]["word"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!("succeeded"), json!("a")),
            (json!("succeeded"), json!("b")),
            (json!("succeeded"), json!("c")),
        ]
    );

    // Four items where three are the most: refused before any item runs.
    let over = request(&temp, &running, OTHER_FLOW, "f-2").await;
    assert_eq!(client.wait_for_run(&over).await["state"], "failed");
    assert_eq!(
        settled(&temp, &over),
        [(
            "each".to_owned(),
            "[]".to_owned(),
            "refused".to_owned(),
            Some("too_many_items".to_owned())
        )]
    );
    let ran: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_step_runs WHERE flow_run_id = ?1",
            [&over],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(ran, 0, "no item ran and the list wasn't truncated");

    let none = request(&temp, &running, THIRD_FLOW, "f-3").await;
    assert_eq!(client.wait_for_run(&none).await["state"], "succeeded");
    let result = flow_result(&temp, &none);
    assert_eq!(result["steps"]["each"]["settled"], "ran");
    assert_eq!(result["steps"]["each"]["failed"], false);
    assert_eq!(result["steps"]["each"]["items"], json!([]));
    running.stop().await;
}

/// The coordinator reads a flow's view again at every move, and each reading makes as many reads
/// of the store however many step runs the flow has made, and parses the flow's plan only once:
/// a fan-out of twelve items is read as one of two is, over at least the two moves each item
/// needs, its claim and its boundary, the later ones after most of its items settled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flows_reads_at_each_move_dont_grow_with_its_step_runs() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let each = approve(
        &temp,
        &mut store,
        "each",
        &work(
            "0181",
            "each",
            "params:\n  - name: word\n    type: text\n",
            "exit 0",
        ),
        None,
    );
    let fan_out = |id: &str, name: &str, items: usize| {
        let list = (0..items)
            .map(|item| format!("w{item}"))
            .collect::<Vec<_>>()
            .join(", ");
        flow(
            id,
            name,
            Some(4),
            &format!(
                "steps:\n{}",
                step(
                    "each",
                    "0181",
                    None,
                    &format!(
                        "    for_each: {{over: {{literal: [{list}]}}, as: name, max_items: {items}, max_parallel: 4}}\n    inputs: {{word: {{each: name, path: \"\"}}}}\n"
                    ),
                )
            ),
        )
    };
    for (id, name, items) in [(FLOW, "few", 2), (OTHER_FLOW, "many", 12)] {
        approve(
            &temp,
            &mut store,
            name,
            &fan_out(id, name, items),
            Some((vec![each.clone()], vec![grant("each", "0181", &["word"])])),
        );
    }
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let few = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&few).await["state"], "succeeded");
    let many = request(&temp, &running, OTHER_FLOW, "f-2").await;
    assert_eq!(client.wait_for_run(&many).await["state"], "succeeded");
    let ran: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_step_runs WHERE flow_run_id = ?1",
            [&many],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(ran, 12);

    let (few, many) = (running.flow_reads(&few), running.flow_reads(&many));
    assert!(many.views >= 2 * 12, "{many:?}");
    assert_eq!(
        many.reads, few.reads,
        "every reading of the larger flow made as many reads as one of the smaller"
    );
    assert_eq!(few.parses, 1, "{few:?}");
    assert_eq!(many.parses, 1, "{many:?}");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A flow whose fan-out had two items running
/// ends `interrupted_unknown`, and the restart settles each row from what it holds: the fan-out's
/// row as a whole `ran` and failed, as its running items did, its item waiting on `max_parallel`
/// skipped with `flow_interrupted`; a second fan-out whose list was read but none of whose items
/// began `ran` and didn't fail, its items skipped; and a scope with no services whose inner
/// fan-out's list was read, none of its items begun, `ran` and didn't fail, as that fan-out did.
/// `run.steps` reads the rows as the flow result reports them, and nothing runs again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_settles_a_fan_outs_row_from_its_items() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let each = approve(
        &temp,
        &mut store,
        "each",
        &outlasting(work(
            "0171",
            "each",
            "params:\n  - name: word\n    type: text\n",
            &format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; exit 0",
                file(&temp, "never").display()
            ),
        )),
        None,
    );
    let fan_out = |over: &str, item: &str| {
        format!(
            "    for_each: {{over: {{literal: {over}}}, as: {item}, max_items: 3, max_parallel: 2}}\n    \
             inputs: {{word: {{each: {item}, path: \"\"}}}}\n"
        )
    };
    let block = format!(
        "steps:\n{}{}  - id: group\n    needs: []\n    steps:\n{}",
        step("each", "0171", None, &fan_out("[a, b, c]", "letter")),
        step(
            "quiet",
            "0171",
            None,
            &format!("    needs: []\n{}", fan_out("[d, e]", "other"))
        ),
        step("nested", "0171", None, &fan_out("[f, g]", "third"))
            .lines()
            .map(|line| format!("    {line}\n"))
            .collect::<String>(),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "restarted", Some(2), &block),
        Some((
            vec![each],
            vec![
                grant("each", "0171", &["word"]),
                grant("quiet", "0171", &["word"]),
                grant("nested", "0171", &["word"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    item_in(&temp, &flow_run, "each", "[0]", "running").await;
    item_in(&temp, &flow_run, "each", "[1]", "running").await;
    steps_once(&mut client, &flow_run, |rows| {
        waits_on(rows, "each", &[2]) == Some(WaitingOn::MaxParallel)
            && waits_on(rows, "quiet", &[1]) == Some(WaitingOn::MaxParallel)
            && waits_on(rows, "nested", &[1]) == Some(WaitingOn::MaxParallel)
    })
    .await;
    drop(client);
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(
        client.wait_for_run(&flow_run).await["state"],
        "interrupted_unknown"
    );
    let ran = |failed: bool| ("ran".to_owned(), None, Some(failed));
    let interrupted = || {
        (
            "skipped".to_owned(),
            Some("flow_interrupted".to_owned()),
            Some(false),
        )
    };
    let expected = [
        ("each", vec![], ran(true)),
        ("each", vec![0], ran(true)),
        ("each", vec![1], ran(true)),
        ("each", vec![2], interrupted()),
        ("quiet", vec![], ran(false)),
        ("quiet", vec![0], interrupted()),
        ("quiet", vec![1], interrupted()),
        ("group", vec![], ran(false)),
        ("nested", vec![], ran(false)),
        ("nested", vec![0], interrupted()),
        ("nested", vec![1], interrupted()),
    ];
    let rows = steps(&mut client, &flow_run).await;
    rows_as_reported(&rows, &flow_result(&temp, &flow_run), &expected);
    // A literal list is read again after the restart and the flow's end, so its items keep
    // their labels; the rows as a whole name none.
    let labels: Vec<(&str, Option<&str>)> = rows
        .iter()
        .map(|row| (row.step.as_str(), row.item_label.as_deref()))
        .collect();
    assert_eq!(
        labels,
        [
            ("each", None),
            ("each", Some("a")),
            ("each", Some("b")),
            ("each", Some("c")),
            ("quiet", None),
            ("quiet", Some("d")),
            ("quiet", Some("e")),
            ("group", None),
            ("nested", None),
            ("nested", Some("f")),
            ("nested", Some("g")),
        ]
    );
    let step_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_step_runs WHERE flow_run_id = ?1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(step_runs, 2, "no item ran again");
    running.stop().await;
}

/// The deadline stop settles a row that holds others from what it holds, as a restart does. At
/// the flow's deadline the fan-out `each` has one item done and two running: its row as a whole
/// waits for them, which the deadline stops, and then `ran` and failed. A second fan-out whose list
/// was read but none of whose items began `ran` and didn't fail, its items skipped with
/// `flow_deadline`; a scope with no services whose inner fan-out's list was read `ran`, as that
/// fan-out did; and the clean-up step, which no deadline leaves to run, is skipped with
/// `flow_deadline`. `run.steps` reads the rows as the flow result reports them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deadline_settles_a_fan_outs_row_from_its_items() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let each = approve(
        &temp,
        &mut store,
        "each",
        &outlasting(work(
            "0172",
            "each",
            "params:\n  - name: word\n    type: text\n",
            &format!(
                "[ \"$OC_WORD\" = a ] && exit 0; while [ ! -e '{}' ]; do /bin/sleep 0.01; done; \
                 exit 0",
                file(&temp, "never").display()
            ),
        )),
        None,
    );
    let fan_out = |over: &str, item: &str| {
        format!(
            "    for_each: {{over: {{literal: {over}}}, as: {item}, max_items: 3, max_parallel: 2}}\n    \
             inputs: {{word: {{each: {item}, path: \"\"}}}}\n"
        )
    };
    let block = format!(
        "steps:\n{}{}  - id: group\n    needs: []\n    steps:\n{}{}",
        step("each", "0172", None, &fan_out("[a, b, c]", "letter")),
        step(
            "quiet",
            "0172",
            None,
            &format!("    needs: []\n{}", fan_out("[d, e]", "other"))
        ),
        step("nested", "0172", None, &fan_out("[f, g]", "third"))
            .lines()
            .map(|line| format!("    {line}\n"))
            .collect::<String>(),
        step("tidy", "0172", Some("z"), "    always: true\n"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow_within(FLOW, "deadline", Some(2), 60, &block),
        Some((
            vec![each],
            vec![
                grant("each", "0172", &["word"]),
                grant("quiet", "0172", &["word"]),
                grant("nested", "0172", &["word"]),
                grant("tidy", "0172", &["word"]),
            ],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    item_in(&temp, &flow_run, "each", "[1]", "running").await;
    item_in(&temp, &flow_run, "each", "[2]", "running").await;
    steps_once(&mut client, &flow_run, |rows| {
        rows.iter()
            .any(|row| row.step == "each" && row.items == [0] && row.settled.is_some())
            && waits_on(rows, "quiet", &[0]) == Some(WaitingOn::MaxParallel)
            && waits_on(rows, "nested", &[0]) == Some(WaitingOn::MaxParallel)
    })
    .await;
    clock.0.fetch_add(61_000, Ordering::SeqCst);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "timed_out");
    let ran = |failed: bool| ("ran".to_owned(), None, Some(failed));
    let deadline = || {
        (
            "skipped".to_owned(),
            Some("flow_deadline".to_owned()),
            Some(false),
        )
    };
    let expected = [
        ("each", vec![], ran(true)),
        ("each", vec![0], ran(false)),
        ("each", vec![1], ran(true)),
        ("each", vec![2], ran(true)),
        ("quiet", vec![], ran(false)),
        ("quiet", vec![0], deadline()),
        ("quiet", vec![1], deadline()),
        ("group", vec![], ran(false)),
        ("nested", vec![], ran(false)),
        ("nested", vec![0], deadline()),
        ("nested", vec![1], deadline()),
        ("tidy", vec![], deadline()),
    ];
    let rows = steps(&mut client, &flow_run).await;
    rows_as_reported(&rows, &flow_result(&temp, &flow_run), &expected);
    running.stop().await;
}
