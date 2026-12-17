//! A run's result file over the real sockets (`spec/results/result-file.md`,
//! `spec/protocol/operations.md`): the runtime reads it once after the process ends, redacts it
//! of the run's known values, stores it with its diagnostics in the finish transaction, trims
//! the run directory to its artifacts, and serves `result.get` with the process outcome and the
//! task outcome side by side. `run.status` and `run.ended` carry the routine's status too, and a
//! result retention removed answers `payload_expired`.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const TOKEN: &str = "fake-token-7c2e";

    /// A command running `/bin/sh -c <script>` with the `token` input as `$1`, allowed for any
    /// valid inputs so it starts without a confirmation.
    pub fn shell(suffix: &str, name: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            script,
            "sh",
            {"param": "token"}
        ]))
        .unwrap();
        format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}\"\nname: {name}\n\
             title: {name}\nrisk: confirm\ncwd: /tmp\ntimeout_seconds: 10\nparams:\n  - name: token\n    \
             type: text\n    sensitive: true\n---\n\n# {name}\n\n\
             Writes a result.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// Writes and admits each command, allowing any valid inputs.
    pub fn world(commands: &[(&str, Vec<u8>)]) -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes) in commands {
            temp.write_command(name, bytes);
            temp.admit(
                &mut store,
                &format!("{name}.md"),
                bytes,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
        temp
    }

    pub fn ok(response: overcoil_protocol::envelope::Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// Requests a run with the token and waits for it to end; returns its ID.
    pub async fn finished(client: &mut Client, command: &str, id: &str) -> String {
        let requested = ok(client
            .call(
                "run.request",
                json!({"command": command, "inputs": {"token": TOKEN}, "expected_schema_digest": null}),
                Some(id),
            )
            .await);
        let run_id = requested["run_id"].as_str().unwrap().to_owned();
        client.wait_for_run(&run_id).await;
        run_id
    }

    pub async fn result(client: &mut Client, run_id: &str) -> Map<String, Value> {
        ok(client
            .call("result.get", json!({"run_id": run_id}), None)
            .await)
    }

    pub fn codes(result: &Map<String, Value>) -> Vec<(String, String, Value)> {
        result["result_diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                assert!(
                    d["message"].as_str().is_some_and(|m| !m.is_empty()),
                    "every diagnostic has a message: {d}"
                );
                assert_eq!(d["spans"], json!([]));
                (
                    d["code"].as_str().unwrap().to_owned(),
                    d["severity"].as_str().unwrap().to_owned(),
                    d["field"].clone(),
                )
            })
            .collect()
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: the process outcome and the task outcome stay apart. A process that
/// succeeded with a task the routine calls incomplete, and a process that failed with a task the
/// routine calls complete, are each reported as exactly that, and the result is redacted.
#[tokio::test]
async fn both_outcomes_are_served_side_by_side_and_never_merged() {
    let temp = world(&[
        (
            "partial",
            shell(
                "5001",
                "partial",
                r#"mkdir -p "$OC_ARTIFACT_DIR" && printf r > "$OC_ARTIFACT_DIR/report.md" && printf '{"overcoil_result":1,"status":"incomplete","summary":"used %s","deliverables":[{"path":"report.md","label":"Report"},{"path":"gone.md"}],"checks":[{"name":"source fetched","ok":false,"evidence":"%s"}],"extra":true}' "$1" "$1" > "$OC_RESULT""#,
            ),
        ),
        (
            "stubborn",
            shell(
                "5002",
                "stubborn",
                r#"printf '{"overcoil_result":1,"status":"complete"}' > "$OC_RESULT"; exit 3"#,
            ),
        ),
    ]);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let run = finished(&mut local, "partial", "r-1").await;
    let got = result(&mut local, &run).await;
    assert_eq!(got["state"], "succeeded");
    assert_eq!(got["process_outcome"]["exit_code"], 0);
    assert_eq!(
        got["task_outcome"],
        json!({"status": "incomplete", "result_file": "valid"})
    );
    assert_eq!(got["result"]["summary"], "used [redacted]");
    assert_eq!(got["result"]["checks"][0]["evidence"], "[redacted]");
    assert_eq!(
        codes(&got),
        [
            (
                "result_field_unknown".to_owned(),
                "warning".to_owned(),
                json!("/extra")
            ),
            (
                "deliverable_unresolved".to_owned(),
                "warning".to_owned(),
                json!("/deliverables/1/path")
            ),
        ]
    );
    let text = serde_json::to_string(&got).unwrap();
    assert!(
        !text.contains("7c2e"),
        "the token reached result.get: {text}"
    );

    // run.status carries the same task outcome, beside its own process outcome.
    let status = ok(local.call("run.status", json!({"run_id": run}), None).await);
    assert_eq!(status["run"]["task_outcome"], got["task_outcome"]);
    // So does run.ended, for a watch opened on the ended run.
    ok(local
        .call(
            "run.watch",
            json!({"run_id": run, "include_output": false}),
            None,
        )
        .await);
    let mut ended = None;
    loop {
        let event = local.next_object().await.expect("an event");
        match event["event"].as_str() {
            Some("run.ended") => ended = Some(event),
            Some("subscription.ended") => break,
            _ => {}
        }
    }
    let ended = ended.expect("a run.ended event");
    assert_eq!(ended["data"]["task_outcome"], got["task_outcome"]);
    assert_eq!(ended["data"]["process_outcome"], got["process_outcome"]);

    // The run directory keeps only its artifacts: the unredacted file is gone.
    let run_dir = temp.support.join("runs").join(&run);
    let left: Vec<String> = fs::read_dir(&run_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["artifacts"]);

    let run = finished(&mut local, "stubborn", "r-2").await;
    let got = result(&mut local, &run).await;
    assert_eq!(got["state"], "failed");
    assert_eq!(got["process_outcome"]["exit_code"], 3);
    assert_eq!(
        got["task_outcome"],
        json!({"status": "complete", "result_file": "valid"})
    );

    running.stop().await;
}

/// An invalid file has no result and says why; a missing one is normal unless the command has
/// saved examples; a command that never wrote one has no status.
#[tokio::test]
async fn invalid_and_missing_files_report_diagnostics_and_no_status() {
    let temp = world(&[
        (
            "broken",
            shell(
                "5003",
                "broken",
                r#"printf '{"overcoil_result":1,"status":' > "$OC_RESULT""#,
            ),
        ),
        ("silent", shell("5004", "silent", "true")),
        ("examined", shell("5005", "examined", "true")),
    ]);
    let case = temp.root.join("examined.examples").join("known-case");
    fs::create_dir_all(&case).unwrap();
    fs::write(
        case.join("example.json"),
        br#"{"overcoil_example":1,"expect":[]}"#,
    )
    .unwrap();
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let run = finished(&mut local, "broken", "i-1").await;
    let got = result(&mut local, &run).await;
    assert_eq!(got["state"], "succeeded");
    assert_eq!(
        got["task_outcome"],
        json!({"status": null, "result_file": "invalid"})
    );
    assert_eq!(got["result"], Value::Null);
    assert_eq!(
        codes(&got),
        [(
            "result_json_invalid".to_owned(),
            "error".to_owned(),
            Value::Null
        )]
    );

    let run = finished(&mut local, "silent", "i-2").await;
    let got = result(&mut local, &run).await;
    assert_eq!(
        got["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert!(codes(&got).is_empty());

    let run = finished(&mut local, "examined", "i-3").await;
    let got = result(&mut local, &run).await;
    assert_eq!(
        got["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert_eq!(
        codes(&got),
        [("result_missing".to_owned(), "error".to_owned(), Value::Null)]
    );

    running.stop().await;
}

/// A command of format version 1 declares no outputs, so a version 3 file it writes is read
/// under version 3: `result.get` and the stored row hold `outputs` null, and outputs it wrote
/// are dropped with `outputs_undeclared`, a warning that changes no outcome.
#[tokio::test]
async fn a_version_3_file_keeps_no_outputs_its_command_does_not_declare() {
    let temp = world(&[
        (
            "counted",
            shell(
                "5009",
                "counted",
                r#"printf '{"overcoil_result":3,"status":"complete","summary":"counted","outputs":{"count":3,"note":"%s"}}' "$1" > "$OC_RESULT""#,
            ),
        ),
        (
            "plain",
            shell(
                "5010",
                "plain",
                r#"printf '{"overcoil_result":3,"status":"incomplete"}' > "$OC_RESULT""#,
            ),
        ),
    ]);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let counted = finished(&mut local, "counted", "v-1").await;
    let got = result(&mut local, &counted).await;
    assert_eq!(
        got["task_outcome"],
        json!({"status": "complete", "result_file": "valid"})
    );
    assert_eq!(
        got["result"],
        json!({
            "overcoil_result": 3,
            "status": "complete",
            "summary": "counted",
            "deliverables": [],
            "checks": [],
            "findings": null,
            "links": [],
            "outputs": null
        })
    );
    assert_eq!(
        codes(&got),
        [(
            "outputs_undeclared".to_owned(),
            "warning".to_owned(),
            json!("/outputs")
        )]
    );
    let text = serde_json::to_string(&got).unwrap();
    assert!(
        !text.contains("7c2e"),
        "the token reached result.get: {text}"
    );
    let counted_result = got["result"].clone();

    let plain = finished(&mut local, "plain", "v-2").await;
    let got = result(&mut local, &plain).await;
    assert_eq!(
        got["task_outcome"],
        json!({"status": "incomplete", "result_file": "valid"})
    );
    assert_eq!(got["result"]["overcoil_result"], 3);
    assert_eq!(got["result"]["outputs"], Value::Null);
    assert!(codes(&got).is_empty());
    running.stop().await;

    // The run_results row holds the same normalized version 3 result and the warning.
    let store = temp.open_store();
    let stored = store
        .run_result(&counted)
        .unwrap()
        .expect("a stored result");
    let stored_json = stored.result_json.expect("a kept result");
    assert!(!stored_json.contains("7c2e"));
    let stored_result: Value = serde_json::from_str(&stored_json).unwrap();
    assert_eq!(stored_result, counted_result);
    let stored_diagnostics: Value = serde_json::from_str(&stored.diagnostics_json).unwrap();
    let stored_codes: Vec<(&str, &str, &Value)> = stored_diagnostics
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["code"].as_str().unwrap(),
                d["severity"].as_str().unwrap(),
                &d["field"],
            )
        })
        .collect();
    assert_eq!(
        stored_codes,
        [("outputs_undeclared", "warning", &json!("/outputs"))]
    );
}

/// A run nobody may observe, or none at all, is not found; a run that never started has neither
/// outcome.
#[tokio::test]
async fn result_get_answers_only_for_runs_the_caller_observes() {
    let temp = world(&[
        ("silent", shell("5006", "silent", "true")),
        ("gone", shell("5007", "gone", "true")),
    ]);
    // The catalogue records the file at one start and finds it missing at the next.
    support::start_runtime(&temp).await.stop().await;
    fs::remove_file(temp.root.join("gone.md")).unwrap();
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let unknown = local
        .call(
            "result.get",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7kz"}),
            None,
        )
        .await;
    assert_eq!(unknown.error.unwrap().code, "run_not_found");

    // A request for a command whose file is gone is recorded as a rejected run, which started
    // no process and so has neither outcome.
    let refused = local
        .call(
            "run.request",
            json!({"command": "gone", "inputs": {}, "expected_schema_digest": null}),
            Some("g-1"),
        )
        .await;
    let error = refused.error.expect("a refused request");
    assert_eq!(error.code, "command_unavailable");
    let run_id = error.details["run_id"].as_str().expect("a recorded run");
    local.wait_for_run(run_id).await;
    let got = result(&mut local, run_id).await;
    assert_eq!(got["state"], "rejected");
    assert_eq!(got["process_outcome"], Value::Null);
    assert_eq!(got["task_outcome"], Value::Null);
    assert_eq!(got["result"], Value::Null);
    assert!(codes(&got).is_empty());

    // The app observes every run on the approval endpoint.
    let run = finished(&mut local, "silent", "g-2").await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let got = result(&mut app, &run).await;
    assert_eq!(got["run_id"], json!(run));

    running.stop().await;
}

/// Once retention has removed a run's result, `result.get` answers `payload_expired` naming the
/// result, while `run.status` keeps the task outcome, which is metadata.
#[tokio::test]
async fn a_removed_result_is_payload_expired_and_the_outcomes_stay() {
    let temp = world(&[(
        "partial",
        shell(
            "5008",
            "partial",
            r#"printf '{"overcoil_result":1,"status":"incomplete"}' > "$OC_RESULT""#,
        ),
    )]);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let run = finished(&mut local, "partial", "e-1").await;
    running.stop().await;

    // What the retention job writes, done the way another program would with the runtime
    // stopped.
    let db = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
    let changed = db
        .execute(
            "UPDATE run_results SET result_json = NULL, result_expired_at = 1 WHERE run_id = ?1",
            [&run],
        )
        .unwrap();
    assert_eq!(changed, 1);
    drop(db);

    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let expired = local.call("result.get", json!({"run_id": run}), None).await;
    let error = expired.error.expect("an expired result");
    assert_eq!(error.code, "payload_expired");
    assert_eq!(error.details["payload"], "result");
    let status = ok(local.call("run.status", json!({"run_id": run}), None).await);
    assert_eq!(
        status["run"]["task_outcome"],
        json!({"status": "incomplete", "result_file": "valid"})
    );
    running.stop().await;
}

/// A run's command carries the title its file declared when the run was requested: the same
/// title while the file is in the catalogue, and still that title once the file has left it,
/// when the catalogue holds none, so a client names the run by the title it ran under.
#[tokio::test]
async fn a_run_keeps_its_title_after_its_command_is_removed() {
    let bytes = String::from_utf8(shell("5010", "titled", "true"))
        .unwrap()
        .replace("title: titled\n", "title: A titled command\n")
        .into_bytes();
    let temp = world(&[("titled", bytes)]);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let requested = ok(local
        .call(
            "run.request",
            json!({"command": "titled", "inputs": {"token": TOKEN}, "expected_schema_digest": null}),
            Some("t-1"),
        )
        .await);
    assert_eq!(requested["command"]["title"], "A titled command");
    let run = requested["run_id"].as_str().unwrap().to_owned();
    local.wait_for_run(&run).await;
    let status = ok(local.call("run.status", json!({"run_id": run}), None).await);
    assert_eq!(status["run"]["command"]["name"], "titled");
    assert_eq!(status["run"]["command"]["title"], "A titled command");
    running.stop().await;

    fs::remove_file(temp.root.join("titled.md")).unwrap();
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let listed = ok(local
        .call("command.list", json!({"query": "titled"}), None)
        .await);
    assert!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["catalogue_state"] != "valid"),
        "the file has left the catalogue: {listed:?}"
    );
    let status = ok(local.call("run.status", json!({"run_id": run}), None).await);
    assert_eq!(
        status["run"]["command"],
        json!({
            "id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b5010",
            "root": status["run"]["command"]["root"],
            "name": "titled",
            "title": "A titled command",
        })
    );
    running.stop().await;
}
