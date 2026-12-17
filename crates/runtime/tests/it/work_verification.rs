//! Previews, saved examples and verifications of version 2 work commands, with a real runtime
//! (`spec/protocol/operations.md`, command references and `run.preview`;
//! `spec/results/examples.md`, inputs, dry runs and verifiers; `spec/results/verification.md`):
//! a work command's preview shows a `json` input as the file it reaches the command through,
//! which exists only once a run does, and the command's `effects` and `outputs` as the author's
//! statements, and fingerprints the invocation the run is prepared with; its version 2 cases
//! are written and verified with `dry_run` bound to `true` in every run, its case runs' and its
//! verifier's alike, and a command declaring `effects: external` without `dry_run` takes no case.
//! A proposal verification's target names every declared parameter, `json` ones included, and a
//! case path outside a parameter's `within` is refused only when its run binds it. A service
//! takes no case and no verification.

#![cfg(debug_assertions)]

use crate::support;

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, parse_document};
use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::{Running, start};
use support::{Client, Temp, answering};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A command's ID from its suffix.
    pub fn id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory, which a test's path inputs name.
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
            id(suffix),
            serde_json::to_string(&argv).unwrap(),
        )
        .into_bytes()
    }

    /// The approval of a command's current file under `policy`, as the app decides it.
    pub fn decision(bytes: &[u8], policy: &str, scope: Value) -> Value {
        let Some(Document::V2(command)) = parse_document(bytes).document else {
            panic!("{:?}", parse_document(bytes).diagnostics);
        };
        let document = Document::V2(command.clone());
        json!({
            "command_id": command.frontmatter.id, "executable_digest": document.executable_digest(),
            "schema_digest": document.schema_digest(), "policy": policy, "scope": scope,
            "target": null, "profiles": [], "secret_grants": []
        })
    }

    /// `decision.admit` of `decision` with the assertion the app obtains for it.
    pub async fn admit(app: &mut Client, decision: &Value) {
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
    }

    pub async fn clients(temp: &Temp, running: &Running) -> (Client, Client) {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (app, local)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub async fn preview(client: &mut Client, command: &str, inputs: Value) -> Response {
        client
            .call(
                "run.preview",
                json!({"command": command, "inputs": inputs, "expected_schema_digest": null}),
                None,
            )
            .await
    }

    /// `example.put` of one case holding only `example.json`, based on the examples revision
    /// `example.list` reports now.
    pub async fn put(client: &mut Client, command: &str, case: &str, example: &Value) -> Response {
        let listed = client
            .call("example.list", json!({"command": command}), None)
            .await;
        let revision = listed
            .result
            .map_or(Value::Null, |listed| listed["examples_revision"].clone());
        client
            .call(
                "example.put",
                json!({
                    "command": command,
                    "case": case,
                    "expected_examples_revision": revision,
                    "files": [{"path": "example.json", "encoding": "utf8", "content": example.to_string()}]
                }),
                Some(&format!("put-{command}-{case}").replace(['/', '.'], "-")),
            )
            .await
    }

    /// The codes and fields of a refusal's diagnostics.
    pub fn codes(response: Response) -> Vec<(String, Value)> {
        let error = response.error.expect("the write is refused");
        assert_eq!(error.code, "validation_failed", "{error:?}");
        error
            .diagnostics
            .iter()
            .map(|diagnostic| {
                let value = serde_json::to_value(diagnostic).unwrap();
                (
                    value["code"].as_str().unwrap().to_owned(),
                    value["field"].clone(),
                )
            })
            .collect()
    }

    pub fn runs(temp: &Temp) -> i64 {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
            .unwrap()
    }
}

use helpers::*;

/// A work command's preview binds its inputs as `run.request` does and describes the run its
/// preparation gives: its `json` input's `argv` reference is a mask naming the parameter, the
/// file is an unresolved `input_file` fact, `OC_INPUT_DIR` is named with no value, and a value far
/// past the invocation bound counts for nothing in it, since the run passes a path. A path
/// outside its `within` is an unresolved `path_input` fact. `authored` carries the command's
/// `effects`, `local` when it declares none, and its `outputs`. Nothing is recorded, and once
/// the command is approved the preview's fingerprint is the one its run waits to be confirmed
/// with.
#[tokio::test]
async fn a_work_commands_preview_shows_its_input_files_and_its_statements() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let base = base(&temp);
    let place = base.join("place");
    std::fs::create_dir(&place).unwrap();
    let members = format!(
        "params:\n  - name: shape\n    type: json\n    schema: {{type: object, required: [size], properties: {{size: {{type: integer}}}}}}\n\
         \x20 - name: place\n    type: path\n    kind: directory\n    within: ['{}']\n\
         outputs:\n  type: object\n  required: [tag]\n  properties:\n    tag: {{type: string}}\n",
        base.display()
    );
    let shaped = temp.write_command(
        "shaped",
        &support::touch_id(work(
            "0301",
            "shaped",
            &members,
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {\"tag\": \"x\"}}' > \"$OC_RESULT\"",
            &[json!({"param": "shape"}), json!({"param": "place"})],
        )),
    );
    temp.write_command(
        "sender",
        &work(
            "0302",
            "sender",
            "effects: external\nparams:\n  - {name: dry_run, type: boolean, default: true}\n",
            "true",
            &[],
        ),
    );
    let running = start(temp.config()).await.unwrap();
    let (mut app, mut local) = clients(&temp, &running).await;
    let before = runs(&temp);

    let place_text = place.to_string_lossy().into_owned();
    let previewed = ok(preview(
        &mut local,
        "shaped",
        json!({"shape": {"size": 2}, "place": place_text}),
    )
    .await);
    let argv = previewed["resolved"]["argv"].as_array().unwrap();
    assert_eq!(
        argv[argv.len() - 2..],
        [json!({"masked": true, "param": "shape"}), json!(place_text)]
    );
    assert_eq!(
        previewed["unresolved"],
        json!([{
            "fact": "input_file",
            "field": "/params/inputs/shape",
            "reason": overcoil_engine::preview::INPUT_FILE_REASON
        }])
    );
    let environment = previewed["resolved"]["environment"].as_array().unwrap();
    let named = |name: &str| {
        environment
            .iter()
            .find(|variable| variable["name"] == name)
            .unwrap_or_else(|| panic!("{name} in {environment:?}"))
            .clone()
    };
    assert_eq!(
        (
            &named("OC_INPUT_DIR")["source"],
            &named("OC_INPUT_DIR")["value"]
        ),
        (&json!("baseline"), &Value::Null)
    );
    assert_eq!(named("OC_SHAPE")["source"], "param");
    assert_eq!(previewed["inputs"]["shape"], json!({"size": 2}));
    assert_eq!(previewed["authored"]["effects"], "local");
    assert_eq!(previewed["authored"]["outputs"]["required"], json!(["tag"]));
    assert_eq!(previewed["gates"][2]["code"], "not_approved");
    assert_eq!(previewed["invocation_fingerprint"], Value::Null);

    // A path outside its `within` is a fact the preview names, not a refusal.
    let outside = ok(preview(
        &mut local,
        "shaped",
        json!({"shape": {"size": 2}, "place": "/usr"}),
    )
    .await);
    assert!(
        outside["unresolved"]
            .as_array()
            .unwrap()
            .iter()
            .any(|fact| fact["fact"] == "path_input" && fact["field"] == "/params/inputs/place"),
        "{:?}",
        outside["unresolved"]
    );
    // A value the schema refuses is refused as `run.request` refuses it.
    let refused = preview(
        &mut local,
        "shaped",
        json!({"shape": {"size": "2"}, "place": place_text}),
    )
    .await
    .error
    .unwrap();
    assert_eq!(
        (refused.code.as_str(), &refused.details["constraint"]),
        ("invalid_input", &json!("schema"))
    );
    let sender = ok(preview(&mut local, "sender", json!({})).await);
    assert_eq!(sender["authored"]["effects"], "external");
    assert!(
        sender["authored"].get("outputs").is_none(),
        "it declares none"
    );
    assert!(sender["authored"].get("effects").is_some());
    assert_eq!(runs(&temp), before, "a preview records nothing");

    // Approved with its `run: touch_id`, the run waits for the person with the invocation the
    // preview fingerprinted, whatever the size of its `json` value.
    admit(&mut app, &decision(&shaped, "confirm", Value::Null)).await;
    let large = json!({"shape": {"size": 3, "pad": "x".repeat(100_000)}, "place": place_text});
    let previewed = ok(preview(&mut local, "shaped", large.clone()).await);
    let fingerprint = previewed["invocation_fingerprint"].clone();
    assert!(fingerprint.is_string(), "{previewed:?}");
    let requested = ok(local
        .call(
            "run.request",
            json!({"command": "shaped", "inputs": large, "expected_schema_digest": null}),
            Some("large"),
        )
        .await);
    assert_eq!(requested["state"], "awaiting_confirmation");
    let run_id = requested["run_id"].as_str().unwrap();
    let pending = ok(app.call("run.pending", json!({}), None).await);
    let waiting = pending["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run_id"] == run_id)
        .unwrap()
        .clone();
    assert_eq!(waiting["invocation_fingerprint"], fingerprint);
    assert!(app.confirm_pending(run_id).await.ok);
    let ended = local.wait_for_run(run_id).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    running.stop().await;
}

/// A work command's version 2 cases are written against its declarations, a `json` value as
/// itself, and verified as real runs, each binding the declared `dry_run` to `true` whatever its
/// default: a case can't give it another value, and a command declaring `effects: external`
/// without it takes no case. Its outputs are read against its declaration, and a version 2
/// verifier's run binds its own `dry_run` to `true` too and gets its `json` default as the file
/// it reaches the command through. A service takes no case and is never
/// verified, and no case names one as its verifier.
#[tokio::test]
async fn a_work_commands_cases_are_verified_with_dry_run_bound_to_true() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let mover = temp.write_command(
        "mover",
        &work(
            "0311",
            "mover",
            "effects: external\nparams:\n\
             \x20 - name: shape\n    type: json\n    schema: {type: object, required: [size], properties: {size: {type: integer}}}\n\
             \x20 - {name: dry_run, type: boolean, default: false}\n\
             outputs:\n  type: object\n  required: [dry_run, size]\n  properties:\n    \
             dry_run: {type: boolean}\n    size: {type: integer}\n",
            "size=$(sed 's/.*\"size\":\\([0-9]*\\).*/\\1/' \"$OC_SHAPE\") && \
             printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Moved\", \"outputs\": {\"dry_run\": %s, \"size\": %s}}' \"$OC_DRY_RUN\" \"$size\" > \"$OC_RESULT\"",
            &[],
        ),
    );
    let checker = temp.write_command(
        "checker",
        &work(
            "0313",
            "checker",
            "effects: external\nparams:\n  - {name: dry_run, type: boolean, default: false}\n\
             \x20 - {name: limits, type: json, schema: {type: object}, default: {max: 9}}\n",
            "if [ \"$OC_DRY_RUN\" = true ] && [ -f \"$OC_VERIFY_RESULT\" ] \
             && grep -q '\"max\":9' \"$OC_LIMITS\"; then s=complete; else s=failed; fi; \
             printf '{\"overcoil_result\": 1, \"status\": \"%s\", \"summary\": \"Checked\"}' \"$s\" > \"$OC_RESULT\"",
            &[],
        ),
    );
    temp.write_command(
        "pusher",
        &work("0314", "pusher", "effects: external\n", "true", &[]),
    );
    let manifest = overcoil_fixtures::Manifest::load("format", "valid-2").unwrap();
    let service = manifest.file("files/service-command.md").unwrap();
    temp.write_command("serve", &service);
    let Some(Document::V2(service)) = parse_document(&service).document else {
        panic!("the service fixture is valid");
    };
    let service_id = service.frontmatter.id.clone();
    let running = start(temp.config()).await.unwrap();
    let (mut app, mut local) = clients(&temp, &running).await;

    // `effects: external` without `dry_run`: no case of it can be verified.
    assert_eq!(
        codes(
            put(
                &mut local,
                "pusher",
                "one",
                &json!({"overcoil_example": 2, "expect": [{"check": "exists", "path": ""}]}),
            )
            .await
        ),
        [("verification_has_effects".to_owned(), Value::Null)]
    );
    // A case gives `dry_run` no value but `true`, and names no service as its verifier.
    assert_eq!(
        codes(
            put(
                &mut local,
                "mover",
                "acting",
                &json!({"overcoil_example": 2, "params": {"shape": {"size": 1}, "dry_run": false},
                        "expect": [{"check": "exists", "path": ""}]}),
            )
            .await
        ),
        [(
            "verification_has_effects".to_owned(),
            json!("/params/dry_run")
        )]
    );
    assert_eq!(
        codes(
            put(
                &mut local,
                "mover",
                "served",
                &json!({"overcoil_example": 2, "params": {"shape": {"size": 1}},
                        "verifier": service_id}),
            )
            .await
        ),
        [("example_verifier_unusable".to_owned(), json!("/verifier"))]
    );
    // A service takes no case and no verification, each refused as `run.request` refuses it,
    // and its case is never written.
    let put_refused = put(
        &mut local,
        "fixtures/serve.md",
        "one",
        &json!({"overcoil_example": 2, "expect": [{"check": "exists", "path": ""}]}),
    )
    .await
    .error
    .unwrap();
    let verify_refused = local
        .call(
            "verify.request",
            json!({"command": "fixtures/serve.md", "cases": [], "expected_revision": null}),
            Some("verify-serve"),
        )
        .await
        .error
        .unwrap();
    for (op, refused) in [
        ("example.put", put_refused),
        ("verify.request", verify_refused),
    ] {
        assert_eq!(
            (
                refused.code.as_str(),
                &Value::Object(refused.details.clone()),
                refused.field.as_deref()
            ),
            (
                "invalid_params",
                &json!({"reason": "service_only"}),
                Some("/params/command")
            ),
            "{op}: {refused:?}"
        );
    }
    let listed = ok(local
        .call(
            "example.list",
            json!({"command": "fixtures/serve.md"}),
            None,
        )
        .await);
    assert_eq!(
        (&listed["examples_revision"], &listed["cases"]),
        (&Value::Null, &json!([]))
    );

    let small = json!({
        "overcoil_example": 2,
        "params": {"shape": {"size": 3}},
        "expect": [
            {"check": "equals", "path": "/status", "value": "complete"},
            {"check": "equals", "path": "/outputs/dry_run", "value": true},
            {"check": "equals", "path": "/outputs/size", "value": 3}
        ],
        "verifier": id("0313")
    });
    let wrong = json!({
        "overcoil_example": 2,
        "params": {"shape": {"size": 4}, "dry_run": true},
        "expect": [{"check": "equals", "path": "/outputs/size", "value": 5}]
    });
    ok(put(&mut local, "mover", "small", &small).await);
    ok(put(&mut local, "mover", "wrong", &wrong).await);

    for bytes in [&mover, &checker] {
        admit(
            &mut app,
            &decision(bytes, "allow_scoped", json!({"kind": "any_valid"})),
        )
        .await;
    }
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "mover", "cases": [], "expected_revision": null}),
            Some("verify-mover"),
        )
        .await);
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();
    let small_run = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    let status = local.wait_for_verification(&verification_id).await;
    assert_eq!(status["state"], "failed", "{status:?}");
    let record = &status["record"];
    let small_rep = &record["cases"][0]["repetitions"][0];
    assert_eq!(record["cases"][0]["case"], "small");
    assert_eq!(small_rep["passed"], true, "{small_rep:?}");
    assert_eq!(small_rep["verifier"]["command_id"], id("0313"));
    assert_eq!(small_rep["verifier"]["status"], "complete");
    assert_eq!(small_rep["verifier"]["passed"], true);
    let wrong_rep = &record["cases"][1]["repetitions"][0];
    assert_eq!(
        wrong_rep["assertions"][0],
        json!({"check": "equals", "path": "/outputs/size", "artifact": null, "passed": false, "reason": "not_equal"})
    );
    // The run bound the case's `json` value as itself and `dry_run` to `true`, though its
    // default is `false` and the case gave none.
    let run = ok(local
        .call("run.status", json!({"run_id": small_run}), None)
        .await)["run"]
        .clone();
    assert_eq!(
        run["inputs"],
        json!({"shape": {"size": 3}, "dry_run": true})
    );
    assert_eq!(run["task_outcome"]["outputs_accepted"], true);
    running.stop().await;
}

/// A proposal verification of a destructive work command waits for the person under the
/// proposal basis's `confirm_target`, with an `inputs` target naming every parameter the command
/// declares, its `json` one included (`spec/policy/decisions.md`, the proposal basis). Nothing is
/// typed: a target response is refused, and the confirmation takes presence.
#[tokio::test]
async fn a_proposal_verifications_target_names_a_work_commands_json_parameter() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let bytes = String::from_utf8(work(
        "0321",
        "wiper",
        "params:\n\
         \x20 - {name: shape, type: json, schema: {type: object}}\n\
         \x20 - {name: dry_run, type: boolean, default: false}\n",
        "printf '{\"overcoil_result\": 1, \"status\": \"complete\", \"summary\": \"Wiped\"}' > \"$OC_RESULT\"",
        &[],
    ))
    .unwrap()
    .replace("risk: low", "risk: destructive");
    temp.write_command("wiper", bytes.as_bytes());
    let running = start(temp.config()).await.unwrap();
    let (mut app, mut local) = clients(&temp, &running).await;
    let case = json!({
        "overcoil_example": 2,
        "params": {"shape": {"size": 1}},
        "expect": [{"check": "equals", "path": "/status", "value": "complete"}]
    });
    ok(put(&mut local, "wiper", "one", &case).await);

    let shown = ok(app
        .call("command.show", json!({"command": id("0321")}), None)
        .await);
    let requested = ok(app
        .call(
            "decision.verify_proposal",
            json!({"command_id": id("0321"), "executable_digest": shown["executable_digest"], "cases": []}),
            None,
        )
        .await);
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();
    let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    assert_eq!(requested["runs"][0]["state"], "awaiting_confirmation");
    let pending = ok(app.call("run.pending", json!({}), None).await);
    let waiting = pending["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run_id"] == run_id.as_str())
        .unwrap()
        .clone();
    assert_eq!(waiting["policy"], "confirm_target");
    assert_eq!(
        waiting["target"],
        json!({"kind": "inputs", "params": ["shape", "dry_run"]})
    );
    // Nothing is typed: the run is `touch_id` by the recorded policies, so a target response is
    // refused and the confirmation takes Touch ID instead.
    let shape =
        String::from_utf8(overcoil_format::json_string_form(&json!({"size": 1})).unwrap()).unwrap();
    let typed = app
        .call(
            "decision.confirm_run",
            json!({
                "run_id": run_id,
                "answer": "confirm",
                "invocation_fingerprint": waiting["invocation_fingerprint"],
                "target": {"kind": "inputs", "values": {"shape": shape, "dry_run": "true"}},
                "presence": null
            }),
            None,
        )
        .await;
    assert_eq!(
        typed
            .error
            .as_ref()
            .map(|e| (e.code.as_str(), e.field.as_deref())),
        Some(("invalid_params", Some("/params/target")))
    );
    let confirmed = app.confirm_pending(&run_id).await;
    assert!(confirmed.ok, "{:?}", confirmed.error);
    let status = local.wait_for_verification(&verification_id).await;
    assert_eq!(status["state"], "passed", "{status:?}");
    running.stop().await;
}

/// `within` is checked when a run binds a case path, never when the case is written: a case
/// path for a parameter whose `within` roots don't hold the examples folder is written, and
/// every run of the case is refused for it (`spec/results/examples.md`, inputs).
#[tokio::test]
async fn a_case_path_outside_within_is_written_and_refused_when_its_run_binds_it() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let base = base(&temp);
    let place = base.join("place");
    std::fs::create_dir(&place).unwrap();
    let placed = temp.write_command(
        "placed",
        &work(
            "0331",
            "placed",
            &format!(
                "params:\n  - name: place\n    type: path\n    within: ['{}']\n",
                place.display()
            ),
            "printf '{\"overcoil_result\": 1, \"status\": \"complete\", \"summary\": \"Placed\"}' > \"$OC_RESULT\"",
            &[json!({"param": "place"})],
        ),
    );
    let running = start(temp.config()).await.unwrap();
    let (mut app, mut local) = clients(&temp, &running).await;
    let case = json!({
        "overcoil_example": 2,
        "params": {"place": "input"},
        "expect": [{"check": "equals", "path": "/status", "value": "complete"}]
    });
    ok(put(&mut local, "placed", "inside", &case).await);
    admit(
        &mut app,
        &decision(&placed, "allow_scoped", json!({"kind": "any_valid"})),
    )
    .await;
    let requested = local
        .call(
            "verify.request",
            json!({"command": "placed", "cases": [], "expected_revision": null}),
            Some("verify-placed"),
        )
        .await;
    let refused = requested.error.expect("the case's run is refused");
    assert_eq!(
        (
            refused.code.as_str(),
            refused.field.as_deref(),
            &refused.details["constraint"]
        ),
        (
            "invalid_input",
            Some("/params/inputs/place"),
            &json!("within")
        )
    );
    running.stop().await;
}
