//! Several runs of one flow at once, with a real runtime (`spec/policy/flows.md`, conflicts and
//! `exclusive`): while the person allows the flow several runs, a step doesn't wait for a run of
//! its command inside another run of the flow, at any depth of sub-flows, a service's included.
//! It still waits for a run of its command outside the flow, for a detached run and for an
//! `exclusive` name, and waits again once the flow runs one at a time.

#![cfg(debug_assertions)]

use crate::flow_services::helpers::*;
use crate::support;

use serde_json::{Value, json};

use overcoil_runtime::serve::{Running, start};
use support::{Client, OUTLASTING_SECONDS, Temp};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a4e1";
const SUB: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a4e2";

#[cfg(test)]
mod several {
    use super::*;

    /// The person allows the command several runs at once, or returns it to one at a time.
    pub async fn allow(running: &Running, command_id: &str, several: bool) {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let decided = app
            .call(
                "decision.command_settings",
                json!({"command_id": command_id, "allow_parallel_runs": several}),
                None,
            )
            .await;
        assert!(decided.ok, "{:?}", decided.error);
    }

    /// Requests a run on the protocol endpoint, answering its ID.
    pub async fn ask(client: &mut Client, command_id: &str, inputs: Value, key: &str) -> String {
        let asked = client
            .call(
                "run.request",
                json!({"command": command_id, "inputs": inputs, "expected_schema_digest": null}),
                Some(key),
            )
            .await;
        assert!(asked.ok, "{key}: {:?}", asked.error);
        asked.result.unwrap()["run_id"].as_str().unwrap().to_owned()
    }

    /// The runs `run.steps` says the queued run of `step` waits for.
    pub async fn waits_for(client: &mut Client, flow_run: &str, step: &str) -> Vec<String> {
        let listed = client
            .call("run.steps", json!({"run_id": flow_run}), None)
            .await;
        assert!(listed.ok, "{:?}", listed.error);
        let result = listed.result.unwrap();
        let row = result["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["step"] == step)
            .unwrap_or_else(|| panic!("no row of {step}"));
        assert_eq!(row["waiting"]["on"], "run_ahead", "{row}");
        serde_json::from_value(row["waiting"]["run_ids"].clone()).unwrap()
    }

    /// A step calling the child `suffix` with no inputs.
    pub fn call(name: &str, suffix: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n",
            child_id(suffix)
        )
    }

    /// A child that waits until the test releases `name`.
    pub fn holds(temp: &Temp, suffix: &str, child: &str, name: &str) -> Vec<u8> {
        work(
            suffix,
            child,
            &[],
            &format!("{}exit 0", wait_for(temp, name)),
        )
    }

    /// The `flow-gates.json` case's `conflict` and outcome.
    pub fn gate_case(name: &str) -> (Value, Value) {
        let manifest = overcoil_fixtures::Manifest::load("policy", "flow-gates").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("no case {name}"));
        let edits = case.input().unwrap()["json"]["world"]["edits"].clone();
        let conflict = edits
            .as_array()
            .unwrap()
            .iter()
            .find(|edit| edit["set"] == "/conflict")
            .unwrap()["value"]
            .clone();
        (conflict, case.expected().unwrap()["outcome"].clone())
    }
}

use several::*;

/// Two runs of a flow the person allows several runs, each with a service that lasts the whole
/// run, go side by side. Their inner steps wait only for a run of their command requested on its
/// own, as `run.steps` says, and start together once it ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_runs_of_a_flow_with_a_service_go_side_by_side() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = approve(
        &temp,
        &mut store,
        "server",
        &service(
            "0591",
            "server",
            "",
            SERVING,
            "printf '{\"port\":5181}' > \"$OC_READY\"; exec /bin/sleep 3600",
        ),
        None,
    );
    let inner = approve(
        &temp,
        &mut store,
        "inner",
        &holds(&temp, "0592", "inner", "inner"),
        None,
    );
    let block = format!(
        "steps:\n  - id: site\n    services:\n      - id: server\n        command: {{id: \
         \"{}\"}}\n    steps:\n      - id: inner\n        command: {{id: \"{}\"}}\n",
        child_id("0591"),
        child_id("0592"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "resolve", OUTLASTING_SECONDS, "", &block),
        Some((
            vec![server, inner],
            vec![grant("server", "0591", &[]), grant("inner", "0592", &[])],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    allow(&running, FLOW, true).await;
    let alone = ask(&mut client, &child_id("0592"), json!({}), "alone").await;
    client.wait_until_running(&alone).await;
    let first = ask(&mut client, FLOW, json!({}), "first").await;
    let second = ask(&mut client, FLOW, json!({}), "second").await;
    let mut servers = Vec::new();
    for flow_run in [&first, &second] {
        servers.push(step_run_in(&temp, flow_run, "server", "running").await);
        step_run_in(&temp, flow_run, "inner", "queued").await;
        assert_eq!(
            waits_for(&mut client, flow_run, "inner").await,
            std::slice::from_ref(&alone),
            "only the run of the command outside the flow is waited for"
        );
    }
    for server in &servers {
        assert_eq!(run_of(&temp, server).0, "running", "both services serve");
    }

    let stopped = client
        .call("run.cancel", json!({"run_id": alone}), None)
        .await;
    assert!(stopped.ok, "{:?}", stopped.error);
    let first_inner = step_run_in(&temp, &first, "inner", "running").await;
    step_run_in(&temp, &second, "inner", "running").await;
    assert_eq!(run_of(&temp, &first_inner).0, "running", "both at once");
    release(&temp, "inner");
    for flow_run in [&first, &second] {
        assert_eq!(client.wait_for_run(flow_run).await["state"], "succeeded");
    }
    running.stop().await;
}

/// An `exclusive` name holds between the runs of a flow that allows several: the second run's
/// step waits for the first's, and `run.steps` names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exclusive_name_still_holds_between_two_runs_of_a_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let writes = approve(
        &temp,
        &mut store,
        "writes",
        &command(
            "0593",
            "writes",
            &format!("timeout_seconds: {OUTLASTING_SECONDS}\nexclusive: [disk]\n"),
            &format!("{}exit 0", wait_for(&temp, "disk")),
        ),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "writing",
            OUTLASTING_SECONDS,
            "",
            &format!("steps:\n{}", call("writes", "0593")),
        ),
        Some((vec![writes], vec![grant("writes", "0593", &[])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    allow(&running, FLOW, true).await;
    let first = ask(&mut client, FLOW, json!({}), "first").await;
    let holder = step_run_in(&temp, &first, "writes", "running").await;
    let second = ask(&mut client, FLOW, json!({}), "second").await;
    step_run_in(&temp, &second, "writes", "queued").await;
    assert_eq!(waits_for(&mut client, &second, "writes").await, [holder]);
    release(&temp, "disk");
    for flow_run in [&first, &second] {
        assert_eq!(client.wait_for_run(flow_run).await["state"], "succeeded");
    }
    running.stop().await;
}

/// The two `flow-gates.json` cases of another run of the flow: a step runs beside a run of its
/// command inside another run of the flow while the person allows it several, waits for it once
/// the flow runs one at a time again, and goes on when the person allows several again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_setting_in_force_at_a_steps_boundary_decides() {
    assert_eq!(
        gate_case("a-run-inside-another-run-of-a-flow-that-allows-several"),
        (
            json!("another_run_of_a_flow_that_allows_several"),
            json!("dispatch")
        )
    );
    assert_eq!(
        gate_case("a-run-inside-another-run-of-a-flow-that-runs-one-at-a-time"),
        (json!("another_run_of_the_flow"), json!("queue"))
    );
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let before = approve(
        &temp,
        &mut store,
        "before",
        &holds(&temp, "0594", "before", "before"),
        None,
    );
    let target = approve(
        &temp,
        &mut store,
        "target",
        &holds(&temp, "0595", "target", "target"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "steps",
            OUTLASTING_SECONDS,
            "",
            &format!(
                "steps:\n{}{}",
                call("before", "0594"),
                call("target", "0595")
            ),
        ),
        Some((
            vec![before, target],
            vec![grant("before", "0594", &[]), grant("target", "0595", &[])],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    allow(&running, FLOW, true).await;
    release(&temp, "before");
    let first = ask(&mut client, FLOW, json!({}), "first").await;
    let ahead = step_run_in(&temp, &first, "target", "running").await;
    std::fs::remove_file(file(&temp, "before")).unwrap();
    let second = ask(&mut client, FLOW, json!({}), "second").await;
    step_run_in(&temp, &second, "before", "running").await;

    allow(&running, FLOW, false).await;
    release(&temp, "before");
    step_run_in(&temp, &second, "target", "queued").await;
    assert_eq!(
        waits_for(&mut client, &second, "target").await,
        std::slice::from_ref(&ahead)
    );

    allow(&running, FLOW, true).await;
    step_run_in(&temp, &second, "target", "running").await;
    assert_eq!(run_of(&temp, &ahead).0, "running", "both at once");
    release(&temp, "target");
    for flow_run in [&first, &second] {
        assert_eq!(client.wait_for_run(flow_run).await["state"], "succeeded");
    }
    running.stop().await;
}

/// The setting of the outer flow reaches into its sub-flows: two runs of it each run the
/// sub-flow, and the sub-flow's own step, at once, while a run of the sub-flow requested on its
/// own is still waited for. The sub-flow itself still runs one at a time for the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flows_setting_reaches_the_steps_of_its_sub_flows() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let inner = approve(
        &temp,
        &mut store,
        "inner",
        &holds(&temp, "0596", "inner", "inner"),
        None,
    );
    let sub = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "inside",
            OUTLASTING_SECONDS,
            "",
            &format!("steps:\n{}", call("inner", "0596")),
        ),
        Some((vec![inner], vec![grant("inner", "0596", &[])])),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "outside",
            OUTLASTING_SECONDS,
            "",
            &format!("steps:\n  - id: nested\n    flow: {{id: \"{SUB}\"}}\n"),
        ),
        Some((vec![sub], vec![flow_grant("nested", SUB)])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    allow(&running, FLOW, true).await;
    let alone = ask(&mut client, SUB, json!({}), "alone").await;
    step_run_in(&temp, &alone, "inner", "running").await;
    let first = ask(&mut client, FLOW, json!({}), "first").await;
    let second = ask(&mut client, FLOW, json!({}), "second").await;
    for flow_run in [&first, &second] {
        step_run_in(&temp, flow_run, "nested", "queued").await;
        assert_eq!(
            waits_for(&mut client, flow_run, "nested").await,
            std::slice::from_ref(&alone)
        );
    }
    let stopped = client
        .call("run.cancel", json!({"run_id": alone}), None)
        .await;
    assert!(stopped.ok, "{:?}", stopped.error);
    let mut inside = Vec::new();
    for flow_run in [&first, &second] {
        let nested = step_run_in(&temp, flow_run, "nested", "running").await;
        inside.push(step_run_in(&temp, &nested, "inner", "running").await);
    }
    for run_id in &inside {
        assert_eq!(run_of(&temp, run_id).0, "running", "both at once");
    }
    let again = client
        .call(
            "run.request",
            json!({"command": SUB, "inputs": {}, "expected_schema_digest": null}),
            Some("again"),
        )
        .await;
    assert_eq!(again.error.unwrap().code, "already_running");
    release(&temp, "inner");
    for flow_run in [&first, &second] {
        assert_eq!(client.wait_for_run(flow_run).await["state"], "succeeded");
    }
    running.stop().await;
}

/// A detached run is a run of its own, inside no flow run: the one a second run of the flow
/// hands off waits for the first's, though the flow allows several runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_runs_of_two_runs_of_a_flow_still_wait_for_each_other() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let handed = approve(
        &temp,
        &mut store,
        "handed",
        &holds(&temp, "0597", "handed", "handed"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "handing",
            OUTLASTING_SECONDS,
            "  - name: key\n    type: text\n",
            &format!(
                "steps:\n{}    detach: {{dedupe_key: {{input: key}}, max_live: 2, max_per_day: \
                 9}}\n",
                call("hand", "0597")
            ),
        ),
        Some((vec![handed], vec![grant("hand", "0597", &[])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    allow(&running, FLOW, true).await;
    let first = ask(&mut client, FLOW, json!({"key": "a"}), "first").await;
    let ahead = step_run_in(&temp, &first, "hand", "running").await;
    let second = ask(&mut client, FLOW, json!({"key": "b"}), "second").await;
    assert_eq!(client.wait_for_run(&second).await["state"], "succeeded");
    let behind = step_run_in(&temp, &second, "hand", "queued").await;
    assert_eq!(run_of(&temp, &ahead).0, "running");
    release(&temp, "handed");
    for run_id in [&ahead, &behind] {
        assert_eq!(client.wait_for_run(run_id).await["state"], "succeeded");
    }
    assert!(ended_at(&temp, &behind) >= ended_at(&temp, &ahead));
    running.stop().await;
}
