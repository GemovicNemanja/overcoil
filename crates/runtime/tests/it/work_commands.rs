//! Version 2 work commands approved on the approval endpoint and run, with a real runtime
//! (`spec/policy/decisions.md`, `decision.admit`; `spec/protocol/operations.md`, command
//! references and `run.request`; `spec/results/run-directories.md`; `spec/policy/flows.md`,
//! conflicts and `exclusive`): a work command is approved under the digests of its version 2
//! canonical form, and a client's request of it passes every gate a version 1 command's run
//! passes, its `json` value reaching it as a file, its `path` input held to its `within` and its
//! result read against its `outputs`; a flow whose child is one waits for the child's own approval and carries a
//! re-acknowledgment through a new generation of it, unless a trust-relevant fact of it changed;
//! and runs sharing an `exclusive` name wait for each other whatever requested them, two flows
//! sharing a child and a client's run of another command included.

use crate::support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, parse_document};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{RunStepsResult, WaitingOn};
use overcoil_runtime::serve::{Running, start};
use overcoil_runtime::watching::Change;
use overcoil_store::policy::{Admission, Payload, Policy};
use overcoil_store::runs::RunChange;
use support::{
    BOUND, Client, FakeWatcher, OUTLASTING_SECONDS, Temp, answering, appended_and_consumed,
    outlasting,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e1";
const OTHER_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e2";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A command's ID from its suffix.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory the tests' commands write into and wait on.
    pub fn base(temp: &Temp) -> PathBuf {
        std::fs::canonicalize(temp.support.parent().unwrap()).unwrap()
    }

    /// A version 2 work command with the ID suffix `suffix`, declaring the members given as YAML,
    /// running `script` under `/bin/sh` with `extra` after it as its positional arguments.
    pub fn work(suffix: &str, name: &str, members: &str, script: &str, extra: &[Value]) -> Vec<u8> {
        let mut argv = vec![json!("/bin/sh"), json!("-c"), json!(script), json!("sh")];
        argv.extend(extra.iter().cloned());
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A command\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 30\n{members}---\n\n# A command\n\nRuns one process.\n\n\
             ## Run\n\n```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&argv).unwrap(),
        )
        .into_bytes()
    }

    /// A flow with the ID `id` and its `flow` block, declaring the text parameter `word`.
    pub fn flow(id: &str, name: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {OUTLASTING_SECONDS}\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step calling the command `suffix`, binding `word` to `binding` when it is some.
    pub fn step(name: &str, suffix: &str, binding: Option<&str>) -> String {
        let inputs = binding
            .map(|binding| format!("    inputs: {{word: {binding}}}\n"))
            .unwrap_or_default();
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n{inputs}",
            child_id(suffix)
        )
    }

    pub fn document(bytes: &[u8]) -> Document {
        parse_document(bytes)
            .document
            .unwrap_or_else(|| panic!("{:?}", parse_document(bytes).diagnostics))
    }

    fn id_of(bytes: &[u8]) -> String {
        match document(bytes) {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        }
    }

    /// The approval of a command's current file under `policy`, as the app decides it.
    pub fn decision(bytes: &[u8], policy: &str, scope: Value) -> Value {
        let document = document(bytes);
        json!({
            "command_id": id_of(bytes), "executable_digest": document.executable_digest(),
            "schema_digest": document.schema_digest(), "policy": policy, "scope": scope,
            "target": null, "profiles": [], "secret_grants": []
        })
    }

    pub fn pin(bytes: &[u8], generation: u64) -> Value {
        json!({
            "command_id": id_of(bytes), "executable_digest": document(bytes).executable_digest(),
            "generation": generation
        })
    }

    /// The app on the approval endpoint, which the accepting verifier lets through.
    pub async fn app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// `decision.admit` of `decision` with the assertion the app obtains for it.
    pub async fn admit(app: &mut Client, decision: &Value) -> Map<String, Value> {
        let issued = app
            .call("decision.challenge", json!({"decision": decision}), None)
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let challenge = issued.result.unwrap()["challenge"].clone();
        let admitted = app
            .call(
                "decision.admit",
                json!({"decision": decision, "presence": answering(&challenge)}),
                None,
            )
            .await;
        assert!(admitted.ok, "{:?}", admitted.error);
        admitted.result.unwrap()
    }

    /// The refusal of `decision.admit` of `decision`, challenged first when the challenge is
    /// issued, which appends nothing.
    pub async fn refused(app: &mut Client, temp: &Temp, decision: &Value) -> ProtocolError {
        let before = appended_and_consumed(temp);
        let issued = app
            .call("decision.challenge", json!({"decision": decision}), None)
            .await;
        let presence = match issued.result {
            Some(result) => answering(&result["challenge"]),
            None => Value::Null,
        };
        let answered = app
            .call(
                "decision.admit",
                json!({"decision": decision, "presence": presence}),
                None,
            )
            .await;
        assert_eq!(
            appended_and_consumed(temp),
            before,
            "a refusal appends nothing"
        );
        answered.error.expect("the decision is refused")
    }

    /// The current admission of a command, read from the store's records.
    pub fn admission_of(temp: &Temp, command_id: &str) -> Admission {
        temp.open_store()
            .records()
            .unwrap()
            .into_iter()
            .filter_map(|record| match record.payload {
                Payload::Admission(admission) if admission.command_id == command_id => {
                    Some(admission)
                }
                _ => None,
            })
            .max_by_key(|admission| admission.generation)
            .unwrap()
    }

    /// Approves a flow under `allow_scoped` for every valid input, its grants the ones the
    /// forecast derives for each step under `allow_scoped`, pinning `children`.
    pub async fn approve_flow(app: &mut Client, flow: &[u8], steps: &[&str], children: Value) {
        let asked = decision(flow, "allow_scoped", json!({"kind": "any_valid"}));
        let forecast = app.call("admission.forecast", asked, None).await;
        assert!(forecast.ok, "{:?}", forecast.error);
        let forecast = forecast.result.unwrap();
        let derived = forecast["flow"]["steps"].as_array().unwrap();
        assert_eq!(
            derived
                .iter()
                .map(|step| step["step"].clone())
                .collect::<Vec<_>>(),
            steps.iter().map(|step| json!(step)).collect::<Vec<_>>()
        );
        assert!(
            derived.iter().all(|step| step["exceeds"].is_null()),
            "{forecast:?}"
        );
        let mut approve = decision(flow, "allow_scoped", json!({"kind": "any_valid"}));
        approve["children"] = children;
        approve["step_grants"] = forecast["flow"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["grant"].clone())
            .collect();
        admit(app, &approve).await;
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    pub fn runs(temp: &Temp) -> i64 {
        db(temp)
            .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
            .unwrap()
    }

    /// When a run's process started and when the run ended.
    pub fn span(temp: &Temp, run_id: &str) -> (i64, i64) {
        db(temp)
            .query_row(
                "SELECT started_at, ended_at FROM runs WHERE run_id = ?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    /// The ID of the next run of `command_id` the runtime reports in `state`, within a bound no
    /// passing run reaches.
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

    /// `run.request` of `command` with `inputs`, answering its result or refusal.
    pub async fn request(
        client: &mut Client,
        command: &str,
        inputs: Value,
        request_id: &str,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let answered = client
            .call(
                "run.request",
                json!({"command": command, "inputs": inputs, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        match answered.error {
            Some(error) => Err(Box::new(error)),
            None => Ok(answered.result.unwrap()),
        }
    }

    /// The runtime started with a watcher the test reports file changes through.
    pub async fn watched(temp: &Temp) -> (Running, Arc<FakeWatcher>) {
        let watcher = FakeWatcher::new();
        let mut config = temp.config();
        config.watcher = watcher.clone();
        let running = start(config).await.unwrap();
        watcher.until_watched(1).await;
        (running, watcher)
    }

    /// Writes a command file and waits until the catalogue serves it, its change reported as the
    /// platform would; the bound is one no healthy runtime reaches.
    pub async fn edit(
        temp: &Temp,
        watcher: &FakeWatcher,
        app: &mut Client,
        name: &str,
        bytes: &[u8],
    ) {
        temp.write_command(name, bytes);
        watcher.report(vec![Change::At(temp.root.clone())]);
        let revision = overcoil_format::full_file_revision(bytes);
        tokio::time::timeout(BOUND, async {
            loop {
                let shown = app
                    .call(
                        "command.show",
                        json!({"command": format!("fixtures/{name}.md")}),
                        None,
                    )
                    .await;
                if shown
                    .result
                    .is_some_and(|result| result["full_file_revision"] == revision)
                {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the catalogue never served {name}.md"));
    }

    /// A script that waits for the file `name` beside the support directory.
    pub fn waits_for(temp: &Temp, name: &str) -> String {
        format!(
            "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
            base(temp).join(name).display()
        )
    }

    pub fn release(temp: &Temp, name: &str) {
        std::fs::write(base(temp).join(name), b"").unwrap();
    }

    /// Whether two runs' spans never overlapped.
    pub fn apart(temp: &Temp, one: &str, other: &str) -> bool {
        let (one_started, one_ended) = span(temp, one);
        let (other_started, other_ended) = span(temp, other);
        other_started >= one_ended || one_started >= other_ended
    }

    pub fn under(path: &Path, name: &str) -> String {
        path.join(name).to_string_lossy().into_owned()
    }
}

use helpers::*;

/// A version 2 work command approved on the approval endpoint, with the digests of its version 2
/// canonical form, runs when a client asks for it, as a version 1 command does: its `json` value
/// reaches it as the file its binding and its `argv` reference name, in its run's input
/// directory, with no flow's scratch folder or run ID; its outputs are read against its
/// declaration, and outputs it reports that the declaration refuses fail its task. A value its
/// schema refuses and a path outside its `within` are refused before anything is recorded, and
/// the debug build's entry, which requests flows alone, refuses it with `not_a_flow`.
#[tokio::test]
async fn a_work_command_approved_on_the_approval_endpoint_runs_when_a_client_asks() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let base = base(&temp);
    let place = base.join("place");
    std::fs::create_dir(&place).unwrap();
    let seen = under(&base, "seen");
    let script = format!(
        "printf '%s\\n%s\\n%s\\n%s\\n' \"${{OC_FLOW_DIR-unset}}\" \"${{OC_PARENT_RUN_ID-unset}}\" \"$OC_INPUT_DIR\" \"$1\" > '{seen}' && \
         cat \"$OC_SHAPE\" > '{seen}-shape' && \
         printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Seen\", \"outputs\": {{\"tag\": \"%s\"}}}}' \"$OC_TAG\" > \"$OC_RESULT\""
    );
    let members = format!(
        "params:\n  - name: shape\n    type: json\n    schema: {{type: object, required: [size], properties: {{size: {{type: integer}}}}}}\n\
         \x20 - name: place\n    type: path\n    kind: directory\n    within: ['{}']\n\
         \x20 - name: tag\n    type: text\n    default: plain\n\
         outputs:\n  type: object\n  required: [tag]\n  properties:\n    tag: {{type: string, maxLength: 16}}\n",
        base.display()
    );
    let shaped = temp.write_command(
        "shaped",
        &work(
            "0201",
            "shaped",
            &members,
            &script,
            &[json!({"param": "shape"})],
        ),
    );
    let running = start(temp.config()).await.unwrap();
    let mut app = app(&running).await;
    let mut client = local(&temp, &running).await;

    // The debug build's entry requests flows alone.
    #[cfg(debug_assertions)]
    {
        let refused = running
            .request_flow(
                &temp.credential().principal_id,
                &child_id("0201"),
                &Map::new(),
                "flow-entry",
            )
            .await
            .unwrap_err();
        assert_eq!(
            (refused.code.as_str(), &refused.details["reason"]),
            ("invalid_params", &json!("not_a_flow"))
        );
    }
    // Nobody approved it yet, so its request is recorded and refused at the admission gate.
    let inputs = json!({"shape": {"size": 2, "a": [true]}, "place": place.to_string_lossy()});
    let unapproved = request(&mut client, &child_id("0201"), inputs.clone(), "r-0")
        .await
        .unwrap_err();
    assert_eq!(
        (unapproved.code.as_str(), &unapproved.details["reason"]),
        ("not_approved", &json!("never_approved"))
    );

    let admitted = admit(
        &mut app,
        &decision(&shaped, "allow_scoped", json!({"kind": "any_valid"})),
    )
    .await;
    assert_eq!(admitted["generation"], 1);
    let recorded = admission_of(&temp, &child_id("0201"));
    let document = document(&shaped);
    assert!(matches!(document, Document::V2(_)));
    let canonical: Value = serde_json::from_slice(&document.canonical_bytes()).unwrap();
    assert_eq!(canonical["canonicalization"], 2);
    assert_eq!(
        (recorded.executable_digest, recorded.schema_digest),
        (document.executable_digest(), document.schema_digest())
    );

    let before = runs(&temp);
    for (inputs, constraint) in [
        (
            json!({"shape": {"size": "2"}, "place": place.to_string_lossy()}),
            "schema",
        ),
        (json!({"shape": {"size": 2}, "place": "/usr"}), "within"),
    ] {
        let refused = request(
            &mut client,
            "shaped",
            inputs,
            &format!("refused-{constraint}"),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "invalid_input", "{constraint}");
        assert_eq!(refused.details["constraint"], constraint);
    }
    assert_eq!(runs(&temp), before, "a refused binding records nothing");

    let requested = request(&mut client, "fixtures/shaped", inputs, "r-1")
        .await
        .unwrap();
    assert_eq!(requested["state"], "queued", "its scope covers the inputs");
    let run_id = requested["run_id"].as_str().unwrap();
    let ended = client.wait_for_run(run_id).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let inputs_dir = temp.support.join("runs").join(run_id).join("inputs");
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        format!(
            "unset\nunset\n{}\n{}\n",
            inputs_dir.display(),
            inputs_dir.join("shape.json").display()
        )
    );
    assert_eq!(
        std::fs::read_to_string(format!("{seen}-shape")).unwrap(),
        r#"{"a":[true],"size":2}"#
    );
    let status = client
        .call("run.status", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    let status = &status["run"];
    assert_eq!(
        status["inputs"],
        json!({"shape": {"a": [true], "size": 2}, "place": place.to_string_lossy(), "tag": "plain"})
    );
    assert_eq!(
        status["task_outcome"],
        json!({"status": "complete", "result_file": "valid", "outputs_accepted": true})
    );
    let names: Vec<&str> = status["environment"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variable| variable["name"].as_str().unwrap())
        .filter(|name| name.starts_with("OC_"))
        .collect();
    assert!(names.contains(&"OC_INPUT_DIR"), "{names:?}");
    assert!(
        !names.contains(&"OC_FLOW_DIR") && !names.contains(&"OC_PARENT_RUN_ID"),
        "a run outside a flow gets none of a step's bindings: {names:?}"
    );

    // Outputs its declaration refuses fail its task, whatever the routine said of it.
    let long = json!({
        "shape": {"size": 1}, "place": place.to_string_lossy(), "tag": "a-tag-far-too-long-to-pass"
    });
    let requested = request(&mut client, "shaped", long, "r-2").await.unwrap();
    let ended = client
        .wait_for_run(requested["run_id"].as_str().unwrap())
        .await;
    assert_eq!(
        ended["task_outcome"]["outputs_accepted"], false,
        "{ended:?}"
    );
    running.stop().await;
}

/// A flow whose child is a version 2 work command carried over for exactly one word: a dynamic
/// edge into it exceeds the child's scope, so the flow is refused until the child itself is
/// approved under its run setting, and then approved with the grant derived again and run. A new Run block of the child, approved on its own, carries the flow named
/// in `reacknowledge`; an `exclusive` name or an `effects` it declares since is a trust-relevant
/// change, and the whole decision is refused naming it.
#[tokio::test]
async fn a_flows_work_command_child_is_approved_on_its_own_and_carries_its_flow() {
    let temp = Temp::new();
    let members = "params:\n  - name: word\n    type: text\n";
    let say = temp.write_command(
        "say",
        &work("0211", "say", members, "printf '%s' \"$OC_WORD\"", &[]),
    );
    // The child's approval was carried over with an exact scope, which no new approval records.
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "say.md",
            &say,
            Policy::AllowScoped,
            Some(support::exact_word("hi")),
        );
    }
    let flow_bytes = temp.write_command(
        "flow",
        &flow(
            FLOW,
            "says",
            &format!("steps:\n{}", step("only", "0211", Some("{input: word}"))),
        ),
    );
    let (running, watcher) = watched(&temp).await;
    let mut app = app(&running).await;

    let asked = decision(&flow_bytes, "allow_scoped", json!({"kind": "any_valid"}));
    let forecast = app.call("admission.forecast", asked, None).await;
    assert!(forecast.ok, "{:?}", forecast.error);
    let forecast = forecast.result.unwrap();
    assert_eq!(forecast["flow"]["steps"][0]["exceeds"], "scope");
    let mut approve = decision(&flow_bytes, "allow_scoped", json!({"kind": "any_valid"}));
    approve["children"] = json!([pin(&say, 1)]);
    approve["step_grants"] = json!([forecast["flow"]["steps"][0]["grant"]]);
    let exceeds = refused(&mut app, &temp, &approve).await;
    assert_eq!(
        (exceeds.code.as_str(), &exceeds.details["reason"]),
        ("step_grant_exceeds_child", &json!("scope"))
    );
    // The child's own tap records its run setting, `automatic`, and the same grant lies within.
    admit(
        &mut app,
        &decision(&say, "allow_scoped", json!({"kind": "any_valid"})),
    )
    .await;
    approve["children"] = json!([pin(&say, 2)]);
    let admitted = admit(&mut app, &approve).await;
    assert!(!admitted.contains_key("appended"), "{admitted:?}");
    let pins = admission_of(&temp, FLOW).flow.unwrap().children;
    assert_eq!(
        (pins[0].command_id.as_str(), pins[0].generation),
        (child_id("0211").as_str(), 2)
    );

    let mut client = local(&temp, &running).await;
    let ran = request(&mut client, FLOW, json!({"word": "there"}), "f-1")
        .await
        .unwrap();
    let ended = client.wait_for_run(ran["run_id"].as_str().unwrap()).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    // A new Run block, whose routine is no agent's, changes no trust-relevant fact.
    let reworded = work("0211", "say", members, "printf 'said %s' \"$OC_WORD\"", &[]);
    edit(&temp, &watcher, &mut app, "say", &reworded).await;
    let mut carried = decision(&reworded, "allow_scoped", json!({"kind": "any_valid"}));
    carried["reacknowledge"] = json!([{"command_id": FLOW}]);
    admit(&mut app, &carried).await;
    let pins = admission_of(&temp, FLOW).flow.unwrap().children;
    assert_eq!(pins[0].generation, 3);
    assert_eq!(
        pins[0].executable_digest,
        document(&reworded).executable_digest()
    );
    let ran = request(&mut client, FLOW, json!({"word": "again"}), "f-2")
        .await
        .unwrap();
    let ended = client.wait_for_run(ran["run_id"].as_str().unwrap()).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    let locking = work(
        "0211",
        "say",
        &format!("{members}exclusive: [disk]\n"),
        "printf 'said %s' \"$OC_WORD\"",
        &[],
    );
    edit(&temp, &watcher, &mut app, "say", &locking).await;
    let mut changed = decision(&locking, "allow_scoped", json!({"kind": "any_valid"}));
    changed["reacknowledge"] = json!([{"command_id": FLOW}]);
    let error = refused(&mut app, &temp, &changed).await;
    assert_eq!(
        (error.code.as_str(), Value::Object(error.details)),
        (
            "reacknowledgment_refused",
            json!({"command_id": FLOW, "reason": "trust_relevant_change", "fact": "exclusive"})
        )
    );
    // So is a new `effects`, which a version 1 command can't declare.
    let reaching = work(
        "0211",
        "say",
        &format!("{members}effects: external\n"),
        "printf 'said %s' \"$OC_WORD\"",
        &[],
    );
    edit(&temp, &watcher, &mut app, "say", &reaching).await;
    let mut changed = decision(&reaching, "allow_scoped", json!({"kind": "any_valid"}));
    changed["reacknowledge"] = json!([{"command_id": FLOW}]);
    let error = refused(&mut app, &temp, &changed).await;
    assert_eq!(
        (error.code.as_str(), Value::Object(error.details)),
        (
            "reacknowledgment_refused",
            json!({"command_id": FLOW, "reason": "trust_relevant_change", "fact": "effects"})
        )
    );
    assert_eq!(admission_of(&temp, &child_id("0211")).generation, 3);
    running.stop().await;
}

/// Two flows sharing a child that declares an `exclusive` name, the child and both flows
/// approved through `decision.admit` on the approval endpoint, queue behind each other: the
/// second flow's step waits in `queued`, `run.steps` naming the first flow's step run as the run
/// ahead of it, and a client's own run of another command declaring the name waits too, while a
/// run of a command declaring no name, requested after it, runs at once. No two of the three
/// runs sharing the name overlap.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_flows_sharing_an_exclusive_child_queue_behind_each_other() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let lock = "exclusive: [lock]\n";
    let held = temp.write_command(
        "held",
        &outlasting(work("0221", "held", lock, &waits_for(&temp, "go"), &[])),
    );
    let beside = temp.write_command("beside", &work("0222", "beside", lock, "exit 0", &[]));
    let free = temp.write_command("free", &work("0223", "free", "", "exit 0", &[]));
    let first = temp.write_command(
        "first",
        &flow(
            FLOW,
            "first",
            &format!("steps:\n{}", step("hold", "0221", None)),
        ),
    );
    let second = temp.write_command(
        "second",
        &flow(
            OTHER_FLOW,
            "second",
            &format!("steps:\n{}", step("hold", "0221", None)),
        ),
    );
    let running = start(temp.config()).await.unwrap();
    let mut app = app(&running).await;
    for command in [&held, &beside, &free] {
        admit(
            &mut app,
            &decision(command, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
    }
    approve_flow(&mut app, &first, &["hold"], json!([pin(&held, 1)])).await;
    approve_flow(&mut app, &second, &["hold"], json!([pin(&held, 1)])).await;

    let mut changes = running.run_changes();
    let mut client = local(&temp, &running).await;
    let first_run = request(&mut client, FLOW, json!({}), "first")
        .await
        .unwrap();
    let first_step = reaches(&mut changes, &child_id("0221"), "running").await;
    let second_run = request(&mut client, OTHER_FLOW, json!({}), "second")
        .await
        .unwrap();
    let second_run = second_run["run_id"].as_str().unwrap().to_owned();
    let second_step = reaches(&mut changes, &child_id("0221"), "queued").await;
    let listed = client
        .call("run.steps", json!({"run_id": second_run}), None)
        .await;
    let rows =
        overcoil_fixtures::round_trip::<RunStepsResult>(&Value::Object(listed.result.unwrap()))
            .unwrap()
            .items;
    let waiting = rows[0].waiting.as_ref().expect("the step waits");
    assert_eq!(waiting.on, WaitingOn::RunAhead);
    assert_eq!(waiting.run_ids, std::slice::from_ref(&first_step));
    let direct = request(&mut client, "beside", json!({}), "beside")
        .await
        .unwrap();
    assert_eq!(direct["state"], "queued");
    let direct = direct["run_id"].as_str().unwrap().to_owned();
    // A run queued behind one that waits only for a name, with places left under the running
    // limit, starts and ends while that one still waits.
    let unrelated = request(&mut client, "free", json!({}), "free")
        .await
        .unwrap();
    let unrelated = unrelated["run_id"].as_str().unwrap().to_owned();
    assert_eq!(
        client.wait_for_run(&unrelated).await["state"],
        "succeeded",
        "a run waiting for a name holds up no run of another command"
    );
    let still = client
        .call("run.status", json!({"run_id": direct}), None)
        .await
        .result
        .unwrap();
    assert_eq!(still["run"]["state"], "queued");

    release(&temp, "go");
    for run_id in [first_run["run_id"].as_str().unwrap(), &second_run, &direct] {
        assert_eq!(
            client.wait_for_run(run_id).await["state"],
            "succeeded",
            "{run_id}"
        );
    }
    assert!(
        apart(&temp, &first_step, &second_step),
        "the flows' steps never overlapped"
    );
    assert!(
        apart(&temp, &first_step, &direct),
        "the client's run waited for the step"
    );
    assert!(
        apart(&temp, &second_step, &direct),
        "nor ran beside the second step"
    );
    running.stop().await;
}

/// A schedule its command's version 1 file holds and its approval turned on is judged against the
/// version 2 file's declarations: a version 2 file that requires a `json` input its saved inputs
/// leave out is invalid, with the format's diagnostic at the entry, and approving one they bind
/// against keeps the schedule on in the same step, under the new generation. A second entry's `json` saved input
/// is checked against its schema: one it accepts is turned on with its version, and one it
/// refuses makes the file invalid.
#[tokio::test]
async fn a_schedule_of_a_command_now_at_version_2_binds_under_version_2() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let entries = json!([{
        "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"},
        "inputs": {},
    }]);
    let scheduled = |bytes: &[u8]| support::file_schedules::with_schedule(bytes, &entries);
    let first = temp.write_command(
        "plain",
        &scheduled(&support::variant(
            "0231",
            "plain",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        )),
    );
    let (running, watcher) = watched(&temp).await;
    let mut app = app(&running).await;
    let mut client = local(&temp, &running).await;
    admit(
        &mut app,
        &decision(&first, "allow_scoped", json!({"kind": "any_valid"})),
    )
    .await;
    let ids = support::file_schedules::in_file_order(&temp, &child_id("0231"));
    assert_eq!(ids.len(), 1, "{ids:?}");
    let schedule_id = ids[0].clone();

    // A required `json` input the schedule never saved: the file no longer validates, so no
    // version of it can be approved with that entry.
    let requiring = scheduled(&work(
        "0231",
        "plain",
        "params:\n  - name: word\n    type: text\n    default: hello\n\
         \x20 - name: areas\n    type: json\n    schema: {type: array, maxItems: 8, items: {type: string, maxLength: 64}}\n",
        "printf '%s' \"$OC_WORD\"",
        &[],
    ));
    let diagnostics = parse_document(&requiring).diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.field.as_deref() == Some("/schedule/0/inputs/areas")),
        "{diagnostics:?}"
    );

    // With a default, the saved inputs bind against the version 2 declarations.
    let second = scheduled(&work(
        "0231",
        "plain",
        "params:\n  - name: word\n    type: text\n    default: hello\n\
         \x20 - name: areas\n    type: json\n    default: [caches]\n    \
         schema: {type: array, maxItems: 8, items: {type: string, maxLength: 64}}\n",
        "printf '%s' \"$OC_WORD\"",
        &[],
    ));
    edit(&temp, &watcher, &mut app, "plain", &second).await;
    admit(
        &mut app,
        &decision(&second, "allow_scoped", json!({"kind": "any_valid"})),
    )
    .await;
    assert_eq!(
        support::file_schedules::in_file_order(&temp, &child_id("0231")),
        std::slice::from_ref(&schedule_id),
        "the entry is unchanged, so its schedule is kept"
    );
    let shown = client
        .call("schedule.show", json!({"schedule_id": schedule_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        (
            &shown["schedule"]["state"],
            &shown["schedule"]["generation"]
        ),
        (&json!("enabled"), &json!(2)),
        "{shown:?}"
    );
    assert!(
        shown.get("step_forecasts").is_none(),
        "a work command has none"
    );

    // A second entry with a `json` saved input its schema accepts is turned on with its
    // version; one the schema refuses makes the file invalid.
    let both = |areas: Value| {
        support::file_schedules::with_schedule(
            &second,
            &json!([
                {"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"}, "inputs": {}},
                {"timing": {"kind": "daily", "times": ["10:00"], "time_zone": "UTC"},
                 "inputs": {"areas": areas}},
            ]),
        )
    };
    let wrong = both(json!({"caches": true}));
    let diagnostics = parse_document(&wrong).diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.field.as_deref() == Some("/schedule/1/inputs/areas")),
        "{diagnostics:?}"
    );
    let third = both(json!(["caches", "worktrees"]));
    edit(&temp, &watcher, &mut app, "plain", &third).await;
    admit(
        &mut app,
        &decision(&third, "allow_scoped", json!({"kind": "any_valid"})),
    )
    .await;
    let held = support::file_schedules::in_file_order(&temp, &child_id("0231"));
    assert_eq!(held.len(), 2, "{held:?}");
    assert_eq!(held[0], schedule_id, "the first entry keeps its schedule");
    running.stop().await;
}
