//! A flow's steps that run version 2 work commands, with a real runtime (`spec/format/flows.md`,
//! `spec/results/run-directories.md`, `spec/results/flows.md`): a `json` value reaches the child
//! as a file its binding and an `argv` reference name, and a run record reports it as itself; a
//! step run gets its flow's scratch folder and its flow's run ID; the child's outputs are read
//! from its result file against its declaration, and outputs it doesn't report fail the step;
//! a `path` input's `within` is checked as the step binds it and again at its dispatch; a later
//! step reads an earlier step's outputs and deliverables, and the flow its own outputs, through
//! `{from}` bindings; and `keep` decides which step artifacts outlive the flow. The flows and
//! children are approved by writing their admissions, as the app's approval would, and the
//! flows are requested in process, as only a debug build can.

#![cfg(debug_assertions)]

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, BoundValue, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, StepGrant, UnattendedVerdict,
};
use support::{BOUND, Client, NOW_MS, OUTLASTING_SECONDS, Temp, outlasting, variant};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c1";
const OTHER_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2c2";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child's command ID from its suffix.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory the tests' children write into and read from.
    pub fn base(temp: &Temp) -> PathBuf {
        temp.support.parent().unwrap().to_path_buf()
    }

    /// A version 2 work command with the ID suffix `suffix`, working in `cwd`, declaring the
    /// parameters and outputs given as YAML, and running `argv`.
    pub fn work(
        suffix: &str,
        name: &str,
        cwd: &Path,
        params: &str,
        outputs: &str,
        argv: &Value,
    ) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\n\
             cwd: '{}'\ntimeout_seconds: 30\nparams:\n{params}{outputs}---\n\n# A child\n\n\
             Runs one process.\n\n## Run\n\n```argv\n{}\n```\n",
            child_id(suffix),
            cwd.display(),
            serde_json::to_string(argv).unwrap(),
        )
        .into_bytes()
    }

    /// A flow with the ID `id`, its parameters as YAML list items and its `flow` block.
    pub fn flow(id: &str, name: &str, params: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {OUTLASTING_SECONDS}\nparams:\n{params}---\n\n# A flow\n\n\
             Runs its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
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

    /// A step's `allow_scoped` grant: `exact` holding each literal or default, `any_valid`
    /// naming each parameter bound from anything else.
    pub fn grant(
        step: &str,
        suffix: &str,
        exact: &[(&str, &str)],
        any_valid: &[&str],
    ) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: any_valid.iter().map(|name| (*name).to_owned()).collect(),
                exact: exact
                    .iter()
                    .map(|(name, value)| {
                        ((*name).to_owned(), BoundValue::Text((*value).to_owned()))
                    })
                    .collect::<BoundInputs>(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    /// The flow's step runs in claim order: the step and the run's ID.
    pub fn step_runs(temp: &Temp, flow_run_id: &str) -> Vec<(String, String)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.step, s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The run ID of the flow's step run of `step`, once there is one in `state`.
    pub async fn step_run_in(temp: &Temp, flow_run_id: &str, step: &str, state: &str) -> String {
        tokio::time::timeout(BOUND, async {
            loop {
                let found: Option<String> = db(temp)
                    .query_row(
                        "SELECT s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                         WHERE s.flow_run_id = ?1 AND s.step = ?2 AND r.state = ?3",
                        [flow_run_id, step, state],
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
        .unwrap_or_else(|_| panic!("no step run of {step} reached {state}"))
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

    /// The run's record as `run.status` reports it.
    pub async fn status(client: &mut Client, run_id: &str) -> Map<String, Value> {
        let answered = client
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        assert!(answered.ok, "{:?}", answered.error);
        answered.result.unwrap()["run"].as_object().unwrap().clone()
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// Requests the flow `id` with `inputs` as the built-in principal, answering its run's ID
    /// once the request queued it.
    pub async fn request(temp: &Temp, running: &Running, id: &str, inputs: Value) -> String {
        let (run_id, state) = running
            .request_flow(
                &temp.credential().principal_id,
                id,
                inputs.as_object().unwrap(),
                &format!("request-{id}"),
            )
            .await
            .unwrap();
        assert_eq!(state, "queued");
        run_id
    }
}

use helpers::*;

/// A flow's `json` input bound to a version 2 child's `json` parameter: the child reads it from
/// the file its binding and its `argv` reference name, inside its run's input directory, and it
/// gets its flow's scratch folder and its flow's run ID. The flow's run, the step run and the
/// flow result report the value as itself. The child's outputs are accepted against its
/// declaration. A value the flow's own schema refuses is refused before anything is recorded.
#[tokio::test]
async fn a_version_2_child_gets_its_json_value_as_a_file_and_its_flows_bindings() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let seen = base(&temp).join("seen");
    let script = format!(
        "test -d \"$OC_FLOW_DIR\" && \
         printf '%s\\n%s\\n%s\\n%s\\n' \"$OC_FLOW_DIR\" \"$OC_PARENT_RUN_ID\" \"$OC_INPUT_DIR\" \"$1\" > '{seen}' && \
         cat \"$OC_SHAPE\" > '{seen}-shape' && \
         printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Seen\", \"outputs\": {{\"tag\": \"%s\"}}}}' \"$OC_TAG\" > \"$OC_RESULT\"",
        seen = seen.display(),
    );
    let child = work(
        "0101",
        "shape",
        Path::new("/tmp"),
        "  - name: shape\n    type: json\n    schema: {type: object, required: [size], properties: {size: {type: integer}}}\n  - name: tag\n    type: text\n    default: plain\n",
        "outputs:\n  type: object\n  required: [tag]\n  properties:\n    tag: {type: string, maxLength: 16}\n",
        &json!(["/bin/sh", "-c", script, "sh", {"param": "shape"}]),
    );
    let pin = approve(&temp, &mut store, "shape", &child, None);
    let block = format!(
        "steps:\n  - id: read\n    command: {{id: \"{}\"}}\n    inputs: {{shape: {{input: shape}}}}\nresult: [read]\n",
        child_id("0101")
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "shaped",
            "  - name: shape\n    type: json\n    schema: {type: object, required: [size], properties: {size: {type: integer}}}\n",
            &block,
        ),
        Some((
            vec![pin],
            vec![grant("read", "0101", &[("tag", "plain")], &["shape"])],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let refused = running
        .request_flow(
            &temp.credential().principal_id,
            FLOW,
            json!({"shape": {"size": "2"}}).as_object().unwrap(),
            "refused",
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, "invalid_input");
    assert_eq!(refused.details["constraint"], "schema");
    let recorded: i64 = db(&temp)
        .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(recorded, 0);

    let flow_run = request(
        &temp,
        &running,
        FLOW,
        json!({"shape": {"size": 2, "a": [true]}}),
    )
    .await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["inputs"], json!({"shape": {"a": [true], "size": 2}}));

    let [(step, step_run)] = step_runs(&temp, &flow_run).try_into().unwrap();
    assert_eq!(step, "read");
    let inputs_dir = temp.support.join("runs").join(&step_run).join("inputs");
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        format!(
            "{}\n{flow_run}\n{}\n{}\n",
            temp.support.join("flows").join(&flow_run).display(),
            inputs_dir.display(),
            inputs_dir.join("shape.json").display(),
        )
    );
    assert_eq!(
        std::fs::read_to_string(base(&temp).join("seen-shape")).unwrap(),
        r#"{"a":[true],"size":2}"#
    );
    let step_status = status(&mut client, &step_run).await;
    assert_eq!(step_status["state"], "succeeded");
    assert_eq!(
        step_status["task_outcome"],
        json!({"status": "complete", "result_file": "valid", "outputs_accepted": true})
    );
    assert!(
        status(&mut client, &flow_run).await["task_outcome"]
            .get("outputs_accepted")
            .is_none(),
        "a flow that declares no outputs says nothing of them"
    );
    assert_eq!(
        step_status["inputs"],
        json!({"shape": {"a": [true], "size": 2}, "tag": "plain"})
    );
    // The variables the run received, as its prepared invocation recorded them.
    let environment: Vec<(String, String)> = step_status["environment"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|variable| {
            [
                "OC_FLOW_DIR",
                "OC_PARENT_RUN_ID",
                "OC_INPUT_DIR",
                "OC_SHAPE",
                "OC_TAG",
            ]
            .contains(&variable["name"].as_str().unwrap())
        })
        .map(|variable| {
            (
                variable["name"].as_str().unwrap().to_owned(),
                variable["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        environment,
        [
            ("OC_FLOW_DIR", "baseline"),
            ("OC_INPUT_DIR", "baseline"),
            ("OC_PARENT_RUN_ID", "baseline"),
            ("OC_SHAPE", "param"),
            ("OC_TAG", "param"),
        ]
        .map(|(name, source)| (name.to_owned(), source.to_owned()))
    );
    let result = client
        .call("result.get", json!({"run_id": step_run}), None)
        .await;
    assert!(result.ok, "{:?}", result.error);
    assert_eq!(
        result.result.unwrap()["result"]["outputs"],
        json!({"tag": "plain"})
    );
    let composed = flow_result(&temp, &flow_run);
    assert_eq!(composed["result_step"], "read");
    assert_eq!(composed["summary"], "Seen");
    assert_eq!(
        composed["steps"]["read"]["inputs"],
        json!({"shape": {"a": [true], "size": 2}, "tag": "plain"})
    );
    running.stop().await;
}

/// `spec/results/result-file.md`: a run of a command that declares outputs fails its task when
/// none were accepted, whatever its routine reported, so a step whose child reports outputs that
/// break the declaration, or leaves no result file, fails. The flow goes on past both under
/// `continue`, and says so.
#[tokio::test]
async fn outputs_a_version_2_child_doesnt_report_fail_its_step() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let outputs = "outputs:\n  type: object\n  required: [count]\n  properties:\n    count: {type: integer}\n";
    let wrong = work(
        "0102",
        "wrong",
        Path::new("/tmp"),
        "  - name: word\n    type: text\n    default: hi\n",
        outputs,
        &json!([
            "/bin/sh",
            "-c",
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"count\": \"two\"}}' > \"$OC_RESULT\""
        ]),
    );
    let silent = work(
        "0103",
        "silent",
        Path::new("/tmp"),
        "  - name: word\n    type: text\n    default: hi\n",
        outputs,
        &json!(["/usr/bin/true"]),
    );
    let wrong_pin = approve(&temp, &mut store, "wrong", &wrong, None);
    let silent_pin = approve(&temp, &mut store, "silent", &silent, None);
    let block = format!(
        "steps:\n  - id: wrong\n    on_failure: continue\n    command: {{id: \"{}\"}}\n  - id: silent\n    on_failure: continue\n    command: {{id: \"{}\"}}\n",
        child_id("0102"),
        child_id("0103"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "unaccepted",
            "  - name: word\n    type: text\n    default: hi\n",
            &block,
        ),
        Some((
            vec![wrong_pin, silent_pin],
            vec![
                grant("wrong", "0102", &[("word", "hi")], &[]),
                grant("silent", "0103", &[("word", "hi")], &[]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, json!({})).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let composed = flow_result(&temp, &flow_run);
    assert_eq!(composed["continued_past_failure"], true);
    for (step, run_id) in step_runs(&temp, &flow_run) {
        let settlement = &composed["steps"][&step];
        assert_eq!(settlement["failed"], true, "{step}");
        assert_eq!(settlement["run_state"], "succeeded", "{step}");
        assert_eq!(settlement["task_status"], "failed", "{step}");
        let record = status(&mut client, &run_id).await;
        assert_eq!(record["task_outcome"]["status"], "failed", "{step}");
        assert_eq!(record["task_outcome"]["outputs_accepted"], false, "{step}");
    }
    // The routine's own status stays in the result beside the outputs the engine refused.
    let wrong_run = step_runs(&temp, &flow_run)[0].1.clone();
    let result = client
        .call("result.get", json!({"run_id": wrong_run}), None)
        .await
        .result
        .unwrap();
    assert_eq!(result["result"]["status"], "complete");
    assert_eq!(result["result"]["outputs"], Value::Null);
    assert_eq!(
        result["task_outcome"],
        json!({"status": "failed", "result_file": "valid", "outputs_accepted": false})
    );
    running.stop().await;
}

/// `spec/format/parameters.md`, `within`: a path input must lie under one of its roots once
/// every link is followed. A value outside them refuses the step as it binds, so no run is
/// requested; a link made outside after the step bound, while its run waited for a slot, refuses
/// the run at its dispatch with `invalid_input`, and the step fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn within_is_checked_as_a_step_binds_and_again_at_its_dispatch() {
    let temp = Temp::new();
    let work_dir = base(&temp).join("work");
    let elsewhere = base(&temp).join("elsewhere");
    std::fs::create_dir_all(work_dir.join("inside")).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let child = work(
        "0104",
        "kept",
        &work_dir,
        &format!(
            "  - name: folder\n    type: path\n    within: ['{}']\n",
            work_dir.join("inside").display()
        ),
        "",
        &json!(["/usr/bin/true"]),
    );
    let pin = approve(&temp, &mut store, "kept", &child, None);
    let release = base(&temp).join("release");
    let held = outlasting(variant(
        "0105",
        "held",
        &serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                release.display()
            ),
        ]))
        .unwrap(),
    ));
    approve(&temp, &mut store, "held", &held, None);
    for (id, name, value) in [
        (FLOW, "outside", "../elsewhere"),
        (OTHER_FLOW, "later", "inside/link"),
    ] {
        let block = format!(
            "steps:\n  - id: keep\n    command: {{id: \"{}\"}}\n    inputs: {{folder: \"{value}\"}}\n",
            child_id("0104")
        );
        approve(
            &temp,
            &mut store,
            name,
            &flow(
                id,
                name,
                "  - name: word\n    type: text\n    default: hi\n",
                &block,
            ),
            Some((
                vec![pin.clone()],
                vec![grant("keep", "0104", &[("folder", value)], &[])],
            )),
        );
    }
    drop(store);

    let mut config = temp.config();
    config.limits = overcoil_runtime::gates::Limits {
        running: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;

    let outside = request(&temp, &running, FLOW, json!({})).await;
    assert_eq!(client.wait_for_run(&outside).await["state"], "failed");
    assert_eq!(
        settled(&temp, &outside),
        [(
            "keep".to_owned(),
            "refused".to_owned(),
            Some("invalid_binding".to_owned())
        )]
    );
    assert!(step_runs(&temp, &outside).is_empty());

    // A run outside the flow holds the one running slot, so the step's run waits for it.
    let holding = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("held-1"),
        )
        .await;
    assert!(holding.ok, "{:?}", holding.error);
    let holding = holding.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let later = request(&temp, &running, OTHER_FLOW, json!({})).await;
    let waiting = step_run_in(&temp, &later, "keep", "queued").await;
    std::os::unix::fs::symlink(&elsewhere, work_dir.join("inside").join("link")).unwrap();
    std::fs::write(&release, b"").unwrap();
    assert_eq!(client.wait_for_run(&holding).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&later).await["state"], "failed");
    let record = status(&mut client, &waiting).await;
    assert_eq!(record["state"], "rejected");
    assert_eq!(record["rejection"]["code"], "invalid_input");
    assert_eq!(record["rejection"]["details"]["constraint"], "within");
    running.stop().await;
}

/// `spec/results/run-directories.md`, the input directory: the runtime writes a `json` value's
/// file after the dispatch commit and before the spawn. When it can't, the run ends `failed`
/// with no process, and its step fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_json_file_that_cant_be_written_ends_the_run_without_a_process() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let ran = base(&temp).join("ran");
    let child = work(
        "0116",
        "shape",
        Path::new("/tmp"),
        "  - name: shape\n    type: json\n    schema: {type: object}\n",
        "",
        &json!(["/usr/bin/touch", ran.to_string_lossy()]),
    );
    let pin = approve(&temp, &mut store, "shape", &child, None);
    let release = base(&temp).join("release");
    let held = outlasting(variant(
        "0117",
        "held",
        &serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                release.display()
            ),
        ]))
        .unwrap(),
    ));
    approve(&temp, &mut store, "held", &held, None);
    let block = format!(
        "steps:\n  - id: read\n    command: {{id: \"{}\"}}\n    inputs: {{shape: {{input: shape}}}}\n",
        child_id("0116")
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "unwritten",
            "  - name: shape\n    type: json\n    schema: {type: object}\n",
            &block,
        ),
        Some((vec![pin], vec![grant("read", "0116", &[], &["shape"])])),
    );
    drop(store);

    let mut config = temp.config();
    config.limits = overcoil_runtime::gates::Limits {
        running: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    // A run outside the flow holds the one running slot, so the step's run waits for it.
    let holding = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("held-1"),
        )
        .await;
    assert!(holding.ok, "{:?}", holding.error);
    let holding = holding.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let flow_run = request(&temp, &running, FLOW, json!({"shape": {"size": 1}})).await;
    let waiting = step_run_in(&temp, &flow_run, "read", "queued").await;
    // A file where the input directory goes, so the directory can't be created.
    let run_dir = temp.support.join("runs").join(&waiting);
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::write(run_dir.join("inputs"), b"").unwrap();
    std::fs::write(&release, b"").unwrap();
    assert_eq!(client.wait_for_run(&holding).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    let record = status(&mut client, &waiting).await;
    assert_eq!(record["state"], "failed");
    assert_eq!(record["process_outcome"]["exit_code"], Value::Null);
    assert!(
        record["process_outcome"]["spawn_error"]
            .as_str()
            .is_some_and(|error| error.contains("inputs")),
        "{record:?}"
    );
    assert_eq!(record["task_outcome"], Value::Null);
    assert!(!ran.exists(), "no process started");
    running.stop().await;
}

/// `spec/format/flows.md`, bindings: a later step reads a value at a pointer in an earlier step's
/// outputs and the resolved path of its deliverable with a label, and the flow's own output reads
/// the later step's outputs. The flow reports its outputs once every one is available.
#[tokio::test]
async fn a_step_reads_an_earlier_steps_outputs_and_deliverables() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let tag = "  - name: tag\n    type: text\n    default: plain\n";
    let scan = work(
        "0107",
        "scan",
        Path::new("/tmp"),
        tag,
        "outputs:\n  type: object\n  required: [words]\n  properties:\n    words: {type: array, maxItems: 4, items: {type: string, maxLength: 16}}\n",
        &json!([
            "/bin/sh",
            "-c",
            "printf 'alpha beta' > \"$OC_ARTIFACT_DIR/report.md\" && printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"deliverables\": [{\"path\": \"report.md\", \"label\": \"report\"}], \"outputs\": {\"words\": [\"alpha\", \"beta\"]}}' > \"$OC_RESULT\""
        ]),
    );
    let using = work(
        "0108",
        "use",
        Path::new("/tmp"),
        "  - name: word\n    type: text\n  - name: report\n    type: path\n    kind: file\n",
        "outputs:\n  type: object\n  required: [word]\n  properties:\n    word: {type: string, maxLength: 16}\n",
        &json!([
            "/bin/sh",
            "-c",
            "test -f \"$OC_REPORT\" && printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"word\": \"%s\"}}' \"$OC_WORD\" > \"$OC_RESULT\""
        ]),
    );
    let scan_pin = approve(&temp, &mut store, "scan", &scan, None);
    let use_pin = approve(&temp, &mut store, "use", &using, None);
    let block = format!(
        "steps:\n  - id: scan\n    command: {{id: \"{}\"}}\n  - id: use\n    command: {{id: \"{}\"}}\n    inputs:\n      word: {{from: scan, output: /words/1}}\n      report: {{from: scan, deliverable: report}}\noutputs:\n  said: {{from: use, output: /word}}\nresult: [use]\n",
        child_id("0107"),
        child_id("0108"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "reads", tag, &block),
        Some((
            vec![scan_pin, use_pin],
            vec![
                grant("scan", "0107", &[("tag", "plain")], &[]),
                grant("use", "0108", &[], &["word", "report"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let composed = flow_result(&temp, &flow_run);
    assert_eq!(composed["outputs"], json!({"said": "beta"}));
    assert_eq!(composed["task_status"], "complete");
    assert_eq!(
        status(&mut client, &flow_run).await["task_outcome"]["outputs_accepted"],
        true
    );
    let scan_run = step_runs(&temp, &flow_run)[0].1.clone();
    let report = std::fs::canonicalize(&temp.support)
        .unwrap()
        .join("runs")
        .join(&scan_run)
        .join("artifacts")
        .join("report.md");
    assert_eq!(
        composed["steps"]["use"]["inputs"],
        json!({"word": "beta", "report": report.to_string_lossy()})
    );
    running.stop().await;
}

/// `spec/format/flows.md`, when an input isn't available: a step whose outputs weren't accepted
/// has none, so a step that reads them is skipped with `input_unavailable` without failing, and
/// a flow output that reads them leaves the flow's outputs null, which fails its task
/// (`spec/results/flows.md`).
#[tokio::test]
async fn a_step_that_reads_outputs_not_available_is_skipped() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let tag = "  - name: tag\n    type: text\n    default: plain\n";
    let refused = work(
        "0109",
        "refused",
        Path::new("/tmp"),
        tag,
        "outputs:\n  type: object\n  required: [word]\n  properties:\n    word: {type: string, maxLength: 16}\n",
        &json!([
            "/bin/sh",
            "-c",
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"word\": 7}}' > \"$OC_RESULT\""
        ]),
    );
    let reader = work(
        "0110",
        "reader",
        Path::new("/tmp"),
        "  - name: word\n    type: text\n",
        "",
        &json!(["/usr/bin/true"]),
    );
    let refused_pin = approve(&temp, &mut store, "refused", &refused, None);
    let reader_pin = approve(&temp, &mut store, "reader", &reader, None);
    let block = format!(
        "steps:\n  - id: first\n    on_failure: continue\n    command: {{id: \"{}\"}}\n  - id: second\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{from: first, output: /word}}}}\noutputs:\n  word: {{from: first, output: /word}}\n",
        child_id("0109"),
        child_id("0110"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "unavailable", tag, &block),
        Some((
            vec![refused_pin, reader_pin],
            vec![
                grant("first", "0109", &[("tag", "plain")], &[]),
                grant("second", "0110", &[], &["word"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, json!({})).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &flow_run),
        [
            ("first".to_owned(), "ran".to_owned(), None),
            (
                "second".to_owned(),
                "skipped".to_owned(),
                Some("input_unavailable".to_owned())
            ),
        ]
    );
    let composed = flow_result(&temp, &flow_run);
    assert_eq!(composed["outputs"], Value::Null);
    assert_eq!(composed["task_status"], "failed");
    assert_eq!(
        status(&mut client, &flow_run).await["task_outcome"]["outputs_accepted"],
        false
    );
    assert_eq!(composed["steps"]["second"]["failed"], false);
    assert_eq!(step_runs(&temp, &flow_run).len(), 1);
    running.stop().await;
}

/// `spec/results/result-file.md`, accepted outputs: a child that keeps metadata only stores no
/// result, yet the outputs it reported are accepted once its result was read, so a later step and
/// the flow's own outputs read them. What it reported lasts as long as the flow's run.
#[tokio::test]
async fn a_child_that_keeps_metadata_only_still_passes_its_outputs_on() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let tag = "  - name: tag\n    type: text\n    default: plain\n";
    let quiet = work(
        "0114",
        "quiet",
        Path::new("/tmp"),
        tag,
        "outputs:\n  type: object\n  required: [word]\n  properties:\n    word: {type: string, maxLength: 16}\n",
        &json!([
            "/bin/sh",
            "-c",
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"word\": \"gamma\"}}' > \"$OC_RESULT\""
        ]),
    );
    let echo = work(
        "0115",
        "echo",
        Path::new("/tmp"),
        "  - name: word\n    type: text\n",
        "outputs:\n  type: object\n  required: [word]\n  properties:\n    word: {type: string, maxLength: 16}\n",
        &json!([
            "/bin/sh",
            "-c",
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"word\": \"%s\"}}' \"$OC_WORD\" > \"$OC_RESULT\""
        ]),
    );
    let quiet_pin = approve(&temp, &mut store, "quiet", &quiet, None);
    let echo_pin = approve(&temp, &mut store, "echo", &echo, None);
    let block = format!(
        "steps:\n  - id: quiet\n    command: {{id: \"{}\"}}\n  - id: echo\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{from: quiet, output: /word}}}}\noutputs:\n  first: {{from: quiet, output: /word}}\n  second: {{from: echo, output: /word}}\n",
        child_id("0114"),
        child_id("0115"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "quietly", tag, &block),
        Some((
            vec![quiet_pin, echo_pin],
            vec![
                grant("quiet", "0114", &[("tag", "plain")], &[]),
                grant("echo", "0115", &[], &["word"]),
            ],
        )),
    );
    drop(store);
    temp.decide_retention(overcoil_store::policy::RetentionSettings {
        metadata_only: true,
        ..support::retention(Some(child_id("0114")))
    });

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let composed = flow_result(&temp, &flow_run);
    assert_eq!(
        composed["outputs"],
        json!({"first": "gamma", "second": "gamma"})
    );
    assert_eq!(
        status(&mut client, &flow_run).await["task_outcome"]["outputs_accepted"],
        true
    );
    let quiet_run = step_runs(&temp, &flow_run)[0].1.clone();
    let record = status(&mut client, &quiet_run).await;
    assert_eq!(
        record["task_outcome"],
        json!({"status": "complete", "result_file": "valid", "outputs_accepted": true})
    );
    let result = client
        .call("result.get", json!({"run_id": quiet_run}), None)
        .await;
    assert_eq!(
        result.error.map(|error| error.code).as_deref(),
        Some("payload_expired"),
        "the child keeps metadata only"
    );
    let reported: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_step_runs WHERE flow_run_id = ?1
               AND (outputs_json IS NOT NULL OR deliverables_json IS NOT NULL)",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reported, 0, "what the steps reported ended with the flow");
    running.stop().await;
}

/// The `keep.json` case this file drives, which rests on top-level command steps alone.
const KEEP_CASE_DRIVEN: &str = "deliverables-of-kept-steps";

/// The `keep.json` cases no test drives, each with why: every case is driven or listed here, so
/// a new one can't go unnoticed.
const KEEP_CASES_NOT_DRIVEN: &[(&str, &str)] = &[];

/// The `keep.json` cases other files drive: `tests/it/flow_polls.rs` the one that takes a retry,
/// `tests/it/detached.rs` the one that hands a run off and takes an offer, and
/// `tests/it/sub_flows.rs` the one that rests on sub-flow steps.
const KEEP_CASES_DRIVEN_APART: &[&str] = &[
    "every-item-and-the-last-attempt",
    "detached-and-taken-runs",
    "sub-flow-kept-and-not",
];

/// `spec/results/fixtures/keep.json`, the case that rests on top-level command steps alone:
/// when the flow ends, a step `keep` names keeps its deliverables, and every other artifact of
/// every step run is removed with the reason `flow_ended`. Every other case is driven apart
/// (`KEEP_CASES_DRIVEN_APART`) or listed in `KEEP_CASES_NOT_DRIVEN` with why.
#[tokio::test]
async fn keep_decides_which_step_artifacts_outlive_the_flow() {
    let manifest = overcoil_fixtures::Manifest::load("results", "keep").unwrap();
    for case in &manifest.cases {
        assert!(
            case.name == KEEP_CASE_DRIVEN
                || KEEP_CASES_DRIVEN_APART.contains(&case.name.as_str())
                || KEEP_CASES_NOT_DRIVEN
                    .iter()
                    .any(|(name, _)| *name == case.name),
            "{} is neither driven nor listed as not driven",
            case.name
        );
    }
    for name in KEEP_CASES_NOT_DRIVEN
        .iter()
        .map(|(name, _)| name)
        .chain(KEEP_CASES_DRIVEN_APART)
    {
        assert!(
            manifest.cases.iter().any(|case| case.name == *name),
            "no case {name}"
        );
    }
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == KEEP_CASE_DRIVEN)
        .unwrap();
    let input = &case.input().unwrap()["json"];
    let expected = case.expected().unwrap();

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let mut pins = Vec::new();
    let mut grants = Vec::new();
    let mut block = "steps:\n".to_owned();
    let mut steps = Vec::new();
    for (index, run) in input["runs"].as_array().unwrap().iter().enumerate() {
        let step = run["step"].as_str().unwrap();
        let suffix = format!("02{index:02}");
        let mut script = String::new();
        for artifact in run["artifacts"].as_array().unwrap() {
            let path = artifact.as_str().unwrap();
            script.push_str(&format!(
                "mkdir -p \"$(dirname \"$OC_ARTIFACT_DIR/{path}\")\" && printf x > \"$OC_ARTIFACT_DIR/{path}\" && "
            ));
        }
        let deliverables: Vec<Value> = run["deliverables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| json!({"path": path, "label": path}))
            .collect();
        let result =
            json!({"overcoil_result": 1, "status": "complete", "deliverables": deliverables});
        script.push_str(&format!("printf '%s' '{result}' > \"$OC_RESULT\""));
        let child = variant(
            &suffix,
            step,
            &serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        );
        pins.push(approve(&temp, &mut store, step, &child, None));
        grants.push(grant(step, &suffix, &[("word", "hello")], &[]));
        block.push_str(&format!(
            "  - id: {step}\n    command: {{id: \"{}\"}}\n",
            child_id(&suffix)
        ));
        steps.push((run["run"].as_str().unwrap().to_owned(), step.to_owned()));
    }
    block.push_str(&format!("keep: {}\n", input["keep"]));
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "keeps",
            "  - name: word\n    type: text\n    default: hi\n",
            &block,
        ),
        Some((pins, grants)),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, json!({})).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    // The case names each step's run; the flow's runs are found by their steps.
    let run_ids: Vec<(String, String)> = step_runs(&temp, &flow_run);
    let case_run = |run_id: &str| {
        let step = &run_ids.iter().find(|(_, id)| id == run_id).unwrap().0;
        steps
            .iter()
            .find(|(_, named)| named == step)
            .unwrap()
            .0
            .clone()
    };
    let db = db(&temp);
    let mut statement = db
        .prepare("SELECT run_id, path, removal_reason FROM artifacts ORDER BY run_id, path")
        .unwrap();
    let artifacts: Vec<(String, String, Option<String>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut kept: Vec<Value> = artifacts
        .iter()
        .filter(|(_, _, removed)| removed.is_none())
        .map(|(run_id, path, _)| json!({"run": case_run(run_id), "path": path}))
        .collect();
    kept.sort_by_key(|artifact| artifact.to_string());
    assert_eq!(Value::Array(kept), expected["kept"]);
    let expired: usize = input["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["artifacts"].as_array().unwrap().len())
        .sum::<usize>()
        - expected["kept"].as_array().unwrap().len();
    assert_eq!(
        artifacts
            .iter()
            .filter(|(_, _, removed)| removed.as_deref() == Some("flow_ended"))
            .count(),
        expired
    );
    running.stop().await;
}
