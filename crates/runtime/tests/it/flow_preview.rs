//! A flow's preview over the protocol endpoint (`spec/protocol/operations.md`, `run.preview`):
//! the flow's own invocation, which runs no process, its boundary forecast with its pins, and
//! each step, service and scope of its own block with every input its child would be given,
//! bound now or decided at run time. A flow whose child changed, or that nobody approved, is
//! reported as its gates would refuse it and has no fingerprint; a flow that asks first is
//! fingerprinted as the confirmation its request raises.

use crate::support;

use serde_json::{Map, Value, json};

use overcoil_fixtures::Manifest;
use overcoil_format::{Document, Risk, parse_document};
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::RunPreviewResult;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, Revocation, RevocationSubject,
    UnattendedVerdict,
};

use support::{Client, NOW_MS, Temp, variant};

const PARENT: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d1";
const INNER: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d2";
const CHANGED: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d3";
const UNAPPROVED: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d4";
const MISSING: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d5";
const ASKS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d6";
const LEAKS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d7";
const LOSES: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d8";
const UNRECORDED: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d9";
const SECRET: &str = "s3cret-value";

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// A flow with the ID `id`, named `name`, with the frontmatter lines `params` and the block.
    pub fn flow(id: &str, name: &str, params: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: 900\n{params}---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n\
             ```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// A flow declaring the text parameter `word` with a default, whose one step gives the
    /// child `suffix` that word.
    pub fn one_step(id: &str, name: &str, suffix: &str) -> Vec<u8> {
        flow(
            id,
            name,
            "params:\n  - {name: word, type: text, default: hello}\n",
            &format!(
                "steps:\n  - id: only\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{input: word}}}}\n",
                child_id(suffix)
            ),
        )
    }

    /// A child that prints the word it is given, with the ID suffix `suffix`.
    pub fn say(suffix: &str, name: &str) -> Vec<u8> {
        variant(
            suffix,
            name,
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        )
    }

    /// A version 2 work command taking a word with a default and a sensitive token, which reports
    /// a short note.
    pub fn report() -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: report\ntitle: Report\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 10\nparams:\n  - {{name: word, type: text, default: hello}}\n  - \
             {{name: token, type: text, sensitive: true}}\noutputs:\n  type: object\n  required: \
             [note]\n  properties:\n    note: {{type: string, maxLength: 64}}\n---\n\n# Report\n\n\
             Reports a note.\n\n## Run\n\n```bash\nprintf '{{\"note\": \"%s\"}}' \"$OC_WORD\"\n```\n",
            child_id("0003")
        )
        .into_bytes()
    }

    /// Writes a command and admits it under `allow_scoped` with `any_valid`, answering its pin.
    pub fn child(temp: &Temp, store: &mut Store, name: &str, bytes: &[u8]) -> ChildPin {
        temp.write_command(name, bytes);
        temp.admit(
            store,
            &format!("{name}.md"),
            bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        pin_of(bytes)
    }

    /// The pin of a command's bytes at its first generation.
    pub fn pin_of(bytes: &[u8]) -> ChildPin {
        let document = parse_document(bytes).document.unwrap();
        let command_id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        ChildPin {
            command_id,
            executable_digest: document.executable_digest(),
            generation: 1,
        }
    }

    /// Writes a flow and admits it under `policy` with its pins, as the app's flow approval
    /// would, answering its pin as a sub-flow.
    pub fn approve_flow(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        mut pins: Vec<ChildPin>,
        policy: Policy,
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
                    policy,
                    profiles: Vec::new(),
                    root: temp.root_id.clone(),
                    schema_digest: document.schema_digest(),
                    scope: (policy == Policy::AllowScoped).then_some(Scope::AnyValid),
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
                        step_grants: Vec::new(),
                        unattended: UnattendedVerdict {
                            eligible: true,
                            reasons: Vec::new(),
                        },
                    })),
                }),
                NOW_MS,
            )
            .unwrap();
        pin_of(bytes)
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

    /// `run.preview` of `command` with `inputs`.
    pub async fn preview(client: &mut Client, command: &str, inputs: Value) -> Response {
        client
            .call(
                "run.preview",
                json!({"command": command, "inputs": inputs, "expected_schema_digest": null}),
                None,
            )
            .await
    }

    /// Each gate's status and code, in the registry's order.
    pub fn gates(result: &Map<String, Value>) -> Vec<(String, String, Value)> {
        result["gates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|gate| {
                (
                    gate["gate"].as_str().unwrap().to_owned(),
                    gate["status"].as_str().unwrap().to_owned(),
                    gate["code"].clone(),
                )
            })
            .collect()
    }

    /// The step entry named `step`.
    pub fn step<'a>(result: &'a Map<String, Value>, step: &str) -> &'a Value {
        result["flow"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["step"] == step)
            .unwrap_or_else(|| panic!("no step {step}: {result:?}"))
    }

    /// How many runs the store holds.
    pub fn runs(temp: &Temp) -> i64 {
        temp.db()
            .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
            .unwrap()
    }
}

use helpers::*;

/// An approved flow whose pins hold: its own invocation runs no process and stops at its
/// deadline; every gate it can judge passes and its own scope covers its inputs, so it carries a
/// fingerprint. Each step lists its child and what it would be given: a flow input, masked when
/// either declaration is sensitive, a default its child declares, a literal, and an earlier
/// step's output decided at run time with the schema composition types it with, and how long an
/// offer it makes stays open, null for a step that makes none. A sub-flow is
/// one entry, never its own steps. Nothing is recorded, and the secret appears nowhere.
#[tokio::test]
async fn a_flows_preview_shows_each_steps_inputs_and_forecasts_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say("0001", "say"));
    let report_pin = child(&temp, &mut store, "report", &report());
    let inner_pin = approve_flow(
        &temp,
        &mut store,
        "inner",
        &one_step(INNER, "inner", "0001"),
        vec![say_pin.clone()],
        Policy::AllowScoped,
    );
    let block = format!(
        "steps:\n  - id: first\n    command: {{id: \"{say}\"}}\n    inputs: {{word: {{input: word}}}}\n\
         \x20 - id: second\n    command: {{id: \"{report}\", name: report}}\n    inputs: {{token: {{input: secret}}}}\n\
         \x20 - id: third\n    command: {{id: \"{say}\"}}\n    when: {{step: second, process: [succeeded]}}\n    person: offer\n    offer_seconds: 172800\n    inputs: {{word: {{from: second, output: /note}}}}\n\
         \x20 - id: fourth\n    flow: {{id: \"{INNER}\"}}\n    inputs: {{word: hi}}\n",
        say = child_id("0001"),
        report = child_id("0003"),
    );
    let parent = flow(
        PARENT,
        "parent",
        "params:\n  - {name: word, type: text, default: hello}\n  - {name: secret, type: text, sensitive: true}\n",
        &block,
    );
    approve_flow(
        &temp,
        &mut store,
        "parent",
        &parent,
        vec![say_pin, report_pin, inner_pin],
        Policy::AllowScoped,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let before = runs(&temp);
    let response = preview(
        &mut client,
        "parent",
        json!({"word": "Downloads", "secret": SECRET}),
    )
    .await;
    let text = serde_json::to_string(&response).unwrap();
    assert!(!text.contains(SECRET), "{text}");
    let result = ok(response);
    overcoil_fixtures::round_trip::<RunPreviewResult>(&Value::Object(result.clone())).unwrap();
    assert_eq!(runs(&temp), before, "a preview records nothing");

    assert_eq!(result["command"]["id"], PARENT);
    assert_eq!(
        result["authored"],
        json!({"title": "A flow", "risk": "low"})
    );
    assert_eq!(
        result["inputs"],
        json!({"word": "Downloads", "secret": {"masked": true, "param": "secret"}})
    );
    assert_eq!(
        result["resolved"],
        json!({"runner": "flow", "cwd": null, "executable": null, "argv": [],
               "environment": [], "profiles": [], "timeout_seconds": 900})
    );
    assert_eq!(result["unresolved"], json!([]));
    assert_eq!(
        gates(&result),
        [
            (
                "valid_definition".to_owned(),
                "pass".to_owned(),
                Value::Null
            ),
            ("integrity".to_owned(), "unknown".to_owned(), Value::Null),
            ("admission".to_owned(), "pass".to_owned(), Value::Null),
            ("enabled".to_owned(), "pass".to_owned(), Value::Null),
            ("caller".to_owned(), "pass".to_owned(), Value::Null),
            ("invocation".to_owned(), "pass".to_owned(), Value::Null),
        ]
    );
    let fingerprint = result["invocation_fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(fingerprint.len(), 64);

    let names: Vec<&str> = result["flow"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["step"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["first", "second", "third", "fourth"]);
    assert_eq!(result["flow"]["truncated"], false);
    assert_eq!(result["flow"]["omitted"], 0);
    assert_eq!(
        step(&result, "first"),
        &json!({
            "step": "first", "kind": "call", "scope": null,
            "child": {"command_id": child_id("0001"), "kind": "command", "name": "say"},
            "follows": [], "conditional": false, "always": false, "person": null,
            "for_each": null, "poll": false, "retry": false, "detach": null,
            "offer_seconds": null, "inputs": {"word": {"bound": "now", "value": "Downloads"}}
        })
    );
    assert_eq!(
        step(&result, "second")["inputs"],
        json!({
            "word": {"bound": "now", "value": "hello"},
            "token": {"bound": "now", "value": {"masked": true, "param": "token"}}
        })
    );
    let third = step(&result, "third");
    assert_eq!(third["follows"], json!(["second"]));
    assert_eq!(third["conditional"], true);
    assert_eq!(third["person"], "offer");
    assert_eq!(third["offer_seconds"], 172_800);
    assert_eq!(
        third["inputs"],
        json!({"word": {"bound": "run_time", "from": "output",
                        "schema": {"type": "string", "maxLength": 64}}})
    );
    assert_eq!(
        step(&result, "fourth")["child"],
        json!({"command_id": INNER, "kind": "flow", "name": "inner"})
    );
    assert_eq!(
        step(&result, "fourth")["inputs"],
        json!({"word": {"bound": "now", "value": "hi"}})
    );

    // The same inputs give the same fingerprint; another word, another one.
    let again = ok(preview(
        &mut client,
        PARENT,
        json!({"word": "Downloads", "secret": SECRET}),
    )
    .await);
    assert_eq!(again["invocation_fingerprint"], fingerprint.as_str());
    let other = ok(preview(
        &mut client,
        "fixtures/parent.md",
        json!({"word": "Desktop", "secret": SECRET}),
    )
    .await);
    assert_ne!(other["invocation_fingerprint"], fingerprint.as_str());

    // Inputs bind as `run.request` binds them, before anything is read.
    let missing = preview(&mut client, PARENT, json!({})).await.error.unwrap();
    assert_eq!(missing.code, "missing_input", "{missing:?}");
    let stale = client
        .call(
            "run.preview",
            json!({"command": PARENT, "inputs": {"secret": SECRET},
                   "expected_schema_digest": "sha256:stale"}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(stale.code, "stale_schema");
    running.stop().await;
}

/// A flow is previewed as its boundary would judge it: one whose child changed since the flow
/// was approved fails admission with `child_changed`, one nobody approved with
/// `never_approved`, and neither carries a fingerprint. One whose child no file holds fails its
/// valid definition and still lists its steps, the unresolved child named by its ID alone with
/// only the inputs the step binds.
#[tokio::test]
async fn a_flow_whose_child_changed_or_is_missing_is_reported_not_runnable() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let original = say("0011", "edited");
    let edited_pin = child(&temp, &mut store, "edited", &original);
    approve_flow(
        &temp,
        &mut store,
        "changed",
        &one_step(CHANGED, "changed", "0011"),
        vec![edited_pin],
        Policy::AllowScoped,
    );
    // The child's file changes what it runs after the flow pinned it.
    let changed = String::from_utf8(original)
        .unwrap()
        .replace("\"%s\"", "\"%s!\"");
    temp.write_command("edited", changed.as_bytes());

    child(&temp, &mut store, "plain", &say("0012", "plain"));
    temp.write_command("unapproved", &one_step(UNAPPROVED, "unapproved", "0012"));

    let gone = say("0013", "gone");
    approve_flow(
        &temp,
        &mut store,
        "missing",
        &one_step(MISSING, "missing", "0013"),
        vec![pin_of(&gone)],
        Policy::AllowScoped,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;

    let changed = ok(preview(&mut client, CHANGED, json!({})).await);
    let admission = &changed["gates"][2];
    assert_eq!(admission["status"], "fail", "{changed:?}");
    assert_eq!(admission["code"], "not_approved");
    assert_eq!(admission["details"]["reason"], "child_changed");
    assert_eq!(changed["gates"][0]["status"], "pass");
    assert_eq!(changed["invocation_fingerprint"], Value::Null);
    assert_eq!(changed["gates"][5]["status"], "unknown");

    let unapproved = ok(preview(&mut client, "unapproved", json!({"word": "hi"})).await);
    assert_eq!(unapproved["gates"][2]["code"], "not_approved");
    assert_eq!(
        unapproved["gates"][2]["details"]["reason"],
        "never_approved"
    );
    assert_eq!(unapproved["invocation_fingerprint"], Value::Null);
    assert_eq!(
        step(&unapproved, "only")["inputs"],
        json!({"word": {"bound": "now", "value": "hi"}})
    );

    let missing = ok(preview(&mut client, MISSING, json!({})).await);
    assert_eq!(
        gates(&missing),
        [
            (
                "valid_definition".to_owned(),
                "fail".to_owned(),
                json!("command_invalid")
            ),
            ("integrity".to_owned(), "unknown".to_owned(), Value::Null),
            ("admission".to_owned(), "unknown".to_owned(), Value::Null),
            ("enabled".to_owned(), "unknown".to_owned(), Value::Null),
            ("caller".to_owned(), "pass".to_owned(), Value::Null),
            ("invocation".to_owned(), "unknown".to_owned(), Value::Null),
        ]
    );
    assert_eq!(missing["invocation_fingerprint"], Value::Null);
    assert_eq!(
        step(&missing, "only")["child"],
        json!({"command_id": child_id("0013"), "kind": "command", "name": null})
    );
    assert_eq!(
        step(&missing, "only")["inputs"],
        json!({"word": {"bound": "now", "value": "hello"}})
    );
    running.stop().await;
}

/// A flow whose pinned child lost its approval, revoked after the flow pinned it or never
/// recorded at all, is previewed as its boundary would judge it: its admission fails with
/// `child_changed` and it carries no fingerprint.
#[tokio::test]
async fn a_flow_whose_child_is_unapproved_is_reported_not_runnable() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let revoked_pin = child(&temp, &mut store, "revoked", &say("0021", "revoked"));
    approve_flow(
        &temp,
        &mut store,
        "loses",
        &one_step(LOSES, "loses", "0021"),
        vec![revoked_pin],
        Policy::AllowScoped,
    );
    store
        .append(
            Payload::Revocation(Revocation {
                capability: None,
                command_id: Some(child_id("0021")),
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
    // The child's file is the one pinned, but no admission of it was ever recorded.
    let never = say("0022", "never");
    temp.write_command("never", &never);
    approve_flow(
        &temp,
        &mut store,
        "unrecorded",
        &one_step(UNRECORDED, "unrecorded", "0022"),
        vec![pin_of(&never)],
        Policy::AllowScoped,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    for flow in [LOSES, UNRECORDED] {
        let result = ok(preview(&mut client, flow, json!({})).await);
        assert_eq!(result["gates"][0]["status"], "pass", "{flow}: {result:?}");
        let admission = &result["gates"][2];
        assert_eq!(admission["status"], "fail", "{flow}: {result:?}");
        assert_eq!(admission["code"], "not_approved", "{flow}");
        assert_eq!(admission["details"]["reason"], "child_changed", "{flow}");
        assert_eq!(result["gates"][5]["status"], "unknown", "{flow}");
        assert_eq!(result["invocation_fingerprint"], Value::Null, "{flow}");
    }
    running.stop().await;
}

/// A sensitive flow input is masked by the flow's own declaration wherever a step still lists
/// it, though the parameter it reaches isn't sensitive: bound to a child's plain parameter, bound
/// in a step whose child resolves to nothing, and as the list a fan-out goes over. Composition
/// refuses each of these, so the flow fails its valid definition, yet its steps are listed, and
/// the secret appears nowhere in the response.
#[tokio::test]
async fn a_sensitive_flow_input_is_masked_by_the_flows_declaration_alone() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    drop(store);
    temp.write_command("say", &say("0001", "say"));
    let block = format!(
        "steps:\n  - id: plain\n    command: {{id: \"{say}\"}}\n    inputs: {{word: {{input: secret}}}}\n\
         \x20 - id: lost\n    command: {{id: \"{lost}\"}}\n    inputs: {{word: {{input: secret}}}}\n\
         \x20 - id: fan\n    command: {{id: \"{say}\"}}\n    for_each: {{over: {{input: secret}}, as: item, max_items: 2}}\n    inputs: {{word: {{each: item, path: \"\"}}}}\n",
        say = child_id("0001"),
        lost = child_id("0099"),
    );
    temp.write_command(
        "leaks",
        &flow(
            LEAKS,
            "leaks",
            "params:\n  - {name: secret, type: text, sensitive: true}\n",
            &block,
        ),
    );

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let response = preview(&mut client, LEAKS, json!({"secret": SECRET})).await;
    let text = serde_json::to_string(&response).unwrap();
    assert!(!text.contains(SECRET), "{text}");
    let result = ok(response);
    assert_eq!(result["gates"][0]["status"], "fail", "{result:?}");
    assert_eq!(result["invocation_fingerprint"], Value::Null);
    let masked = json!({"bound": "now", "value": {"masked": true, "param": "secret"}});
    assert_eq!(step(&result, "plain")["inputs"], json!({"word": masked}));
    let lost = step(&result, "lost");
    assert_eq!(lost["child"]["name"], Value::Null, "{lost:?}");
    assert_eq!(lost["inputs"], json!({"word": masked}));
    assert_eq!(step(&result, "fan")["for_each"]["over"], masked);
    running.stop().await;
}

/// A flow whose approval asks before each run forecasts its invocation gate unknown, and its
/// preview's fingerprint is the one its request's confirmation names in `run.pending`, which is
/// what the person's answer covers.
#[tokio::test]
async fn a_flow_that_asks_first_is_fingerprinted_as_its_confirmation() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = child(&temp, &mut store, "say", &say("0001", "say"));
    approve_flow(
        &temp,
        &mut store,
        "asks",
        &one_step(ASKS, "asks", "0001"),
        vec![say_pin],
        Policy::Confirm,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let previewed = ok(preview(&mut client, ASKS, json!({"word": "once"})).await);
    assert_eq!(previewed["gates"][5]["status"], "unknown");
    let fingerprint = previewed["invocation_fingerprint"].clone();
    assert!(fingerprint.is_string());

    let requested = ok(client
        .call(
            "run.request",
            json!({"command": ASKS, "inputs": {"word": "once"}, "expected_schema_digest": null}),
            Some("asks-1"),
        )
        .await);
    assert_eq!(requested["state"], "awaiting_confirmation");
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let pending = ok(app.call("run.pending", json!({}), None).await);
    let run = pending["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run_id"] == requested["run_id"])
        .unwrap();
    assert_eq!(run["invocation_fingerprint"], fingerprint);
    running.stop().await;
}

/// A scope's preview, from the format area's composition fixture: the scope, its service and its
/// inner steps follow the block's order; a fan-out shows its bounds and the list it reads, never
/// its items; a lease, a readiness value, an item and a collection are decided at run time, each
/// typed as composition types it; a retried step, a poll, a clean-up step and a hand-off's caps
/// are each said; and an unbound parameter with a default is bound now.
#[tokio::test]
async fn a_scopes_services_items_and_hand_offs_are_previewed() {
    let temp = Temp::new();
    let manifest = Manifest::load("format", "composition-2").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "composes-flow-scope")
        .unwrap();
    for (position, file) in case
        .member("files")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .enumerate()
    {
        let bytes = manifest.input_bytes(file).unwrap();
        temp.write_command(&format!("file-{position:02}"), &bytes);
    }
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let sites = json!([{"folder": "/tmp/site", "pages": ["/", "/about"]}]);
    let result = ok(preview(&mut client, "preview-pages", json!({"sites": sites})).await);
    assert_eq!(result["gates"][0]["status"], "pass", "{result:?}");
    assert_eq!(result["gates"][2]["details"]["reason"], "never_approved");

    let order: Vec<(&str, &str, Value)> = result["flow"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["step"].as_str().unwrap(),
                entry["kind"].as_str().unwrap(),
                entry["scope"].clone(),
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            ("build", "call", Value::Null),
            ("per_site", "scope", Value::Null),
            ("server", "service", json!("per_site")),
            ("check", "call", json!("per_site")),
            ("summarize", "call", json!("per_site")),
            ("wait_publish", "call", Value::Null),
            ("notify", "call", Value::Null),
        ]
    );
    assert_eq!(step(&result, "build")["retry"], true);
    assert_eq!(step(&result, "build")["inputs"], json!({}));
    let scope = step(&result, "per_site");
    assert_eq!(scope["child"], Value::Null);
    assert_eq!(
        scope["for_each"],
        json!({"over": {"bound": "now", "value": sites}, "max_items": 4, "max_parallel": 1})
    );
    assert_eq!(
        step(&result, "server")["child"],
        json!({"command_id": "6e2f1d3b-8c4a-4fab-9d7e-2a3b4c5d6e7f", "kind": "command",
               "name": "static-preview"})
    );
    assert_eq!(
        step(&result, "server")["inputs"],
        json!({
            "folder": {"bound": "run_time", "from": "each",
                       "schema": {"type": "string", "maxLength": 1024}},
            "port": {"bound": "run_time", "from": "lease",
                     "schema": {"type": "integer", "minimum": 5181, "maximum": 5190}}
        })
    );
    let check = step(&result, "check");
    assert_eq!(
        check["for_each"],
        json!({"over": {"bound": "run_time", "from": "each",
                        "schema": {"type": "array", "maxItems": 20,
                                   "items": {"type": "string", "maxLength": 200}}},
               "max_items": 20, "max_parallel": 2})
    );
    assert_eq!(check["inputs"]["port"]["from"], "ready");
    assert_eq!(
        check["inputs"]["port"]["schema"],
        json!({"type": "integer", "minimum": 5181, "maximum": 5190})
    );
    assert_eq!(check["inputs"]["page"]["from"], "each");
    let summarize = step(&result, "summarize");
    assert_eq!(summarize["always"], true);
    assert_eq!(summarize["inputs"]["results"]["from"], "collect");
    assert_eq!(step(&result, "wait_publish")["poll"], true);
    let notify = step(&result, "notify");
    assert_eq!(notify["detach"], json!({"max_live": 2, "max_per_day": 10}));
    assert_eq!(
        notify["offer_seconds"], 86_400,
        "a hand-off's offers last 24 hours"
    );
    assert_eq!(notify["for_each"]["over"]["from"], "collect");
    assert_eq!(
        notify["inputs"],
        json!({
            "title": {"bound": "run_time", "from": "each",
                      "schema": {"type": "string", "maxLength": 4000}},
            "dry_run": {"bound": "now", "value": false}
        })
    );
    running.stop().await;
}
