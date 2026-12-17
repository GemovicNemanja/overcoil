//! Flow cases with a real runtime (`spec/results/examples.md`, flow cases;
//! `spec/results/verification.md`, a flow case; `ARCHITECTURE.md` §7.4): a flow's saved case is checked
//! against the flow and what each child declares as it is written, and its verification runs the
//! flow's own run through the flow's boundary and then plays each step against its stub, so
//! conditions, bindings, fan-out, failure handling and the flow's outputs are judged and no child
//! runs. The flows and children are approved by writing their admissions, as the app's approval
//! would.

#![cfg(debug_assertions)]

use crate::support;

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use overcoil_fixtures::Manifest;
use overcoil_format::v2::{Kind, StepBody};
use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, RunPolicyRecord, UnattendedVerdict,
};
use support::{Client, NOW_MS, Temp};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e1";
const ASKING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e2";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child's command ID from its suffix.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The file a child's run would leave beside the support directory, which no flow case's
    /// run may create.
    pub fn marker(temp: &Temp, name: &str) -> std::path::PathBuf {
        temp.support.parent().unwrap().join(format!("{name}.ran"))
    }

    /// A version 2 work command that leaves its marker when it runs, declaring the parameters
    /// and outputs given as YAML.
    pub fn work(temp: &Temp, suffix: &str, name: &str, params: &str, outputs: &str) -> Vec<u8> {
        let argv = json!(["/usr/bin/touch", marker(temp, name)]);
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 30\nparams:\n{params}{outputs}---\n\n# A child\n\n\
             Runs one process.\n\n## Run\n\n```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&argv).unwrap(),
        )
        .into_bytes()
    }

    /// The flow the tests verify: it scans, archives what the scan found when it found
    /// anything, notes each file it found, two at a time and past a failure, and always notes
    /// that it is done; it reports what the archive reported, taking the archive's report, or
    /// the scan's when the archive didn't run.
    pub fn tidy() -> Vec<u8> {
        let block = format!(
            "steps:\n\
             \x20 - id: scan\n    command: {{id: \"{scan}\"}}\n    inputs: {{area: {{input: area}}}}\n\
             \x20 - id: archive\n    when: {{step: scan, assert: {{check: count, path: /files, min: 1}}}}\n\
             \x20   command: {{id: \"{archive}\"}}\n    inputs: {{files: {{from: scan, output: /files}}}}\n\
             \x20 - id: each\n    needs: [scan]\n    on_failure: continue\n\
             \x20   for_each: {{over: {{from: scan, output: /files}}, as: file, max_items: 5, max_parallel: 2}}\n\
             \x20   command: {{id: \"{note}\"}}\n    inputs: {{word: {{each: file, path: \"\"}}}}\n\
             \x20 - id: done\n    always: true\n    command: {{id: \"{note}\"}}\n    inputs: {{word: done}}\n\
             outputs:\n  archived: {{from: archive, output: /archived}}\n\
             result: [archive, scan]\n",
            scan = child_id("7001"),
            archive = child_id("7002"),
            note = child_id("7003"),
        );
        format!(
            "---\novercoil: 2\nid: \"{FLOW}\"\nname: tidy\ntitle: Tidy\nrisk: low\n\
             timeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n\
             ---\n\n# Tidy\n\nScans and archives.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// A flow whose steps put the person in front of their children: a waiting step that notes
    /// what the scan found, and an offer to archive it.
    pub fn asking() -> Vec<u8> {
        let block = format!(
            "steps:\n\
             \x20 - id: scan\n    command: {{id: \"{scan}\"}}\n    inputs: {{area: {{input: area}}}}\n\
             \x20 - id: confirm\n    person: wait\n    wait_seconds: 600\n\
             \x20   command: {{id: \"{note}\"}}\n    inputs: {{word: hello}}\n\
             \x20 - id: archive\n    needs: [scan]\n    person: offer\n\
             \x20   command: {{id: \"{archive}\"}}\n    inputs: {{files: {{from: scan, output: /files}}}}\n",
            scan = child_id("7001"),
            archive = child_id("7002"),
            note = child_id("7003"),
        );
        format!(
            "---\novercoil: 2\nid: \"{ASKING}\"\nname: asking\ntitle: Asking\nrisk: low\n\
             timeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n\
             ---\n\n# Asking\n\nAsks the person.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// The ID of [`sweep`].
    pub const SWEEP: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e3";

    /// A flow over [`tidy`]'s children whose fan-out stops at its first failure, one item at a
    /// time, and whose clean-up step fans out over the same list.
    pub fn sweep() -> Vec<u8> {
        let block = format!(
            "steps:\n\
             \x20 - id: scan\n    command: {{id: \"{scan}\"}}\n    inputs: {{area: {{input: area}}}}\n\
             \x20 - id: each\n    needs: [scan]\n\
             \x20   for_each: {{over: {{from: scan, output: /files}}, as: file, max_items: 5, max_parallel: 1}}\n\
             \x20   command: {{id: \"{note}\"}}\n    inputs: {{word: {{each: file, path: \"\"}}}}\n\
             \x20 - id: tail\n    needs: [scan]\n    always: true\n\
             \x20   for_each: {{over: {{from: scan, output: /files}}, as: left, max_items: 5, max_parallel: 1}}\n\
             \x20   command: {{id: \"{note}\"}}\n    inputs: {{word: {{each: left, path: \"\"}}}}\n\
             result: [scan]\n",
            scan = child_id("7001"),
            note = child_id("7003"),
        );
        format!(
            "---\novercoil: 2\nid: \"{SWEEP}\"\nname: sweep\ntitle: Sweep\nrisk: low\n\
             timeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n\
             ---\n\n# Sweep\n\nNotes each file.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// The ID of [`watch`].
    pub const WATCH: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e4";

    /// A flow over [`tidy`]'s children that polls the scan until it counts nothing left, notes
    /// once the poll is over, retrying that note once when it fails, and always notes that it is
    /// done.
    pub fn watch() -> Vec<u8> {
        let block = format!(
            "steps:\n\
             \x20 - id: scan\n    command: {{id: \"{scan}\"}}\n    inputs: {{area: {{input: area}}}}\n\
             \x20   poll: {{every_seconds: 10, max_seconds: 60, until: {{check: equals, path: /count, value: 0}}}}\n\
             \x20 - id: after\n    needs: [scan]\n    command: {{id: \"{note}\"}}\n    inputs: {{word: after}}\n\
             \x20   retry: {{attempts: 1, states: [failed]}}\n\
             \x20 - id: done\n    always: true\n    command: {{id: \"{note}\"}}\n    inputs: {{word: done}}\n\
             result: [scan]\n",
            scan = child_id("7001"),
            note = child_id("7003"),
        );
        format!(
            "---\novercoil: 2\nid: \"{WATCH}\"\nname: watch\ntitle: Watch\nrisk: low\n\
             timeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n\
             ---\n\n# Watch\n\nWaits for the scan to drain.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// The children of [`tidy`].
    pub fn children(temp: &Temp) -> Vec<(&'static str, Vec<u8>)> {
        vec![
            (
                "scan",
                work(
                    temp,
                    "7001",
                    "scan",
                    "  - {name: area, type: text, max_length: 32}\n",
                    "outputs:\n  type: object\n  required: [files, count]\n  properties:\n    \
                     files: {type: array, maxItems: 10, items: {type: string, maxLength: 64}}\n    \
                     count: {type: integer, minimum: 0}\n",
                ),
            ),
            (
                "archive",
                work(
                    temp,
                    "7002",
                    "archive",
                    "  - name: files\n    type: json\n    schema: {type: array, maxItems: 10, items: {type: string, maxLength: 64}}\n  - {name: dry_run, type: boolean, default: false}\n",
                    "outputs:\n  type: object\n  required: [archived]\n  properties:\n    \
                     archived: {type: integer, minimum: 0}\n",
                ),
            ),
            (
                "note",
                work(
                    temp,
                    "7003",
                    "note",
                    "  - {name: word, type: text, max_length: 16}\n",
                    "",
                ),
            ),
        ]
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

    /// Writes a command file and, unless `admit` is false, admits it as the app would, under
    /// `allow_scoped` with `any_valid` and, for a flow, pinning `children`; answers its pin.
    pub fn approve(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        children: Option<Vec<ChildPin>>,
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
                    flow: children.map(|mut children| {
                        children.sort_by(|a, b| a.command_id.cmp(&b.command_id));
                        children.dedup();
                        Box::new(FlowAdmission {
                            children,
                            effective_risk: Risk::Low,
                            step_grants: Vec::new(),
                            unattended: UnattendedVerdict {
                                eligible: false,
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

    /// A root holding [`tidy`], [`asking`], [`sweep`], [`watch`] and their children, every one
    /// approved, or the children alone, with [`tidy`] unapproved, when `approve_flow` is false.
    pub fn world(approve_flow: bool) -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pins: Vec<ChildPin> = children(&temp)
            .iter()
            .map(|(name, bytes)| approve(&temp, &mut store, name, bytes, None))
            .collect();
        if approve_flow {
            approve(&temp, &mut store, "tidy", &tidy(), Some(pins.clone()));
            approve(&temp, &mut store, "asking", &asking(), Some(pins.clone()));
            let notes: Vec<ChildPin> = pins
                .into_iter()
                .filter(|pin| pin.command_id != child_id("7002"))
                .collect();
            approve(&temp, &mut store, "sweep", &sweep(), Some(notes.clone()));
            approve(&temp, &mut store, "watch", &watch(), Some(notes));
        } else {
            temp.write_command("tidy", &tidy());
        }
        temp
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub fn ok(response: overcoil_protocol::envelope::Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// Writes one case of `command`, its `example.json` alone, on the examples revision the
    /// command's folder has now.
    pub async fn put(
        client: &mut Client,
        command: &str,
        case: &str,
        example: &Value,
    ) -> overcoil_protocol::envelope::Response {
        let listed = ok(client
            .call("example.list", json!({"command": command}), None)
            .await);
        client
            .call(
                "example.put",
                json!({
                    "command": command,
                    "case": case,
                    "expected_examples_revision": listed["examples_revision"],
                    "files": [{"path": "example.json", "encoding": "utf8", "content": example.to_string()}]
                }),
                Some(&format!("put-{command}-{case}")),
            )
            .await
    }

    /// Each diagnostic's code and field.
    pub fn codes(
        diagnostics: &[overcoil_protocol::envelope::Diagnostic],
    ) -> Vec<(String, Option<String>)> {
        diagnostics
            .iter()
            .map(|diagnostic| {
                (
                    serde_json::to_value(&diagnostic.code)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    diagnostic.field.clone(),
                )
            })
            .collect()
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    /// How many step runs, of any flow, the store holds.
    pub fn step_run_count(temp: &Temp) -> i64 {
        db(temp)
            .query_row("SELECT count(*) FROM flow_step_runs", [], |row| row.get(0))
            .unwrap()
    }

    /// The flow result a flow's run recorded at its end.
    pub fn flow_result(temp: &Temp, run_id: &str) -> Value {
        let text: Option<String> = db(temp)
            .query_row(
                "SELECT result_json FROM run_results WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap_or(None);
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    }

    /// Whether the run is recorded as a flow's own run.
    pub fn is_flow_run(temp: &Temp, run_id: &str) -> bool {
        db(temp)
            .query_row("SELECT flow FROM runs WHERE run_id = ?1", [run_id], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
            == 1
    }

    /// The one repetition of `case` in a completed verification's record.
    pub fn repetition<'a>(status: &'a Map<String, Value>, case: &str) -> &'a Value {
        status["record"]["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|found| found["case"] == case)
            .map(|found| &found["repetitions"][0])
            .unwrap_or_else(|| panic!("no case {case} in {status:?}"))
    }

    /// Each child named by a flow's steps and services, by ID.
    pub fn named_children(bytes: &[u8]) -> Vec<String> {
        let Some(Document::V2(flow)) = parse_document(bytes).document else {
            panic!("not a version 2 file");
        };
        let overcoil_format::v2::Run::Flow(block) = &flow.run else {
            return Vec::new();
        };
        let mut ids: Vec<String> = block
            .graph
            .all_steps()
            .into_iter()
            .filter_map(|step| match &step.body {
                StepBody::Command(child) | StepBody::Flow(child) => Some(child.id.clone()),
                StepBody::Scope(_) => None,
            })
            .chain(
                block
                    .graph
                    .services()
                    .into_iter()
                    .map(|service| service.command.id.clone()),
            )
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    pub fn is_flow(bytes: &[u8]) -> bool {
        matches!(parse_document(bytes).document, Some(Document::V2(command)) if command.kind == Kind::Flow)
    }

    pub fn exists(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §7.4: a flow case runs the flow's own run and none of its children. One
/// verification plays three cases: one whose assertions hold, through a condition that holds, a
/// `json` binding, a fan-out with a failed item under `on_failure: continue` and the flow's
/// outputs; one where the condition doesn't hold, so the flow's outputs are unavailable and an
/// assertion fails; and one whose fan-out reaches an item its stub's list doesn't cover, which
/// stops the run and leaves it unevaluated. No step run is recorded and no child leaves its
/// marker; each step row settles with no run.
#[tokio::test]
async fn flow_cases_play_their_steps_and_run_no_child() {
    let temp = world(true);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let found = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"summary": "2 old files", "outputs": {"files": ["a.log", "b.log"], "count": 2}},
            "archive": {"summary": "Archived 2 files", "outputs": {"archived": 2}},
            "each": {"items": [{}, {"run_state": "failed", "task_status": "failed"}]},
            "done": {}
        },
        "expect": [
            {"check": "equals", "path": "/outputs/archived", "value": 2},
            {"check": "equals", "path": "/steps/archive/inputs/files", "value": ["a.log", "b.log"]},
            {"check": "equals", "path": "/steps/each/items/1/failed", "value": true},
            {"check": "equals", "path": "/continued_past_failure", "value": true},
            {"check": "equals", "path": "/summary", "value": "Archived 2 files \u{b7} 2 old files"}
        ]
    });
    let nothing = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"summary": "Nothing old", "outputs": {"files": [], "count": 0}},
            "archive": {"outputs": {"archived": 0}},
            "each": {},
            "done": {}
        },
        "expect": [
            {"check": "equals", "path": "/steps/archive/settled", "value": "skipped"},
            {"check": "equals", "path": "/result_step", "value": "scan"},
            {"check": "equals", "path": "/task_status", "value": "complete"}
        ]
    });
    let short = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": {"files": ["a", "b", "c"], "count": 3}},
            "archive": {"outputs": {"archived": 3}},
            "each": {"items": [{}, {}]},
            "done": {}
        },
        "expect": [{"check": "equals", "path": "/state", "value": "succeeded"}]
    });
    for (case, example) in [("found", &found), ("nothing", &nothing), ("short", &short)] {
        ok(put(&mut client, "tidy", case, example).await);
    }
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "tidy", "cases": [], "expected_revision": null}),
            Some("verify-tidy"),
        )
        .await);
    let runs: BTreeMap<String, String> = requested["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            assert_eq!(run["repetition"], 1, "a flow case runs once");
            (
                run["case"].as_str().unwrap().to_owned(),
                run["run_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(runs.len(), 3);
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();
    let status = client.wait_for_verification(&verification_id).await;
    assert_eq!(status["state"], "failed", "{status:?}");

    let passed = repetition(&status, "found");
    assert_eq!(passed["passed"], true, "{passed}");
    assert_eq!(passed["state"], "succeeded");
    let result = flow_result(&temp, &runs["found"]);
    assert_eq!(result["outputs"], json!({"archived": 2}));
    assert_eq!(result["result_step"], "archive");
    assert_eq!(
        result["steps"]["archive"]["inputs"],
        json!({"files": ["a.log", "b.log"], "dry_run": false})
    );
    assert_eq!(result["steps"]["each"]["failed"], true);
    assert_eq!(
        result["steps"]["each"]["items"][0]["inputs"],
        json!({"word": "a.log"})
    );
    assert_eq!(result["steps"]["done"]["settled"], "ran");

    let failed = repetition(&status, "nothing");
    assert_eq!(failed["passed"], false, "{failed}");
    assert_eq!(
        failed["assertions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|assertion| (assertion["passed"].clone(), assertion["reason"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!(true), Value::Null),
            (json!(true), Value::Null),
            (json!(false), json!("not_equal"))
        ]
    );
    let result = flow_result(&temp, &runs["nothing"]);
    assert_eq!(result["outputs"], Value::Null);
    assert_eq!(result["task_status"], "failed");
    assert_eq!(result["steps"]["each"]["items"], json!([]));

    let stopped = repetition(&status, "short");
    assert_eq!(stopped["passed"], Value::Null);
    assert_eq!(stopped["state"], "cancelled");
    assert_eq!(
        stopped["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["code"].clone(), d["field"].clone()))
            .collect::<Vec<_>>(),
        [(json!("example_stub_missing"), json!("/steps/each"))]
    );
    // The clean-up step still plays after the stop, as after a cancellation.
    assert_eq!(
        flow_result(&temp, &runs["short"])["steps"]["done"]["settled"],
        "ran"
    );

    for run_id in runs.values() {
        assert!(is_flow_run(&temp, run_id));
    }
    assert_eq!(step_run_count(&temp), 0, "no step run is requested");
    for (name, _) in children(&temp) {
        assert!(!exists(&marker(&temp, name)), "{name} ran");
    }
    let steps = ok(client
        .call("run.steps", json!({"run_id": runs["found"]}), None)
        .await);
    let rows = steps["items"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert_eq!(row["lane"], "settled", "{row}");
        assert_eq!(row["run_id"], Value::Null, "{row}");
        assert_eq!(row["attempts"], json!([]), "{row}");
    }
    running.stop().await;
}

/// A flow case's person steps settle as the case plays them: a waiting step its stub opens runs
/// as its stub says, and one with no stub settles skipped as its wait ends; an offering step
/// takes no stub, settles `offered` with the inputs it bound, and makes no offer.
#[tokio::test]
async fn a_flow_cases_person_steps_settle_with_no_person_and_no_offer() {
    let temp = world(true);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let case = |confirm: Option<Value>| {
        let mut steps = json!({"scan": {"outputs": {"files": ["a.log"], "count": 1}}});
        if let Some(stub) = confirm {
            steps["confirm"] = stub;
        }
        json!({
            "overcoil_example": 2,
            "params": {"area": "downloads"},
            "steps": steps,
            "expect": [{"check": "equals", "path": "/steps/archive/settled", "value": "offered"}]
        })
    };
    ok(put(
        &mut client,
        "asking",
        "opened",
        &case(Some(json!({"summary": "noted"}))),
    )
    .await);
    ok(put(&mut client, "asking", "left", &case(None)).await);
    let mut offering = case(None);
    offering["steps"]["archive"] = json!({});
    let refused = put(&mut client, "asking", "offering", &offering).await;
    assert_eq!(
        codes(&refused.error.unwrap().diagnostics),
        [(
            "example_stub_unknown".to_owned(),
            Some("/steps/archive".to_owned())
        )]
    );
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "asking", "cases": [], "expected_revision": null}),
            Some("verify-asking"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let runs: BTreeMap<String, String> = requested["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["case"].as_str().unwrap().to_owned(),
                run["run_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let opened = flow_result(&temp, &runs["opened"]);
    assert_eq!(opened["steps"]["confirm"]["settled"], "ran");
    assert_eq!(
        opened["steps"]["confirm"]["inputs"],
        json!({"word": "hello"})
    );
    let left = flow_result(&temp, &runs["left"]);
    assert_eq!(left["steps"]["confirm"]["settled"], "skipped");
    assert_eq!(
        db(&temp)
            .query_row(
                "SELECT reason FROM flow_steps WHERE flow_run_id = ?1 AND step = 'confirm'",
                [&runs["left"]],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
        "wait_expired"
    );
    for result in [&opened, &left] {
        assert_eq!(
            result["steps"]["archive"]["inputs"],
            json!({"files": ["a.log"], "dry_run": false})
        );
    }
    let offers: i64 = db(&temp)
        .query_row("SELECT count(*) FROM offers", [], |row| row.get(0))
        .unwrap();
    assert_eq!(offers, 0, "a flow case makes no offer");
    assert_eq!(step_run_count(&temp), 0);
    running.stop().await;
}

/// The sub-flow [`nesting`] runs: it scans `area` and reports the files it found.
const SCANNING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e5";
/// A flow whose `flow` step runs [`SCANNING`] and archives the files it reported.
const NESTING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e6";

/// [`NESTING`], whose step `nested` runs the sub-flow [`SCANNING`], and whose step `archive`
/// binds the files the sub-flow reports.
fn nesting() -> (Vec<u8>, Vec<u8>) {
    let scanning = format!(
        "---\novercoil: 2\nid: \"{SCANNING}\"\nname: scanning\ntitle: Scanning\nrisk: low\n\
         timeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n---\n\n\
         # Scanning\n\nScans.\n\n## Run\n\n```flow\nsteps:\n  - id: scan\n    command: {{id: \"{}\"}}\n    \
         inputs: {{area: {{input: area}}}}\noutputs:\n  files: {{from: scan, output: /files}}\n```\n",
        child_id("7001")
    );
    let nesting = format!(
        "---\novercoil: 2\nid: \"{NESTING}\"\nname: nesting\ntitle: Nesting\nrisk: low\n\
         timeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n---\n\n\
         # Nesting\n\nScans in a sub-flow and archives.\n\n## Run\n\n```flow\nsteps:\n  - id: nested\n    \
         flow: {{id: \"{SCANNING}\"}}\n    inputs: {{area: {{input: area}}}}\n  - id: archive\n    \
         command: {{id: \"{}\"}}\n    inputs: {{files: {{from: nested, output: /files}}}}\n\
         outputs:\n  archived: {{from: archive, output: /archived}}\n```\n",
        child_id("7002")
    );
    (scanning.into_bytes(), nesting.into_bytes())
}

/// `spec/results/verification.md` and `spec/results/examples.md`, flow cases: a `flow` step is
/// played from its stub as any call step is, and its sub-flow never runs. Its stub's outputs,
/// checked against the sub-flow's outputs type, are what a later step binds; a stub with no
/// outputs for a sub-flow that declares them fails the step, as a sub-flow whose outputs are
/// null fails its task, which stops the list.
#[tokio::test]
async fn a_flow_cases_flow_step_is_played_and_its_sub_flow_never_runs() {
    let temp = world(true);
    let mut store = temp.open_store();
    let pins: BTreeMap<String, ChildPin> = children(&temp)
        .iter()
        .map(|(name, bytes)| {
            let pin = approve(&temp, &mut store, name, bytes, None);
            (pin.command_id.clone(), pin)
        })
        .collect();
    let (scanning, nesting) = nesting();
    let sub = approve(
        &temp,
        &mut store,
        "scanning",
        &scanning,
        Some(vec![pins[&child_id("7001")].clone()]),
    );
    approve(
        &temp,
        &mut store,
        "nesting",
        &nesting,
        Some(vec![sub, pins[&child_id("7002")].clone()]),
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    ok(put(
        &mut client,
        "nesting",
        "reported",
        &json!({
            "overcoil_example": 2,
            "params": {"area": "downloads"},
            "steps": {
                "nested": {"outputs": {"files": ["a.log", "b.log"]}, "summary": "two found"},
                "archive": {"outputs": {"archived": 2}}
            },
            "expect": [
                {"check": "equals", "path": "/steps/archive/inputs/files", "value": ["a.log", "b.log"]},
                {"check": "equals", "path": "/outputs/archived", "value": 2}
            ]
        }),
    )
    .await);
    ok(put(
        &mut client,
        "nesting",
        "unreported",
        &json!({
            "overcoil_example": 2,
            "params": {"area": "downloads"},
            "steps": {"nested": {}, "archive": {"outputs": {"archived": 0}}},
            "expect": [{"check": "equals", "path": "/state", "value": "failed"}]
        }),
    )
    .await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "nesting", "cases": [], "expected_revision": null}),
            Some("verify-nesting"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let runs: BTreeMap<String, String> = requested["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["case"].as_str().unwrap().to_owned(),
                run["run_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let reported = flow_result(&temp, &runs["reported"]);
    assert_eq!(reported["state"], "succeeded");
    assert_eq!(
        reported["steps"]["nested"],
        json!({
            "settled": "ran",
            "failed": false,
            "run_state": "succeeded",
            "task_status": "complete",
            "inputs": {"area": "downloads"},
            "items": null
        })
    );
    let unreported = flow_result(&temp, &runs["unreported"]);
    assert_eq!(unreported["steps"]["nested"]["failed"], true);
    assert_eq!(unreported["steps"]["nested"]["task_status"], "failed");
    assert_eq!(unreported["steps"]["archive"]["settled"], "skipped");
    let sub_flow_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [SCANNING],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sub_flow_runs, 0, "the sub-flow never runs");
    assert_eq!(step_run_count(&temp), 0);
    assert!(!exists(&marker(&temp, "scan")));
    running.stop().await;
}

#[cfg(test)]
mod evaluation {
    use super::*;

    /// A flow whose scope runs one item per file the scan found, two at a time, each leasing a port
    /// for its service and probing two cases against it, then archiving what its probes reported.
    pub const EVALUATING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e7";

    /// [`EVALUATING`] and the two children it adds to [`tidy`]'s: the service `serve`, which reports
    /// its leased port, and `probe`, which reports what it saw.
    pub fn evaluating(temp: &Temp) -> (Vec<u8>, Vec<(&'static str, Vec<u8>)>) {
        let argv = json!(["/usr/bin/touch", marker(temp, "serve")]);
        let serve = format!(
            "---\novercoil: 2\nid: \"{}\"\nname: serve\ntitle: A service\nrisk: low\ncwd: /tmp\n\
             lifetime: service\ntimeout_seconds: 60\nready_timeout_seconds: 30\nparams:\n  - {{name: \
             port, type: integer}}\nready:\n  type: object\n  required: [port]\n  properties:\n    \
             port: {{type: integer, minimum: 5181, maximum: 5190}}\n---\n\n# A service\n\nServes.\n\n\
             ## Run\n\n```argv\n{}\n```\n",
            child_id("7004"),
            serde_json::to_string(&argv).unwrap(),
        )
        .into_bytes();
        let probe = work(
            temp,
            "7005",
            "probe",
            "  - {name: port, type: integer}\n  - {name: word, type: text, max_length: 16}\n",
            "outputs:\n  type: object\n  required: [seen, word]\n  properties:\n    seen: {type: \
             integer}\n    word: {type: string, maxLength: 16}\n",
        );
        let block = format!(
            "steps:\n\
             \x20 - id: scan\n    command: {{id: \"{scan}\"}}\n    inputs: {{area: {{input: area}}}}\n\
             \x20 - id: splits\n\
             \x20   for_each: {{over: {{from: scan, output: /files}}, as: split, max_items: 5, max_parallel: 2}}\n\
             \x20   leases: {{port: {{range: [5181, 5190]}}}}\n\
             \x20   services:\n      - id: serve\n        command: {{id: \"{serve}\"}}\n        inputs: {{port: {{lease: port}}}}\n\
             \x20   steps:\n\
             \x20     - id: probe\n\
             \x20       for_each: {{over: {{literal: [one, two]}}, as: case, max_items: 2, max_parallel: 2}}\n\
             \x20       command: {{id: \"{probe}\"}}\n\
             \x20       inputs: {{port: {{service: serve, ready: /port}}, word: {{each: split, path: \"\"}}}}\n\
             \x20     - id: archive\n        command: {{id: \"{archive}\"}}\n\
             \x20       inputs: {{files: {{from: probe, collect: /word}}}}\n\
             outputs:\n  archived: {{from: archive, collect: /archived}}\n",
            scan = child_id("7001"),
            serve = child_id("7004"),
            probe = child_id("7005"),
            archive = child_id("7002"),
        );
        let flow = format!(
            "---\novercoil: 2\nid: \"{EVALUATING}\"\nname: evaluating\ntitle: Evaluating\nrisk: low\n\
             timeout_seconds: 600\nmax_parallel: 2\nparams:\n  - {{name: area, type: text, max_length: 32}}\n\
             ---\n\n# Evaluating\n\nProbes each file found.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes();
        (flow, vec![("serve", serve), ("probe", probe)])
    }
}

use evaluation::*;

/// A flow case plays a fan-out scope as a run would run it, with nothing started and no lease
/// taken: each scope item's service is ready with its stub's value and holds the lowest port of
/// its range, each item binds its own element, readiness value and lease, an inner fan-out takes
/// its stubs in the scope's items' order, each one's own items first, and the flow collects
/// each item's report. A list of stubs the scope's items run past stops the run, unevaluated,
/// with `example_stub_missing` at the inner step.
#[tokio::test]
async fn a_flow_cases_fan_out_scope_plays_each_item_with_what_it_holds() {
    let temp = world(true);
    let mut store = temp.open_store();
    let (flow, added) = evaluating(&temp);
    let mut pins: Vec<ChildPin> = children(&temp)
        .iter()
        .chain(&added)
        .filter(|(name, _)| *name != "note")
        .map(|(name, bytes)| approve(&temp, &mut store, name, bytes, None))
        .collect();
    pins.sort_by(|a, b| a.command_id.cmp(&b.command_id));
    approve(&temp, &mut store, "evaluating", &flow, Some(pins));
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let probes = |count: usize| {
        let reports = [(1, "a"), (2, "a"), (3, "b"), (4, "b")];
        Value::Array(
            reports[..count]
                .iter()
                .map(|(seen, word)| json!({"outputs": {"seen": seen, "word": word}}))
                .collect(),
        )
    };
    let played = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": {"files": ["a.log", "b.log"], "count": 2}},
            "serve": {"ready": {"port": 5181}},
            "probe": {"items": probes(4)},
            "archive": {"items": [{"outputs": {"archived": 10}}, {"outputs": {"archived": 20}}]}
        },
        "expect": [
            {"check": "equals", "path": "/state", "value": "succeeded"},
            {"check": "equals", "path": "/outputs/archived", "value": [10, 20]},
            {"check": "equals", "path": "/steps/probe/items/1/items/0/inputs", "value": {"port": 5181, "word": "b.log"}},
            {"check": "equals", "path": "/steps/archive/items/1/inputs/files", "value": ["b", "b"]},
            {"check": "equals", "path": "/steps/serve/items/1/inputs", "value": {"port": 5181}}
        ]
    });
    let short = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": {"files": ["a.log", "b.log"], "count": 2}},
            "serve": {"ready": {"port": 5181}},
            "probe": {"items": probes(3)},
            "archive": {"outputs": {"archived": 1}}
        },
        "expect": [{"check": "equals", "path": "/state", "value": "succeeded"}]
    });
    ok(put(&mut client, "evaluating", "played", &played).await);
    ok(put(&mut client, "evaluating", "short", &short).await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "evaluating", "cases": [], "expected_revision": null}),
            Some("verify-evaluating"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    let passed = repetition(&status, "played");
    assert_eq!(passed["passed"], true, "{passed}");
    let stopped = repetition(&status, "short");
    assert_eq!(stopped["passed"], Value::Null, "{stopped}");
    assert_eq!(stopped["state"], "cancelled");
    assert_eq!(
        stopped["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["code"].clone(), d["field"].clone()))
            .collect::<Vec<_>>(),
        [(json!("example_stub_missing"), json!("/steps/probe"))]
    );
    assert_eq!(step_run_count(&temp), 0, "no step run is requested");
    let leases: i64 = db(&temp)
        .query_row("SELECT count(*) FROM flow_leases", [], |row| row.get(0))
        .unwrap();
    assert_eq!(leases, 0, "the play takes no lease");
    for name in ["scan", "serve", "probe", "archive"] {
        assert!(!exists(&marker(&temp, name)), "{name} ran");
    }
    running.stop().await;
}

/// A flow that hands each word of a list off to `note`, then a word to `note` behind an offer.
const HANDING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e7";

/// [`HANDING`]: its step `hand` fans out over a list holding one word twice, each item detached
/// under a key of its word with room for one live run and one a day, and its step `offering` is
/// fans out detached with `person: offer`.
fn handing() -> Vec<u8> {
    format!(
        "---\novercoil: 2\nid: \"{HANDING}\"\nname: handing\ntitle: Handing\nrisk: low\n\
         timeout_seconds: 600\n---\n\n# Handing\n\nHands words off.\n\n## Run\n\n```flow\nsteps:\n\
         \x20 - id: hand\n    for_each: {{over: {{literal: [one, two, one]}}, as: word, max_items: 3}}\n    \
         command: {{id: \"{note}\"}}\n    inputs: {{word: {{each: word, path: \"\"}}}}\n    \
         detach: {{dedupe_key: {{each: word, path: \"\"}}, max_live: 1, max_per_day: 1}}\n\
         \x20 - id: offering\n    for_each: {{over: {{literal: [kept, held]}}, as: kept, max_items: 2}}\n    \
         person: offer\n    command: {{id: \"{note}\"}}\n    inputs: {{word: {{each: kept, path: \"\"}}}}\n    \
         detach: {{dedupe_key: {{each: kept, path: \"\"}}, max_live: 1, max_per_day: 1}}\n```\n",
        note = child_id("7003")
    )
    .into_bytes()
}

/// `spec/results/verification.md`, a flow case: a detached step takes no stub, settles handed
/// off with the inputs it bound, hands nothing off and takes no key, so neither deduplication nor
/// a cap applies to it: a word handed off twice in one run, and over `max_live` and
/// `max_per_day`, settles handed off each time, and so does every item when the case is played
/// again. Each item of a detached step with `person: offer` settles offered and makes no offer.
#[tokio::test]
async fn a_flow_cases_detached_steps_hand_nothing_off_and_take_no_key() {
    let temp = world(true);
    let mut store = temp.open_store();
    let note = approve(&temp, &mut store, "note", &children(&temp)[2].1, None);
    approve(&temp, &mut store, "handing", &handing(), Some(vec![note]));
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let case = json!({
        "overcoil_example": 2,
        "steps": {},
        "expect": [
            {"check": "equals", "path": "/state", "value": "succeeded"},
            {"check": "equals", "path": "/steps/offering/items/1/settled", "value": "offered"}
        ]
    });
    ok(put(&mut client, "handing", "words", &case).await);
    let mut stubbed = case.clone();
    stubbed["steps"]["hand"] = json!({});
    let refused = put(&mut client, "handing", "stubbed", &stubbed).await;
    assert_eq!(
        codes(&refused.error.unwrap().diagnostics),
        [(
            "example_stub_unknown".to_owned(),
            Some("/steps/hand".to_owned())
        )]
    );
    for request_id in ["verify-handing-1", "verify-handing-2"] {
        let requested = ok(client
            .call(
                "verify.request",
                json!({"command": "handing", "cases": [], "expected_revision": null}),
                Some(request_id),
            )
            .await);
        let status = client
            .wait_for_verification(requested["verification_id"].as_str().unwrap())
            .await;
        assert_eq!(status["state"], "passed", "{status:?}");
        let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
        let result = flow_result(&temp, &run_id);
        let items = result["steps"]["hand"]["items"].as_array().unwrap();
        let words: Vec<(&Value, &Value)> = items
            .iter()
            .map(|item| (&item["settled"], &item["inputs"]["word"]))
            .collect();
        assert_eq!(
            words,
            [
                (&json!("handed_off"), &json!("one")),
                (&json!("handed_off"), &json!("two")),
                (&json!("handed_off"), &json!("one")),
            ],
            "{request_id}: {result}"
        );
        assert_eq!(result["steps"]["hand"]["settled"], "ran", "{request_id}");
        let offered: Vec<(&Value, &Value)> = result["steps"]["offering"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| (&item["settled"], &item["inputs"]["word"]))
            .collect();
        assert_eq!(
            offered,
            [
                (&json!("offered"), &json!("kept")),
                (&json!("offered"), &json!("held")),
            ],
            "{request_id}: {result}"
        );
    }
    let (offers, keyed): (i64, i64) = db(&temp)
        .query_row(
            "SELECT (SELECT count(*) FROM offers),
                    (SELECT count(*) FROM flow_step_runs WHERE detached = 1)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((offers, keyed), (0, 0), "nothing handed off or offered");
    let note_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [child_id("7003")],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(note_runs, 0);
    assert!(!exists(&marker(&temp, "note")));
    running.stop().await;
}

/// A flow whose detached `flow` step hands the sub-flow [`SCANNING`] off for each area.
const HANDING_FLOWS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2ea";

/// [`HANDING_FLOWS`]: its step `hand` fans out over a list holding one area twice, each item
/// handing [`SCANNING`] off under a key of its area with room for one live run and one a day.
fn handing_flows() -> Vec<u8> {
    format!(
        "---\novercoil: 2\nid: \"{HANDING_FLOWS}\"\nname: handing-flows\ntitle: Handing flows\n\
         risk: low\ntimeout_seconds: 600\n---\n\n# Handing flows\n\nHands scans off.\n\n## Run\n\n\
         ```flow\nsteps:\n\x20 - id: hand\n    for_each: {{over: {{literal: [a, b, a]}}, as: area, \
         max_items: 3}}\n    flow: {{id: \"{SCANNING}\"}}\n    inputs: {{area: {{each: area, path: \"\"}}}}\n    \
         detach: {{dedupe_key: {{each: area, path: \"\"}}, max_live: 1, max_per_day: 1}}\n```\n"
    )
    .into_bytes()
}

/// `spec/results/verification.md`, a flow case: a detached `flow` step is played as a detached
/// command step is. It takes no stub, settles handed off in each item with the inputs it bound,
/// hands nothing off and takes no key, so an area handed off twice and past both caps settles
/// handed off each time, and the sub-flow never runs.
#[tokio::test]
async fn a_flow_cases_detached_flow_step_hands_no_sub_flow_off() {
    let temp = world(true);
    let mut store = temp.open_store();
    let scan = approve(&temp, &mut store, "scan", &children(&temp)[0].1, None);
    let (scanning, _) = nesting();
    let sub = approve(&temp, &mut store, "scanning", &scanning, Some(vec![scan]));
    approve(
        &temp,
        &mut store,
        "handing-flows",
        &handing_flows(),
        Some(vec![sub]),
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let case = json!({
        "overcoil_example": 2,
        "steps": {},
        "expect": [{"check": "equals", "path": "/state", "value": "succeeded"}]
    });
    ok(put(&mut client, "handing-flows", "areas", &case).await);
    let mut stubbed = case.clone();
    stubbed["steps"]["hand"] = json!({});
    let refused = put(&mut client, "handing-flows", "stubbed", &stubbed).await;
    assert_eq!(
        codes(&refused.error.unwrap().diagnostics),
        [(
            "example_stub_unknown".to_owned(),
            Some("/steps/hand".to_owned())
        )]
    );
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "handing-flows", "cases": [], "expected_revision": null}),
            Some("verify-handing-flows"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    let result = flow_result(&temp, &run_id);
    let items: Vec<(&Value, &Value)> = result["steps"]["hand"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (&item["settled"], &item["inputs"]["area"]))
        .collect();
    assert_eq!(
        items,
        [
            (&json!("handed_off"), &json!("a")),
            (&json!("handed_off"), &json!("b")),
            (&json!("handed_off"), &json!("a")),
        ],
        "{result}"
    );
    let (sub_flow_runs, keyed): (i64, i64) = db(&temp)
        .query_row(
            "SELECT (SELECT count(*) FROM runs WHERE command_id = ?1),
                    (SELECT count(*) FROM flow_step_runs WHERE detached = 1)",
            [SCANNING],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((sub_flow_runs, keyed), (0, 0), "nothing handed off");
    assert_eq!(step_run_count(&temp), 0);
    assert!(!exists(&marker(&temp, "scan")));
    running.stop().await;
}

/// A flow whose detached steps with `person: offer` key their hand-offs by an optional output.
const KEYING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e8";

/// [`KEYING`]: its step `tag` reports an optional `tag`, which keys the hand-offs of `single`, a
/// detached step with `person: offer`, and of each item of `each`, which fans out the same way.
fn keying() -> Vec<u8> {
    format!(
        "---\novercoil: 2\nid: \"{KEYING}\"\nname: keying\ntitle: Keying\nrisk: low\n\
         timeout_seconds: 600\n---\n\n# Keying\n\nOffers words.\n\n## Run\n\n```flow\nsteps:\n\
         \x20 - id: tag\n    command: {{id: \"{tagger}\"}}\n    inputs: {{word: hi}}\n\
         \x20 - id: single\n    person: offer\n    command: {{id: \"{note}\"}}\n    inputs: {{word: hi}}\n    \
         detach: {{dedupe_key: {{from: tag, output: /tag}}, max_live: 1, max_per_day: 1}}\n\
         \x20 - id: each\n    for_each: {{over: {{literal: [one, two]}}, as: word, max_items: 2}}\n    \
         person: offer\n    command: {{id: \"{note}\"}}\n    inputs: {{word: {{each: word, path: \"\"}}}}\n    \
         detach: {{dedupe_key: {{from: tag, output: /tag}}, max_live: 1, max_per_day: 1}}\n```\n",
        tagger = child_id("7004"),
        note = child_id("7003"),
    )
    .into_bytes()
}

/// `spec/results/verification.md`, a flow case: a detached step with `person: offer` is judged as
/// in a run, so its key binds before it settles offered. A key whose value isn't available skips
/// the step, and each item of a fan-out, with `input_unavailable`, as the hand-off would in a run;
/// a key that binds settles them offered. No offer is made either way.
#[tokio::test]
async fn a_flow_cases_detached_offering_step_binds_its_key() {
    let temp = world(true);
    let mut store = temp.open_store();
    let note = approve(&temp, &mut store, "note", &children(&temp)[2].1, None);
    let tagger = approve(
        &temp,
        &mut store,
        "tagger",
        &work(
            &temp,
            "7004",
            "tagger",
            "  - {name: word, type: text, max_length: 16}\n",
            "outputs:\n  type: object\n  properties:\n    tag: {type: string, maxLength: 16}\n",
        ),
        None,
    );
    approve(
        &temp,
        &mut store,
        "keying",
        &keying(),
        Some(vec![note, tagger]),
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    for (case, outputs) in [("tagged", json!({"tag": "kept"})), ("untagged", json!({}))] {
        let example = json!({
            "overcoil_example": 2,
            "steps": {"tag": {"outputs": outputs}},
            "expect": [{"check": "equals", "path": "/state", "value": "succeeded"}]
        });
        ok(put(&mut client, "keying", case, &example).await);
    }
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "keying", "cases": [], "expected_revision": null}),
            Some("verify-keying"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let runs: BTreeMap<String, String> = requested["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["case"].as_str().unwrap().to_owned(),
                run["run_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let settled = |case: &str, step: &str| -> Vec<(String, String, Option<String>)> {
        let connection = db(&temp);
        let mut statement = connection
            .prepare(
                "SELECT items_json, settled, reason FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 ORDER BY items_json",
            )
            .unwrap();
        statement
            .query_map([&runs[case], step], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let row = |items: &str, settled: &str, reason: Option<&str>| {
        (
            items.to_owned(),
            settled.to_owned(),
            reason.map(str::to_owned),
        )
    };
    let unavailable = Some("input_unavailable");
    assert_eq!(
        settled("untagged", "single"),
        [row("[]", "skipped", unavailable)]
    );
    assert_eq!(
        settled("untagged", "each"),
        [
            row("[0]", "skipped", unavailable),
            row("[1]", "skipped", unavailable),
            row("[]", "ran", None),
        ]
    );
    assert_eq!(settled("tagged", "single")[0].1, "offered");
    let items: Vec<String> = settled("tagged", "each")
        .into_iter()
        .map(|(_, settled, _)| settled)
        .collect();
    assert_eq!(items, ["offered", "offered", "ran"]);
    let offers: i64 = db(&temp)
        .query_row("SELECT count(*) FROM offers", [], |row| row.get(0))
        .unwrap();
    assert_eq!(offers, 0, "a flow case makes no offer");
    running.stop().await;
}

/// `spec/results/verification.md`, its steps are played: every attempt of a poll or a retry
/// ends as its stub says. A poll whose `until` holds over its stub's outputs settles as it would
/// once an attempt reported them; one whose `until` doesn't hold fails, as a real poll does once
/// `max_seconds` has passed, which stops the list while the clean-up step still plays. A retried
/// step whose stub's run fails ends failed.
/// A condition over the flow's own input plays against the case's params: a dry run's case
/// skips the step that acts and reports the scan's summary alone, and no child runs. A case that
/// isn't a dry run is refused when it is written, so verification never plays the step that
/// acts.
#[tokio::test]
async fn a_flow_cases_input_condition_reads_its_params_and_runs_no_child() {
    let temp = world(true);
    let mut store = temp.open_store();
    let pins: Vec<ChildPin> = children(&temp)
        .iter()
        .filter(|(name, _)| *name != "note")
        .map(|(name, bytes)| approve(&temp, &mut store, name, bytes, None))
        .collect();
    let block = format!(
        "steps:\n\
         \x20 - id: scan\n    command: {{id: \"{scan}\"}}\n    inputs: {{area: {{input: area}}}}\n\
         \x20 - id: archive\n    when: {{not: {{input: dry_run, assert: {{check: equals, path: \"\", value: true}}}}}}\n\
         \x20   command: {{id: \"{archive}\"}}\n\
         \x20   inputs: {{files: {{from: scan, output: /files}}, dry_run: {{input: dry_run}}}}\n\
         result: [archive, scan]\n",
        scan = child_id("7001"),
        archive = child_id("7002"),
    );
    let dry = format!(
        "---\novercoil: 2\nid: \"ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e9\"\nname: dry\ntitle: Dry\n\
         risk: low\ntimeout_seconds: 600\nparams:\n  - {{name: area, type: text, max_length: 32}}\n\
         \x20 - {{name: dry_run, type: boolean, default: true}}\n---\n\n# Dry\n\n\
         Archives only when it isn\u{2019}t a dry run.\n\n## Run\n\n```flow\n{block}```\n"
    );
    approve(&temp, &mut store, "dry", dry.as_bytes(), Some(pins));
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let case = |dry_run: bool| {
        json!({
            "overcoil_example": 2,
            "params": {"area": "downloads", "dry_run": dry_run},
            "steps": {
                "scan": {"summary": "2 old files", "outputs": {"files": ["a.log", "b.log"], "count": 2}},
                "archive": {"summary": "Archived 2 files", "outputs": {"archived": 2}}
            },
            "expect": [{"check": "equals", "path": "/state", "value": "succeeded"}]
        })
    };
    ok(put(&mut client, "dry", "listing", &case(true)).await);
    let acting = put(&mut client, "dry", "acting", &case(false)).await;
    let refused = acting.error.expect("a case that acts is refused");
    assert_eq!(
        codes(&refused.diagnostics),
        [(
            "verification_has_effects".to_owned(),
            Some("/params/dry_run".to_owned())
        )]
    );
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "dry", "cases": [], "expected_revision": null}),
            Some("verify-dry"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let run_id = requested["runs"][0]["run_id"].as_str().unwrap();
    let listing = flow_result(&temp, run_id);
    assert_eq!(listing["steps"]["archive"]["settled"], "skipped");
    assert_eq!(listing["result_step"], "scan");
    assert_eq!(listing["summary"], "2 old files");
    assert_eq!(step_run_count(&temp), 0, "no step run is requested");
    for (name, _) in children(&temp) {
        assert!(!exists(&marker(&temp, name)), "{name} ran");
    }
    running.stop().await;
}

#[tokio::test]
async fn a_flow_cases_poll_fails_unless_its_until_holds_over_the_stub() {
    let temp = world(true);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let case = |count: u32, after: Value, state: &str| {
        let files: Vec<String> = (0..count).map(|n| format!("{n}.log")).collect();
        json!({
            "overcoil_example": 2,
            "params": {"area": "downloads"},
            "steps": {
                "scan": {"outputs": {"files": files, "count": count}},
                "after": after,
                "done": {}
            },
            "expect": [{"check": "equals", "path": "/state", "value": state}]
        })
    };
    ok(put(
        &mut client,
        "watch",
        "drained",
        &case(0, json!({}), "succeeded"),
    )
    .await);
    ok(put(&mut client, "watch", "busy", &case(2, json!({}), "failed")).await);
    ok(put(
        &mut client,
        "watch",
        "retried",
        &case(0, json!({"run_state": "failed"}), "failed"),
    )
    .await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "watch", "cases": [], "expected_revision": null}),
            Some("verify-watch"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let runs: BTreeMap<String, String> = requested["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["case"].as_str().unwrap().to_owned(),
                run["run_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let settled = |case: &str, step: &str| {
        let step = &flow_result(&temp, &runs[case])["steps"][step];
        (step["settled"].clone(), step["failed"].clone())
    };
    let ran = |failed: bool| (json!("ran"), json!(failed));
    assert_eq!(settled("drained", "scan"), ran(false));
    assert_eq!(settled("drained", "after"), ran(false));
    assert_eq!(settled("busy", "scan"), ran(true));
    assert_eq!(
        flow_result(&temp, &runs["busy"])["steps"]["scan"]["run_state"],
        "succeeded",
        "the stub's run succeeded; the poll failed"
    );
    assert_eq!(settled("busy", "after"), (json!("skipped"), json!(false)));
    assert_eq!(settled("retried", "scan"), ran(false));
    assert_eq!(settled("retried", "after"), ran(true));
    for case in ["drained", "busy", "retried"] {
        assert_eq!(settled(case, "done"), ran(false), "{case}");
    }
    assert!(!exists(&marker(&temp, "scan")));
    assert_eq!(step_run_count(&temp), 0);
    running.stop().await;
}

/// `spec/results/verification.md`, a run with no stub stops it: only the play's own stop at an
/// item past a stub's list is reported. A fan-out under `on_failure: stop` whose first item fails
/// keeps the rest from starting, so its short list is never reached and its repetition is
/// evaluated with no diagnostic. A fan-out that reaches an item past its list stops the run; the
/// clean-up step fanning out over the same list still plays the items its list covers, settles
/// the next skipped `flow_stopped`, since the run has stopped, and is reported too, since it
/// reached an item its list doesn't cover.
#[tokio::test]
async fn only_an_item_the_play_reaches_past_a_stub_list_stops_the_run() {
    let temp = world(true);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let files = json!({"files": ["a", "b", "c"], "count": 3});
    let failing = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": files},
            "each": {"items": [{"run_state": "failed"}]},
            "tail": {}
        },
        "expect": [{"check": "equals", "path": "/state", "value": "failed"}]
    });
    let short = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": files},
            "each": {"items": [{}]},
            "tail": {"items": [{}]}
        },
        "expect": [{"check": "exists", "path": "/state"}]
    });
    ok(put(&mut client, "sweep", "failing", &failing).await);
    ok(put(&mut client, "sweep", "short", &short).await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "sweep", "cases": [], "expected_revision": null}),
            Some("verify-sweep"),
        )
        .await);
    let runs: BTreeMap<String, String> = requested["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["case"].as_str().unwrap().to_owned(),
                run["run_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;

    let failed = repetition(&status, "failing");
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["passed"], true, "{failed}");
    assert_eq!(failed["diagnostics"], json!([]), "{failed}");
    let reasons = |steps: &Map<String, Value>, step: &str| -> Vec<(Value, Value)> {
        steps["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["step"] == step && row["items"] != json!([]))
            .map(|row| (row["settled"].clone(), row["reason"].clone()))
            .collect()
    };
    let steps = ok(client
        .call("run.steps", json!({"run_id": runs["failing"]}), None)
        .await);
    let stopped_by_failure = (json!("skipped"), json!("stopped_by_failure"));
    assert_eq!(
        reasons(&steps, "each"),
        [
            (json!("ran"), Value::Null),
            stopped_by_failure.clone(),
            stopped_by_failure
        ]
    );

    let stopped = repetition(&status, "short");
    assert_eq!(stopped["state"], "cancelled", "{stopped}");
    assert_eq!(stopped["passed"], Value::Null);
    assert_eq!(
        stopped["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["code"].clone(), d["field"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!("example_stub_missing"), json!("/steps/each")),
            (json!("example_stub_missing"), json!("/steps/tail"))
        ]
    );
    let steps = ok(client
        .call("run.steps", json!({"run_id": runs["short"]}), None)
        .await);
    let flow_stopped = (json!("skipped"), json!("flow_stopped"));
    for step in ["each", "tail"] {
        assert_eq!(
            reasons(&steps, step),
            [
                (json!("ran"), Value::Null),
                flow_stopped.clone(),
                flow_stopped.clone()
            ],
            "{step}"
        );
    }
    assert_eq!(step_run_count(&temp), 0, "no step run is requested");
    running.stop().await;
}

/// A flow's case is written only when it suits the flow and its stubs fit what each child
/// declares; a version 2 work command's case stubs no step.
#[tokio::test]
async fn a_flow_case_is_checked_against_the_flow_and_its_children_as_it_is_written() {
    let temp = world(true);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let base = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": {"files": [], "count": 0}},
            "archive": {},
            "each": {},
            "done": {}
        },
        "expect": [{"check": "exists", "path": "/state"}]
    });
    let with = |pointer: &str, value: Value| {
        let mut example = base.clone();
        *example.pointer_mut(pointer).unwrap() = value;
        example
    };
    let mut unknown = base.clone();
    unknown["steps"]["other"] = json!({});
    let mut missing = base.clone();
    missing["steps"].as_object_mut().unwrap().remove("done");
    for (example, code, field) in [
        (unknown, "example_stub_unknown", Some("/steps/other")),
        (missing, "example_stub_missing", Some("/steps/done")),
        (
            with("/steps/scan/outputs", json!({"files": [], "count": "none"})),
            "example_stub_invalid",
            Some("/steps/scan/outputs/count"),
        ),
        (
            json!({
                "overcoil_example": 1,
                "params": {"area": "downloads"},
                "expect": [{"check": "exists", "path": "/state"}]
            }),
            "example_kind_mismatch",
            None,
        ),
        (
            with("/params/area", json!(["not", "text"])),
            "example_param_invalid",
            Some("/params/area"),
        ),
    ] {
        let refused = put(&mut client, "tidy", "one", &example).await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "validation_failed", "{code}");
        assert_eq!(
            codes(&error.diagnostics),
            [(code.to_owned(), field.map(str::to_owned))],
            "{code}"
        );
    }
    let listed = ok(client
        .call("example.list", json!({"command": "tidy"}), None)
        .await);
    assert_eq!(
        listed["examples_revision"],
        Value::Null,
        "nothing was written"
    );
    ok(put(&mut client, "tidy", "one", &base).await);

    // A version 2 work command's case is read as a case of a command that runs a process: it
    // stubs no step.
    let stubbed = put(
        &mut client,
        "scan",
        "stubbed",
        &json!({"overcoil_example": 2, "params": {"area": "x"}, "steps": {"scan": {}},
                "expect": [{"check": "exists", "path": ""}]}),
    )
    .await
    .error
    .unwrap();
    assert_eq!(
        codes(&stubbed.diagnostics),
        [(
            "example_kind_mismatch".to_owned(),
            Some("/steps".to_owned())
        )]
    );
    ok(put(
        &mut client,
        "scan",
        "one",
        &json!({"overcoil_example": 2, "params": {"area": "x"}, "expect": [{"check": "exists", "path": ""}]}),
    )
    .await);
    running.stop().await;
}

/// A flow case's run waits for the person's confirmation when the flow's approval in force asks
/// first, as any run of the flow does, and plays once the person confirms it: the case its
/// verification read, though the case was written again while it waited.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_case_waits_for_the_person_when_the_flows_approval_asks_first() {
    let temp = world(true);
    let mut store = temp.open_store();
    store
        .append(
            Payload::RunPolicy(RunPolicyRecord {
                command_id: FLOW.to_owned(),
                generation: 1,
                policy: Policy::Confirm,
                scope: None,
                target: None,
            }),
            NOW_MS,
        )
        .unwrap();
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let example = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": {"files": [], "count": 0}},
            "archive": {},
            "each": {},
            "done": {}
        },
        "expect": [{"check": "equals", "path": "/steps/archive/settled", "value": "skipped"}]
    });
    ok(put(&mut client, "tidy", "one", &example).await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "tidy", "cases": [], "expected_revision": null}),
            Some("verify-tidy"),
        )
        .await);
    assert_eq!(requested["runs"][0]["state"], "awaiting_confirmation");
    let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    let mut rewritten = example.clone();
    rewritten["steps"]["scan"]["outputs"] = json!({"files": ["late.log"], "count": 1});
    let listed = ok(client
        .call("example.list", json!({"command": "tidy"}), None)
        .await);
    ok(client
        .call(
            "example.put",
            json!({
                "command": "tidy",
                "case": "one",
                "expected_examples_revision": listed["examples_revision"],
                "files": [{"path": "example.json", "encoding": "utf8", "content": rewritten.to_string()}]
            }),
            Some("put-tidy-one-again"),
        )
        .await);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    ok(app.confirm_pending(&run_id).await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    assert_eq!(step_run_count(&temp), 0);
    running.stop().await;
}

/// A flow case's run rests on the flow's approval, whoever asks: a flow no approval covers is
/// refused `not_approved`, from `verify.request` and from the person's verification in the app
/// alike, since a flow's boundary captures the children its approval pins.
#[tokio::test]
async fn a_flow_case_of_an_unapproved_flow_is_refused() {
    let temp = world(false);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let example = json!({
        "overcoil_example": 2,
        "params": {"area": "downloads"},
        "steps": {
            "scan": {"outputs": {"files": [], "count": 0}},
            "archive": {},
            "each": {},
            "done": {}
        },
        "expect": [{"check": "exists", "path": "/state"}]
    });
    ok(put(&mut client, "tidy", "one", &example).await);
    let refused = client
        .call(
            "verify.request",
            json!({"command": "tidy", "cases": [], "expected_revision": null}),
            Some("verify-tidy"),
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved", "{error:?}");
    assert!(error.details.contains_key("verification_id"));

    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = ok(app
        .call("command.show", json!({"command": FLOW}), None)
        .await);
    let refused = app
        .call(
            "decision.verify_proposal",
            json!({"command_id": FLOW, "executable_digest": shown["executable_digest"], "cases": []}),
            None,
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "not_approved");
    assert_eq!(step_run_count(&temp), 0);
    running.stop().await;
}

/// Every case of `spec/results/fixtures/flow-verification.json`, written with `example.put`
/// and verified with `verify.request` over a root holding the manifest's catalogue, every file
/// approved: the flow result its run recorded, its assertions' outcomes, its verdict and its
/// diagnostics are the case's. A scope's service is ready with its stub's readiness value, or
/// never, and its lease is the lowest of its range, with no step run requested.
#[tokio::test]
async fn every_flow_verification_case() {
    let manifest = Manifest::load("results", "flow-verification").unwrap();
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let files: Vec<(String, Vec<u8>)> = manifest.document["catalogue"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let bytes = manifest.input_bytes(file).unwrap();
            let name = file["file"]
                .as_str()
                .unwrap()
                .trim_start_matches("files/")
                .trim_end_matches(".md")
                .to_owned();
            (name, bytes)
        })
        .collect();
    let mut pins = BTreeMap::new();
    for (name, bytes) in files.iter().filter(|(_, bytes)| !is_flow(bytes)) {
        let pin = approve(&temp, &mut store, name, bytes, None);
        pins.insert(pin.command_id.clone(), pin);
    }
    for (name, bytes) in files.iter().filter(|(_, bytes)| is_flow(bytes)) {
        let children = named_children(bytes)
            .iter()
            .map(|id| pins[id].clone())
            .collect();
        approve(&temp, &mut store, name, bytes, Some(children));
    }
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let mut verified = 0;
    let mut seen = Vec::new();
    for case in &manifest.cases {
        let command = case.member("command").and_then(Value::as_str).unwrap();
        let example = &case.input().unwrap()["json"];
        ok(put(&mut client, command, &case.name, example).await);
        seen.push(case.name.clone());
    }
    for case in &manifest.cases {
        let command = case.member("command").and_then(Value::as_str).unwrap();
        let expected = case.expected().unwrap();
        let answer = client
            .call(
                "verify.request",
                json!({"command": command, "cases": [case.name], "expected_revision": null}),
                Some(&format!("verify-{}", case.name)),
            )
            .await;
        let requested = ok(answer);
        let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
        let status = client
            .wait_for_verification(requested["verification_id"].as_str().unwrap())
            .await;
        let found = repetition(&status, &case.name);
        assert_eq!(found["state"], expected["run_state"], "{}", case.name);
        assert_eq!(found["passed"], expected["passed"], "{}", case.name);
        assert_eq!(found["assertions"], expected["assertions"], "{}", case.name);
        let diagnostics: Vec<Value> = found["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| json!({"code": d["code"], "severity": d["severity"], "field": d["field"]}))
            .collect();
        assert_eq!(
            Value::Array(diagnostics),
            expected["diagnostics"],
            "{}",
            case.name
        );
        if !expected["flow_result"].is_null() {
            assert_eq!(
                flow_result(&temp, &run_id),
                expected["flow_result"],
                "{}",
                case.name
            );
        }
        verified += 1;
    }
    assert_eq!(verified, seen.len());
    assert_eq!(step_run_count(&temp), 0, "no step run is requested");
    running.stop().await;
}

#[cfg(test)]
mod stows {
    use super::*;

    /// A flow whose fan-out scope hands a version 2 work command off in each item, keyed by the
    /// item's site, and hands it off again keyed by an optional output of an earlier step.
    pub const STOWING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e9";

    /// `stow`: a version 2 work command taking a site, a `json` list of files and a `dry_run`,
    /// which leaves its marker and reports the `dry_run` it was given.
    pub fn stow(temp: &Temp) -> Vec<u8> {
        let script = format!(
            "/usr/bin/touch '{}'; printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \
             \"summary\": \"Stowed\", \"outputs\": {{\"dry_run\": %s}}}}' \"$OC_DRY_RUN\" > \"$OC_RESULT\"",
            marker(temp, "stow").display()
        );
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: stow\ntitle: A child\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 30\nparams:\n  - {{name: site, type: text, max_length: 16}}\n  - name: \
             files\n    type: json\n    schema: {{type: array, maxItems: 4, items: {{type: string, \
             maxLength: 16}}}}\n  - {{name: dry_run, type: boolean, default: false}}\noutputs:\n  type: \
             object\n  required: [dry_run]\n  properties:\n    dry_run: {{type: boolean}}\n---\n\n\
             # A child\n\nStows files.\n\n## Run\n\n```argv\n{}\n```\n",
            child_id("7006"),
            serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
        .into_bytes()
    }

    /// [`STOWING`]: `tag` reports an optional `tag`; the scope `sites` runs over two sites, its
    /// `hand` keyed by the item's site and its `lost` keyed by `tag`'s output.
    pub fn stowing() -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{STOWING}\"\nname: stowing\ntitle: Stowing\nrisk: low\n\
             timeout_seconds: 600\n---\n\n# Stowing\n\nStows each site.\n\n## Run\n\n```flow\nsteps:\n\
             \x20 - id: tag\n    command: {{id: \"{tagger}\"}}\n    inputs: {{word: hi}}\n\
             \x20 - id: sites\n    for_each: {{over: {{literal: [a, b]}}, as: site, max_items: 2}}\n    \
             steps:\n      - id: hand\n        command: {{id: \"{stow}\"}}\n        inputs: {{site: \
             {{each: site, path: \"\"}}, files: {{literal: [x]}}}}\n        detach: {{dedupe_key: \
             {{each: site, path: \"\"}}, max_live: 1, max_per_day: 1}}\n      - id: lost\n        \
             command: {{id: \"{stow}\"}}\n        inputs: {{site: {{each: site, path: \"\"}}, files: \
             {{literal: [z]}}}}\n        detach: {{dedupe_key: {{from: tag, output: /tag}}, max_live: \
             1, max_per_day: 1}}\n```\n",
            tagger = child_id("7004"),
            stow = child_id("7006"),
        )
        .into_bytes()
    }
}

use stows::*;

/// `spec/results/verification.md`, a flow case, with a fan-out scope: each scope item's detached
/// step binds its inputs and key against its own item and settles handed off, handing nothing
/// off and taking no key, and one whose key isn't available settles skipped with
/// `input_unavailable` in each item, as its hand-off would in a run. The child is a version 2
/// work command: the flow case binds its `dry_run` as a run of the flow would, to its default,
/// and plays it in neither item, while the child's own verification beside it runs it for real
/// with `dry_run` bound to `true`.
#[tokio::test]
async fn a_flow_cases_fan_out_scope_plays_each_items_hand_off_beside_its_childs_verification() {
    let temp = world(true);
    let mut store = temp.open_store();
    let tagger = approve(
        &temp,
        &mut store,
        "tagger",
        &work(
            &temp,
            "7004",
            "tagger",
            "  - {name: word, type: text, max_length: 16}\n",
            "outputs:\n  type: object\n  properties:\n    tag: {type: string, maxLength: 16}\n",
        ),
        None,
    );
    let stow_pin = approve(&temp, &mut store, "stow", &stow(&temp), None);
    approve(
        &temp,
        &mut store,
        "stowing",
        &stowing(),
        Some(vec![tagger, stow_pin]),
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let case = json!({
        "overcoil_example": 2,
        "steps": {"tag": {"outputs": {}}},
        "expect": [
            {"check": "equals", "path": "/state", "value": "succeeded"},
            {"check": "equals", "path": "/steps/hand/items/1/settled", "value": "handed_off"}
        ]
    });
    ok(put(&mut client, "stowing", "sites", &case).await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "stowing", "cases": [], "expected_revision": null}),
            Some("verify-stowing"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let flow_run = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    let settled = |step: &str| -> Vec<(String, String, Option<String>)> {
        let connection = db(&temp);
        let mut statement = connection
            .prepare(
                "SELECT items_json, settled, reason FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 ORDER BY items_json",
            )
            .unwrap();
        statement
            .query_map([&flow_run, step], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let row = |items: &str, settled: &str, reason: Option<&str>| {
        (
            items.to_owned(),
            settled.to_owned(),
            reason.map(str::to_owned),
        )
    };
    assert_eq!(
        settled("hand"),
        [
            row("[0]", "handed_off", None),
            row("[1]", "handed_off", None)
        ]
    );
    assert_eq!(
        settled("lost"),
        [
            row("[0]", "skipped", Some("input_unavailable")),
            row("[1]", "skipped", Some("input_unavailable"))
        ]
    );
    let result = flow_result(&temp, &flow_run);
    let items: Vec<&Value> = result["steps"]["hand"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["inputs"])
        .collect();
    assert_eq!(
        items,
        [
            &json!({"site": "a", "files": ["x"], "dry_run": false}),
            &json!({"site": "b", "files": ["x"], "dry_run": false})
        ]
    );
    let keyed: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_step_runs WHERE detached = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(keyed, 0, "a flow case takes no key");
    assert!(!exists(&marker(&temp, "stow")));

    // The child's own case runs it for real, with `dry_run` bound to `true`.
    let own = json!({
        "overcoil_example": 2,
        "params": {"site": "a", "files": ["x"]},
        "expect": [{"check": "equals", "path": "/outputs/dry_run", "value": true}]
    });
    ok(put(&mut client, "stow", "dry", &own).await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "stow", "cases": [], "expected_revision": null}),
            Some("verify-stow"),
        )
        .await);
    let status = client
        .wait_for_verification(requested["verification_id"].as_str().unwrap())
        .await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let run = ok(client
        .call(
            "run.status",
            json!({"run_id": requested["runs"][0]["run_id"]}),
            None,
        )
        .await)["run"]
        .clone();
    assert_eq!(
        run["inputs"],
        json!({"site": "a", "files": ["x"], "dry_run": true})
    );
    assert!(exists(&marker(&temp, "stow")));
    let stow_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [child_id("7006")],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stow_runs, 1, "only the child's own verification ran it");
    running.stop().await;
}
