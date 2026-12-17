//! Saved examples and verification runs over the real sockets (`spec/results/examples.md`,
//! `spec/results/verification.md`, `spec/protocol/operations.md`): cases written, listed and
//! removed as managed writes; a verification's repetitions run as real runs through every gate,
//! each with an empty state directory of its own; the record holds what the engine resolved;
//! a verifier receives copies of what it checks; and a verification a restart interrupted is
//! settled from what its runs left.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PROBE_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b6001";
    pub const CHECKER_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b6002";

    /// A command that reads its `log_file` input, reports the file's line count, and writes the
    /// number of entries its state directory held when it started to `state.json`.
    pub fn probe() -> Vec<u8> {
        let script = r#"test -f "$1" || exit 4
n=$(ls -A "$OC_STATE_DIR" | wc -l | tr -d ' ')
printf '{"entries":%s}' "$n" > "$OC_ARTIFACT_DIR/state.json"
touch "$OC_STATE_DIR/seen"
printf '{"overcoil_result":1,"status":"complete","findings":{"lines":%s}}' "$(wc -l < "$1" | tr -d ' ')" > "$OC_RESULT""#;
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            script,
            "sh",
            {"param": "log_file"}
        ]))
        .unwrap();
        format!(
            "---\novercoil: 1\nid: \"{PROBE_ID}\"\nname: probe\ntitle: Probe\nrisk: confirm\n\
             cwd: /tmp\ntimeout_seconds: 10\nparams:\n  - name: log_file\n    type: path\n    \
             kind: file\n    must_exist: true\n---\n\n# Probe\n\nCounts lines.\n\n## Run\n\n\
             ```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A verifier: complete when the copied result reports one line and the copied case folder
    /// holds the input, failed otherwise; it also records that its inputs were copies.
    pub fn checker() -> Vec<u8> {
        let script = r#"grep -q '"lines":1' "$OC_VERIFY_RESULT" && test -f "$OC_VERIFY_CASE_DIR/input/app.log" && test -f "$OC_VERIFY_ARTIFACT_DIR/state.json" && s=complete || s=incomplete
printf '{"overcoil_result":1,"status":"%s"}' "$s" > "$OC_RESULT""#;
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{CHECKER_ID}\"\nname: checker\ntitle: Checker\nrisk: confirm\n\
             cwd: /tmp\ntimeout_seconds: 10\n---\n\n# Checker\n\nChecks a probe run.\n\n\
             ## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A root holding the probe and the checker, each admitted under `policy`.
    pub fn world(policy: Policy, scope: Option<Scope>, admit: bool) -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes) in [("probe", probe()), ("checker", checker())] {
            temp.write_command(name, &bytes);
            if admit {
                temp.admit(
                    &mut store,
                    &format!("{name}.md"),
                    &bytes,
                    policy,
                    scope.clone(),
                );
            }
        }
        temp
    }

    pub fn ok(response: overcoil_protocol::envelope::Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn file(path: &str, content: &str) -> Value {
        json!({"path": path, "encoding": "utf8", "content": content})
    }

    /// A case reading `input/app.log`, which holds one line.
    pub fn case_files(example: &Value) -> Value {
        json!([
            file("example.json", &example.to_string()),
            file("input/app.log", "ERROR disk quota exceeded\n")
        ])
    }

    pub async fn put(
        client: &mut Client,
        case: &str,
        expected: Value,
        example: &Value,
        id: &str,
    ) -> overcoil_protocol::envelope::Response {
        client
            .call(
                "example.put",
                json!({
                    "command": "probe",
                    "case": case,
                    "expected_examples_revision": expected,
                    "files": case_files(example)
                }),
                Some(id),
            )
            .await
    }

    pub async fn revision(client: &mut Client) -> Value {
        ok(client
            .call("example.list", json!({"command": "probe"}), None)
            .await)["examples_revision"]
            .clone()
    }

    /// Waits until the verification is no longer in progress.
    pub async fn settled(client: &mut Client, verification_id: &str) -> Map<String, Value> {
        client.wait_for_verification(verification_id).await
    }

    pub fn marker(temp: &Temp) -> std::path::PathBuf {
        temp.support.join("state").join(PROBE_ID)
    }

    pub fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn revision_of_disk(temp: &Temp) -> Value {
        let folder = temp.root.join("probe.examples");
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    out.push((
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        fs::read(&path).unwrap(),
                    ));
                }
            }
        }
        walk(&folder, &folder, &mut files);
        files.sort();
        let mut input = Vec::new();
        for (path, bytes) in files {
            input.extend_from_slice(path.as_bytes());
            input.push(0);
            input.extend_from_slice(bytes.len().to_string().as_bytes());
            input.push(0);
            input.extend_from_slice(&bytes);
        }
        Value::String(overcoil_runtime::digests::sha256_hex(&input))
    }
}

use helpers::*;

#[tokio::test]
async fn cases_are_written_listed_and_removed_as_managed_writes() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), true);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let empty = ok(local
        .call("example.list", json!({"command": "probe"}), None)
        .await);
    assert_eq!(empty["examples_revision"], Value::Null);
    assert_eq!(empty["cases"], json!([]));
    assert_eq!(empty["verification"], json!([]));

    let example = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/status", "value": "complete"}]
    });
    let first = put(&mut local, "known", Value::Null, &example, "put-1").await;
    assert_eq!(first.deduplicated, Some(false));
    let written = ok(first);
    assert_eq!(written["previous_examples_revision"], Value::Null);
    let revision = written["examples_revision"].clone();
    let folder = temp.root.join("probe.examples").join("known");
    assert_eq!(
        fs::read_to_string(folder.join("input/app.log")).unwrap(),
        "ERROR disk quota exceeded\n"
    );
    assert_eq!(revision, revision_of_disk(&temp));

    // A retry replays the result; the same request ID with other parameters conflicts.
    let replayed = put(&mut local, "known", Value::Null, &example, "put-1").await;
    assert_eq!(replayed.deduplicated, Some(true));
    assert_eq!(ok(replayed)["examples_revision"], revision);
    let conflict = put(&mut local, "other", Value::Null, &example, "put-1").await;
    assert_eq!(conflict.error.unwrap().code, "request_id_conflict");

    // A stale expectation conflicts, naming the current revision, and writes nothing.
    let stale = put(&mut local, "second", Value::Null, &example, "put-2").await;
    let error = stale.error.unwrap();
    assert_eq!(error.code, "revision_conflict");
    assert_eq!(error.details["current_revision"], revision);
    assert!(!temp.root.join("probe.examples").join("second").exists());

    // An invalid case is refused with the results area's diagnostics; nothing is written.
    let invalid = put(
        &mut local,
        "second",
        revision.clone(),
        &json!({"overcoil_example": 1, "params": {"logfile": "input/app.log"}, "expect": [{"check": "exists", "path": ""}]}),
        "put-3",
    )
    .await;
    let error = invalid.error.unwrap();
    assert_eq!(error.code, "validation_failed");
    assert_eq!(error.diagnostics[0].code, "example_param_unknown");
    assert_eq!(
        error.diagnostics[0].field.as_deref(),
        Some("/params/logfile")
    );
    let missing = local
        .call(
            "example.put",
            json!({
                "command": "probe",
                "case": "second",
                "expected_examples_revision": revision,
                "files": [file("example.json", &json!({"overcoil_example": 1, "params": {"log_file": "input/app.log"}, "expect": [{"check": "exists", "path": ""}]}).to_string())]
            }),
            Some("put-4"),
        )
        .await;
    assert_eq!(
        missing.error.unwrap().diagnostics[0].code,
        "example_file_missing"
    );
    assert!(!temp.root.join("probe.examples").join("second").exists());
    assert_eq!(revision_of_disk(&temp), revision);

    // The listing names the case, with its files when asked, and the current pair unverified.
    let listed = ok(local
        .call(
            "example.list",
            json!({"command": "probe", "include_content": true}),
            None,
        )
        .await);
    assert_eq!(listed["cases"][0]["name"], "known");
    let paths: Vec<&str> = listed["cases"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["example.json", "input/app.log"]);
    assert_eq!(listed["verification"][0]["status"], "unverified");
    assert_eq!(listed["verification"][0]["examples_revision"], revision);

    // Removal checks the case and the revision, and the last case leaves no revision.
    let wrong = local
        .call(
            "example.remove",
            json!({"command": "probe", "case": "known", "expected_examples_revision": "stale"}),
            Some("remove-1"),
        )
        .await;
    assert_eq!(wrong.error.unwrap().code, "revision_conflict");
    let absent = local
        .call(
            "example.remove",
            json!({"command": "probe", "case": "nope", "expected_examples_revision": revision}),
            Some("remove-2"),
        )
        .await;
    let error = absent.error.unwrap();
    assert_eq!(error.code, "not_found");
    assert_eq!(error.details["resource"], "example");
    let removed = ok(local
        .call(
            "example.remove",
            json!({"command": "probe", "case": "known", "expected_examples_revision": revision}),
            Some("remove-3"),
        )
        .await);
    assert_eq!(removed["examples_revision"], Value::Null);
    assert!(!folder.exists());
    assert_eq!(
        names(&temp.root.join("probe.examples")),
        Vec::<String>::new(),
        "no staging folder is left behind"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: verification never touches live routine state. Every repetition is a real
/// run with an empty state directory of its own; the record holds each assertion's outcome and
/// reason and never the value it found; a passing verification is scoped to its revision.
#[tokio::test]
async fn verification_runs_are_real_runs_that_never_touch_live_state() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), true);
    let live = marker(&temp);
    fs::create_dir_all(&live).unwrap();
    fs::write(live.join("checkpoint"), "42").unwrap();
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let known = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [
            {"check": "equals", "path": "/status", "value": "complete"},
            {"check": "equals", "path": "/findings/lines", "value": 1},
            {"check": "equals", "path": "/entries", "artifact": "state.json", "value": 0}
        ],
        "repeat": 2
    });
    let wrong = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/findings/lines", "value": 5}]
    });
    let first = ok(put(&mut local, "known", Value::Null, &known, "put-k").await);
    ok(put(
        &mut local,
        "wrong",
        first["examples_revision"].clone(),
        &wrong,
        "put-w",
    )
    .await);
    let revision = revision(&mut local).await;

    let requested = local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-1"),
        )
        .await;
    assert_eq!(requested.deduplicated, Some(false));
    let requested = ok(requested);
    assert_eq!(requested["state"], "in_progress");
    assert_eq!(requested["examples_revision"], revision);
    let runs = requested["runs"].as_array().unwrap();
    let plan: Vec<(String, u64)> = runs
        .iter()
        .map(|r| {
            (
                r["case"].as_str().unwrap().to_owned(),
                r["repetition"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        plan,
        [
            ("known".to_owned(), 1),
            ("known".to_owned(), 2),
            ("wrong".to_owned(), 1)
        ]
    );
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();

    let status = settled(&mut local, &verification_id).await;
    assert_eq!(status["state"], "failed");
    assert_eq!(status["cases"][0]["case"], "known");
    assert_eq!(status["cases"][0]["passed"], true);
    assert_eq!(status["cases"][1]["passed"], false);
    let record = &status["record"];
    assert_eq!(record["overcoil_verification"], 1);
    assert_eq!(record["state"], "failed");
    assert_eq!(record["examples_revision"], revision);
    let wrong_rep = &record["cases"][1]["repetitions"][0];
    assert_eq!(wrong_rep["passed"], false);
    assert_eq!(
        wrong_rep["assertions"][0],
        json!({"check": "equals", "path": "/findings/lines", "artifact": null, "passed": false, "reason": "not_equal"})
    );
    assert_eq!(
        record["cases"][0]["repetitions"][1]["assertions"][2]["passed"], true,
        "the second repetition started from empty state too"
    );

    // Each repetition is an ordinary run in the history, requested by the verification.
    let run_id = runs[0]["run_id"].as_str().unwrap();
    let run = ok(local
        .call("run.status", json!({"run_id": run_id}), None)
        .await)["run"]
        .clone();
    assert_eq!(run["requested_by"]["kind"], "verification");
    assert_eq!(run["requested_by"]["verification_id"], verification_id);
    assert_eq!(run["state"], "succeeded");
    assert_eq!(
        run["state_started_empty"],
        Value::Null,
        "a trial run's state is its own, so it says nothing about the live state"
    );

    // The live state is exactly as it was, and each trial run's state went with its directory.
    assert_eq!(names(&live), ["checkpoint"]);
    assert_eq!(fs::read_to_string(live.join("checkpoint")).unwrap(), "42");
    assert!(
        !temp
            .support
            .join("runs")
            .join(run_id)
            .join("state")
            .exists()
    );

    // The listing reports the current pair failed; a verification of the passing case alone
    // passes, and a retry of the same request replays it.
    let listed = ok(local
        .call("example.list", json!({"command": "probe"}), None)
        .await);
    assert_eq!(listed["verification"][0]["status"], "failed");
    let again = ok(local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": ["known"], "expected_revision": null}),
            Some("verify-2"),
        )
        .await);
    let second = again["verification_id"].as_str().unwrap().to_owned();
    assert_eq!(settled(&mut local, &second).await["state"], "passed");
    let replayed = local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": ["known"], "expected_revision": null}),
            Some("verify-2"),
        )
        .await;
    assert_eq!(replayed.deduplicated, Some(true));
    assert_eq!(ok(replayed)["verification_id"], second.as_str());
    let listed = ok(local
        .call("example.list", json!({"command": "probe"}), None)
        .await);
    assert_eq!(listed["verification"][0]["status"], "passed");
    assert_eq!(
        listed["verification"][0]["verification_id"],
        second.as_str()
    );

    // Changing the examples makes the record historical: the current pair is unverified.
    ok(put(&mut local, "wrong", revision.clone(), &known, "put-again").await);
    let listed = ok(local
        .call("example.list", json!({"command": "probe"}), None)
        .await);
    assert_eq!(listed["verification"][0]["status"], "unverified");
    assert_eq!(listed["verification"][1]["examples_revision"], revision);

    // Refusals before anything is recorded: an unknown case, a stale expected revision.
    let unknown = local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": ["nope"], "expected_revision": null}),
            Some("verify-3"),
        )
        .await;
    assert_eq!(unknown.error.unwrap().details["resource"], "example");
    let stale = local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": "stale"}),
            Some("verify-4"),
        )
        .await;
    assert_eq!(stale.error.unwrap().code, "revision_conflict");

    let history = ok(local
        .call(
            "history.list",
            json!({"kinds": ["verification"], "command": null, "since": null, "until": null}),
            None,
        )
        .await);
    assert_eq!(history["items"].as_array().unwrap().len(), 2);
    running.stop().await;
}

/// Verification is never a way around approval: an unapproved command's verification is
/// rejected as a whole, each run recorded as refused at the admission gate.
#[tokio::test]
async fn an_unapproved_command_is_refused_like_any_run() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), false);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let example = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "exists", "path": ""}]
    });
    ok(put(&mut local, "known", Value::Null, &example, "put-1").await);
    let refused = local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-1"),
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "never_approved");
    let verification_id = error.details["verification_id"].as_str().unwrap();
    let run_id = error.details["run_id"].as_str().unwrap();
    let status = ok(local
        .call(
            "verify.status",
            json!({"verification_id": verification_id}),
            None,
        )
        .await);
    assert_eq!(status["state"], "rejected");
    assert_eq!(status["record"], Value::Null);
    // The status keeps the refusal the request answered, for a reader that did not see it.
    assert_eq!(
        serde_json::from_value::<overcoil_protocol::envelope::ProtocolError>(
            status["rejection"].clone()
        )
        .unwrap(),
        error
    );
    let run = local.wait_for_run(run_id).await;
    assert_eq!(run["state"], "rejected");
    assert!(!temp.support.join("runs").join(run_id).exists());
    running.stop().await;
}

/// A verification of a command under `confirm` asks the person for every run, in the app, and
/// a verifier is an ordinary approved command that receives copies of what it checks.
#[tokio::test]
async fn confirmations_and_verifiers_apply_to_every_run() {
    let temp = world(Policy::Confirm, None, true);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);

    let example = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "verifier": CHECKER_ID
    });
    ok(put(&mut local, "checked", Value::Null, &example, "put-1").await);
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-1"),
        )
        .await);
    assert_eq!(requested["runs"][0]["state"], "awaiting_confirmation");
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();
    let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    assert!(app.confirm_pending(&run_id).await.ok);
    local.wait_for_run(&run_id).await;

    // The verifier run is requested once the checked run ends, and it too waits for the person.
    let mut verifier_run = None;
    for _ in 0..200 {
        let pending = ok(app.call("run.pending", json!({}), None).await);
        if let Some(run) = pending["runs"].as_array().unwrap().first() {
            assert_eq!(run["command"]["id"], CHECKER_ID);
            verifier_run = Some(run["run_id"].as_str().unwrap().to_owned());
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let verifier_run = verifier_run.expect("the verifier's run waits for confirmation");
    assert!(app.confirm_pending(&verifier_run).await.ok);

    let status = settled(&mut local, &verification_id).await;
    assert_eq!(status["state"], "passed", "{status:?}");
    let verifier = &status["record"]["cases"][0]["repetitions"][0]["verifier"];
    assert_eq!(verifier["command_id"], CHECKER_ID);
    assert_eq!(verifier["run_id"], verifier_run.as_str());
    assert_eq!(verifier["state"], "succeeded");
    assert_eq!(verifier["status"], "complete");
    assert_eq!(verifier["passed"], true);
    // The copies went with the verifier's run directory.
    assert!(
        !temp
            .support
            .join("runs")
            .join(&verifier_run)
            .join("verify")
            .exists()
    );
    running.stop().await;
}

/// A verification a restart interrupted is settled before the runtime serves: its queued runs
/// were cancelled by recovery, so no repetition was evaluated and the record says incomplete.
#[tokio::test]
async fn a_restart_settles_an_interrupted_verification() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), true);
    let mut config = temp.config();
    config.limits = overcoil_runtime::gates::Limits {
        running: 0,
        queued: 64,
    };
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let example = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "exists", "path": ""}]
    });
    ok(put(&mut local, "known", Value::Null, &example, "put-1").await);
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-1"),
        )
        .await);
    assert_eq!(requested["runs"][0]["state"], "queued");
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();
    drop(local);
    running.stop().await;

    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let status = ok(local
        .call(
            "verify.status",
            json!({"verification_id": verification_id}),
            None,
        )
        .await);
    assert_eq!(status["state"], "incomplete");
    let repetition = &status["record"]["cases"][0]["repetitions"][0];
    assert_eq!(repetition["state"], "cancelled");
    assert_eq!(repetition["passed"], Value::Null);
    assert_eq!(repetition["assertions"], json!([]));
    running.stop().await;
}

#[tokio::test]
async fn an_admission_records_its_examples_and_overrides_only_a_failure() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), true);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = ok(app
        .call("command.show", json!({"command": PROBE_ID}), None)
        .await);
    let admission = |command_id: &str, shown: &Map<String, Value>, overridden: bool| {
        json!({
            "decision": {
                "command_id": command_id,
                "executable_digest": shown["executable_digest"],
                "schema_digest": shown["schema_digest"],
                "policy": "confirm",
                "scope": null,
                "target": null,
                "profiles": [],
                "secret_grants": [],
                "examples_override": overridden,
            },
            "presence": null
        })
    };
    let records = || temp.open_store().records().unwrap();
    let last_examples = || {
        let record = records().pop().unwrap();
        serde_json::to_value(&record.payload).unwrap()["examples"].clone()
    };
    let refused_override = |response: overcoil_protocol::envelope::Response| {
        let error = response.error.unwrap();
        assert_eq!(
            (error.code.as_str(), error.field.as_deref()),
            ("invalid_params", Some("/params/decision/examples_override"))
        );
    };

    let known = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/findings/lines", "value": 1}]
    });
    let wrong = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/findings/lines", "value": 5}]
    });
    let first = ok(put(&mut local, "known", Value::Null, &known, "put-k").await);
    let failing = ok(put(
        &mut local,
        "wrong",
        first["examples_revision"].clone(),
        &wrong,
        "put-w",
    )
    .await)["examples_revision"]
        .clone();
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-failing"),
        )
        .await);
    let failed_id = requested["verification_id"].clone();
    assert_eq!(
        settled(&mut local, failed_id.as_str().unwrap()).await["state"],
        "failed"
    );

    // With the last case removed the revision has no verification, so there is nothing to
    // override; a passing verification of it leaves nothing to override either.
    let passing = ok(local
        .call(
            "example.remove",
            json!({"command": "probe", "case": "wrong", "expected_examples_revision": failing}),
            Some("remove-w"),
        )
        .await)["examples_revision"]
        .clone();
    refused_override(app.admit(admission(PROBE_ID, &shown, true)).await);
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-passing"),
        )
        .await);
    let passed_id = requested["verification_id"].clone();
    assert_eq!(
        settled(&mut local, passed_id.as_str().unwrap()).await["state"],
        "passed"
    );
    refused_override(app.admit(admission(PROBE_ID, &shown, true)).await);
    let admitted = ok(app.admit(admission(PROBE_ID, &shown, false)).await);
    assert_eq!(admitted["generation"], 2);
    assert_eq!(
        last_examples(),
        json!({"examples_revision": passing, "status": "passed", "verification_id": passed_id, "override": false})
    );

    // Saving the failing case again brings back the revision whose verification failed: the
    // admission and its challenge are refused until the person overrides it.
    let again = ok(put(&mut local, "wrong", passing.clone(), &wrong, "put-w-2").await);
    assert_eq!(again["examples_revision"], failing);
    let before = records().len();
    for op in ["decision.admit", "decision.challenge"] {
        let mut params = admission(PROBE_ID, &shown, false);
        if op == "decision.challenge" {
            params = json!({"decision": params["decision"]});
        }
        let error = app.call(op, params, None).await.error.unwrap();
        assert_eq!(error.code, "examples_failing", "{op}");
        assert_eq!(
            Value::Object(error.details),
            json!({"examples_revision": failing, "verification_id": failed_id})
        );
    }
    assert_eq!(records().len(), before, "a refusal appends nothing");
    let admitted = ok(app.admit(admission(PROBE_ID, &shown, true)).await);
    assert_eq!(admitted["generation"], 3);
    assert_eq!(
        last_examples(),
        json!({"examples_revision": failing, "status": "failed", "verification_id": failed_id, "override": true})
    );

    // A command without saved examples records none, and has nothing to override.
    let checker = ok(app
        .call("command.show", json!({"command": CHECKER_ID}), None)
        .await);
    refused_override(app.admit(admission(CHECKER_ID, &checker, true)).await);
    ok(app.admit(admission(CHECKER_ID, &checker, false)).await);
    let record = records().pop().unwrap();
    let payload = serde_json::to_value(&record.payload).unwrap();
    assert!(payload.get("examples").is_none(), "{payload}");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2, approving with failing examples requires a recorded override while
/// `approval.failing_examples_need_override` is true: the line asking for false waits on a page
/// and changes nothing, and once the person approves it with presence an approval without an
/// override passes and records the failure it was decided against.
#[tokio::test]
async fn the_approval_settings_can_let_an_approval_pass_over_failing_examples() {
    use crate::settings_safety::helpers as settings;
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), true);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let mut app = settings::connect_app(&running).await;
    settings::started(&temp, &mut app).await;
    let shown = ok(app
        .call("command.show", json!({"command": PROBE_ID}), None)
        .await);
    let decision = json!({
        "decision": {
            "command_id": PROBE_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": [],
            "secret_grants": [],
            "examples_override": false,
        },
        "presence": null
    });
    let wrong = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/findings/lines", "value": 5}]
    });
    let revision =
        ok(put(&mut local, "wrong", Value::Null, &wrong, "put-w").await)["examples_revision"]
            .clone();
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-failing"),
        )
        .await);
    let failed_id = requested["verification_id"].clone();
    assert_eq!(
        settled(&mut local, failed_id.as_str().unwrap()).await["state"],
        "failed"
    );
    let refused = app.admit(decision.clone()).await;
    assert_eq!(refused.error.unwrap().code, "examples_failing");

    let pages = settings::save(
        &temp,
        &mut app,
        "approval:\n  failing_examples_need_override: false\n",
    )
    .await;
    assert_eq!(pages.len(), 1, "{pages:?}");
    let refused = app.admit(decision.clone()).await;
    assert_eq!(
        refused.error.unwrap().code,
        "examples_failing",
        "the line alone changes nothing"
    );
    let approved = settings::approve(&mut app, &pages[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    ok(app.admit(decision).await);
    let record = temp.open_store().records().unwrap().pop().unwrap();
    assert_eq!(
        serde_json::to_value(&record.payload).unwrap()["examples"],
        json!({"examples_revision": revision, "status": "failed", "verification_id": failed_id, "override": false})
    );
    running.stop().await;
}

/// The person verifies a proposed revision in the app (`spec/policy/decisions.md`,
/// `decision.verify_proposal`): each case run rests on that decision under the proposal basis,
/// waits for the person's confirmation, and names no admission, while every other route to the
/// same content is still refused `not_approved`. The record counts for the proposed digest, so
/// approving it records what it found.
#[tokio::test]
async fn the_person_verifies_a_proposal_run_by_run_and_nothing_else_reaches_it() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), false);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let known = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/findings/lines", "value": 1}]
    });
    ok(put(&mut local, "known", Value::Null, &known, "put-k").await);
    let shown = ok(app
        .call("command.show", json!({"command": PROBE_ID}), None)
        .await);
    let proposal =
        |digest: &Value| json!({"command_id": PROBE_ID, "executable_digest": digest, "cases": []});

    // Only the approval endpoint serves it, and only for the content the person saw.
    let refused = local
        .call(
            "decision.verify_proposal",
            proposal(&shown["executable_digest"]),
            None,
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    let stale = app
        .call(
            "decision.verify_proposal",
            proposal(&json!("0".repeat(64))),
            None,
        )
        .await;
    let error = stale.error.unwrap();
    assert_eq!(
        (error.code.as_str(), error.field.as_deref()),
        ("revision_conflict", Some("/params/executable_digest"))
    );

    let requested = ok(app
        .call(
            "decision.verify_proposal",
            proposal(&shown["executable_digest"]),
            None,
        )
        .await);
    let verification_id = requested["verification_id"].as_str().unwrap().to_owned();
    let run_id = requested["runs"][0]["run_id"].as_str().unwrap().to_owned();
    assert_eq!(requested["runs"][0]["state"], "awaiting_confirmation");

    // Every other route to the same content still meets the admission gate.
    let agent = local
        .call(
            "verify.request",
            json!({"command": "probe", "cases": [], "expected_revision": null}),
            Some("verify-agent"),
        )
        .await;
    assert_eq!(agent.error.unwrap().details["reason"], "never_approved");
    let log = temp.root.join("one.log");
    fs::write(&log, "one line\n").unwrap();
    let run = local
        .call(
            "run.request",
            json!({"command": "probe", "inputs": {"log_file": log}, "expected_schema_digest": null}),
            Some("run-agent"),
        )
        .await;
    assert_eq!(run.error.unwrap().code, "not_approved");

    // The person is asked for the run, under the proposal basis's policy.
    let pending = ok(app.call("run.pending", json!({}), None).await);
    let waiting = pending["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run_id"] == run_id.as_str())
        .unwrap()
        .clone();
    assert_eq!(waiting["policy"], "confirm");
    assert!(app.confirm_pending(&run_id).await.ok);
    let status = settled(&mut local, &verification_id).await;
    assert_eq!(status["state"], "passed");

    let basis: String = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
        .unwrap()
        .query_row(
            "SELECT basis_json FROM dispatch_records WHERE run_id = ?1",
            [&run_id],
            |row| row.get(0),
        )
        .unwrap();
    let basis: Value = serde_json::from_str(&basis).unwrap();
    assert_eq!(basis["admission"], Value::Null, "{basis}");
    // The run record says it rested on no admission, and that the person confirmed it.
    let record = ok(app
        .call("run.status", json!({"run_id": run_id}), None)
        .await)["run"]
        .clone();
    assert_eq!(record["admission"], Value::Null);
    assert_eq!(record["scope_kind"], Value::Null);
    assert_eq!(record["confirmation"]["state"], "used");
    assert!(record["confirmation"]["answered_at"].is_string());

    let listed = ok(local
        .call("example.list", json!({"command": "probe"}), None)
        .await);
    assert_eq!(
        listed["verification"][0],
        json!({
            "executable_digest": shown["executable_digest"],
            "examples_revision": listed["examples_revision"],
            "status": "passed",
            "verification_id": verification_id,
        })
    );
    let admitted = ok(app
        .admit(json!({"decision": {
            "command_id": PROBE_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": [],
            "secret_grants": [],
        }}))
        .await);
    assert_eq!(admitted["generation"], 1);
    let record = temp.open_store().records().unwrap().pop().unwrap();
    let payload = serde_json::to_value(&record.payload).unwrap();
    assert_eq!(payload["examples"]["status"], "passed");
    assert_eq!(
        payload["examples"]["verification_id"],
        verification_id.as_str()
    );
    running.stop().await;
}

/// The proposal basis grants no secret slot: a proposed revision that names one is refused
/// whole, with nothing to confirm.
#[tokio::test]
async fn a_proposal_that_names_a_secret_is_not_verified_before_approval() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), false);
    let bytes = String::from_utf8(probe())
        .unwrap()
        .replace(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nenv:\n  SERVICE_TOKEN:\n    secret: fake_service_token\n",
        )
        .into_bytes();
    temp.write_command("probe", &bytes);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let known = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "exists", "path": ""}]
    });
    ok(put(&mut local, "known", Value::Null, &known, "put-k").await);
    let shown = ok(app
        .call("command.show", json!({"command": PROBE_ID}), None)
        .await);
    let refused = app
        .call(
            "decision.verify_proposal",
            json!({"command_id": PROBE_ID, "executable_digest": shown["executable_digest"], "cases": []}),
            None,
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "secret_not_granted");
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: once the runtime drains, `decision.verify_proposal`
/// answers `shutting_down` as `verify.request` does, and records no verification and no run.
#[tokio::test]
async fn a_drained_runtime_verifies_no_proposal() {
    let temp = world(Policy::AllowScoped, Some(Scope::AnyValid), false);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let known = json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/app.log"},
        "expect": [{"check": "equals", "path": "/findings/lines", "value": 1}]
    });
    ok(put(&mut local, "known", Value::Null, &known, "put-k").await);
    let shown = ok(app
        .call("command.show", json!({"command": PROBE_ID}), None)
        .await);

    ok(app.call("decision.drain", json!({}), None).await);
    let refused = app
        .call(
            "decision.verify_proposal",
            json!({
                "command_id": PROBE_ID,
                "executable_digest": shown["executable_digest"],
                "cases": []
            }),
            None,
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "shutting_down");
    let db = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
    let count = |table: &str| -> i64 {
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!((count("verifications"), count("runs")), (0, 0));
    running.stop().await;
}

#[tokio::test]
async fn a_result_file_the_run_never_wrote_is_named_in_the_repetition() {
    const SILENT_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b6003";
    let silent = format!(
        "---\novercoil: 1\nid: \"{SILENT_ID}\"\nname: silent\ntitle: Silent\nrisk: confirm\n\
         cwd: /tmp\ntimeout_seconds: 10\n---\n\n# Silent\n\nWrites no result file.\n\n## Run\n\n\
         ```argv\n[\"/usr/bin/true\"]\n```\n"
    )
    .into_bytes();
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("silent", &silent);
        temp.admit(
            &mut store,
            "silent.md",
            &silent,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let example = json!({
        "overcoil_example": 1,
        "params": {},
        "expect": [{"check": "equals", "path": "/status", "value": "complete"}]
    });
    ok(local
        .call(
            "example.put",
            json!({
                "command": "silent",
                "case": "quiet",
                "expected_examples_revision": null,
                "files": [file("example.json", &example.to_string())]
            }),
            Some("put-quiet"),
        )
        .await);
    let requested = ok(local
        .call(
            "verify.request",
            json!({"command": "silent", "cases": [], "expected_revision": null}),
            Some("verify-quiet"),
        )
        .await);
    let id = requested["verification_id"].as_str().unwrap().to_owned();
    let status = settled(&mut local, &id).await;
    assert_eq!(status["state"], "failed");
    let repetition = &status["record"]["cases"][0]["repetitions"][0];
    assert_eq!(repetition["assertions"][0]["reason"], "document_unreadable");
    let diagnostics = repetition["diagnostics"].as_array().unwrap();
    let missing = diagnostics
        .iter()
        .find(|d| d["code"] == "result_missing")
        .unwrap_or_else(|| panic!("{repetition}"));
    assert_eq!(missing["severity"], "error");
    assert!(
        missing["message"].as_str().unwrap().contains("OC_RESULT"),
        "{missing}"
    );
}
