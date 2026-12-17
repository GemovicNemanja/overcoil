//! The person's decisions about what Overcoil keeps, over the real sockets
//! (`spec/policy/decisions.md`, Retention and Artifacts and routine state): `decision.retention`
//! appends a signed `retention_settings` record with its scope's row and sweeps at once;
//! `decision.artifact` deletes or protects an artifact; `decision.state_reset` empties a
//! command's routine state with one backup; the command object reports the state's measurement
//! and a run whether it started from empty state. None is served on the protocol endpoint;
//! `retention.show`, which reads the limits back, is served on both.
//! Every directory touched is one this test created, and a folder outside is checked intact.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::Running;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{Payload, Policy};
use serde_json::{Map, Value, json};
use support::{Client, Temp, outlasting};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const KEEPER: &str = "7e6d5c4b-3a2f-4b1c-8d9e-0f1a2b3c4d01";
    pub const HELD: &str = "7e6d5c4b-3a2f-4b1c-8d9e-0f1a2b3c4d02";
    pub const UNKNOWN: &str = "7e6d5c4b-3a2f-4b1c-8d9e-0f1a2b3c4d99";

    fn command(id: &str, name: &str, script: &str, outside: &Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            script,
            "sh",
            outside.to_string_lossy()
        ]))
        .unwrap();
        format!(
            "---\novercoil: 1\nid: \"{id}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 10\n---\n\n# {name}\n\nKeeps state.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// The file that lets a run of `held` end.
    fn release_file(temp: &Temp) -> PathBuf {
        temp.support.parent().unwrap().join("release")
    }

    /// Lets every run of `held` end.
    pub fn release(temp: &Temp) {
        fs::write(release_file(temp), b"").unwrap();
    }

    /// `keeper` echoes, appends a line to its state, links its state to a folder outside, and
    /// leaves two artifacts; `held` waits until the test calls [`release`], [`outlasting`] any
    /// test.
    pub fn world() -> (Temp, PathBuf) {
        let temp = Temp::new();
        let outside = temp.support.parent().unwrap().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), vec![b'm'; 4096]).unwrap();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let keeper = command(
            KEEPER,
            "keeper",
            r#"echo hi; echo seen >> "$OC_STATE_DIR/seen"; [ -e "$OC_STATE_DIR/outside" ] || ln -s "$1" "$OC_STATE_DIR/outside"; printf 'a' > "$OC_ARTIFACT_DIR/a.txt"; printf 'b' > "$OC_ARTIFACT_DIR/b.txt""#,
            &outside,
        );
        let held = outlasting(command(
            HELD,
            "held",
            &format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                release_file(&temp).display()
            ),
            &outside,
        ));
        for (name, bytes) in [("keeper", keeper), ("held", held)] {
            temp.write_command(name, &bytes);
            temp.admit(
                &mut store,
                &format!("{name}.md"),
                &bytes,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
        (temp, outside)
    }

    pub fn outside_intact(outside: &Path) {
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap().len(), 4096);
    }

    pub async fn app_client(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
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

    pub fn refusal(response: &Response) -> (String, Option<String>, Value) {
        let error = response.error.as_ref().expect("an error response");
        (
            error.code.clone(),
            error.field.clone(),
            serde_json::to_value(&error.details).unwrap(),
        )
    }

    pub async fn finished(client: &mut Client, command: &str, id: &str) -> String {
        let requested = ok(client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(id),
            )
            .await);
        let run_id = requested["run_id"].as_str().unwrap().to_owned();
        client.wait_for_run(&run_id).await;
        run_id
    }

    pub fn records(temp: &Temp) -> Vec<Payload> {
        temp.open_store()
            .records()
            .unwrap()
            .into_iter()
            .map(|record| record.payload)
            .collect()
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    pub fn retention(command_id: Option<&str>) -> Value {
        json!({
            "command_id": command_id,
            "artifact_budget_bytes": null,
            "artifact_max_age_ms": null,
            "metadata_only": false,
            "run_max_age_ms": null,
            "run_max_count": null,
            "run_max_output_bytes": null,
        })
    }
}

use helpers::*;

/// A retention decision is refused outside the ranges and scopes, appends its record with the
/// scope's row, and sweeps at once; a command's metadata only applies to its next run.
#[tokio::test]
async fn retention_decisions_only_reduce_and_take_effect_at_once() {
    let (temp, outside) = world();
    let running = support::start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let first = finished(&mut cli, "keeper", "k-1").await;
    let second = finished(&mut cli, "keeper", "k-2").await;
    let before = records(&temp).len();

    // `retention.show` reads the defaults, and a command without its own values reads nulls.
    let shown = ok(cli.call("retention.show", json!({}), None).await);
    let mut defaults = retention(None);
    for (key, value) in [
        ("artifact_budget_bytes", 1_073_741_824_u64),
        ("artifact_max_age_ms", 2_592_000_000),
        ("run_max_age_ms", 2_592_000_000),
        ("run_max_count", 100_000),
        ("run_max_output_bytes", 1_073_741_824),
    ] {
        defaults[key] = json!(value);
    }
    assert_eq!(
        Value::Object(shown),
        json!({"global": defaults, "command": null})
    );
    let shown = ok(cli
        .call("retention.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(shown["command"], retention(Some(KEEPER)));
    let answer = cli
        .call("retention.show", json!({"command": UNKNOWN}), None)
        .await;
    assert_eq!(refusal(&answer).0, "command_not_found");

    let mut refused = Vec::new();
    for (change, field) in [
        (
            json!({"run_max_count": 100_001}),
            "/params/decision/run_max_count",
        ),
        (
            json!({"run_max_age_ms": 0}),
            "/params/decision/run_max_age_ms",
        ),
        (
            json!({"metadata_only": true}),
            "/params/decision/metadata_only",
        ),
    ] {
        let mut params = retention(None);
        for (key, value) in change.as_object().unwrap() {
            params[key] = value.clone();
        }
        let answer = app
            .call(
                "decision.retention",
                json!({"decision": params, "presence": null}),
                None,
            )
            .await;
        refused.push(refusal(&answer));
        assert_eq!(refusal(&answer).1.as_deref(), Some(field));
    }
    assert!(
        refused.iter().all(|r| r.0 == "invalid_params"),
        "{refused:?}"
    );
    let mut budget = retention(Some(KEEPER));
    budget["artifact_budget_bytes"] = json!(10);
    let answer = app.retain(budget).await;
    assert_eq!(
        refusal(&answer).1.as_deref(),
        Some("/params/retention/artifact_budget_bytes"),
        "the challenge checks the decision as the decision does"
    );
    let answer = app.retain(retention(Some(UNKNOWN))).await;
    let (code, field, _) = refusal(&answer);
    assert_eq!(
        (code.as_str(), field.as_deref()),
        ("command_not_found", Some("/params/retention/command_id"))
    );
    // Changing how long history is kept takes Touch ID: without an assertion it is refused.
    let mut global = retention(None);
    global["run_max_count"] = json!(1);
    let answer = app
        .call(
            "decision.retention",
            json!({"decision": global, "presence": null}),
            None,
        )
        .await;
    assert_eq!(refusal(&answer).0, "presence_required");
    let answer = cli.call("decision.retention", retention(None), None).await;
    assert_eq!(refusal(&answer).0, "approval_channel_required");
    assert_eq!(records(&temp).len(), before, "no refusal appends");

    // Globally, one run's payloads: the older run loses its output at once.
    let decided = ok(app.retain(global.clone()).await);
    assert_eq!(decided["settings"], global);
    assert_eq!(decided["seq"], json!(before as u64 + 1));
    let Some(Payload::RetentionSettings(record)) = records(&temp).last().cloned() else {
        panic!("a retention_settings record was appended");
    };
    assert_eq!(record.run_max_count, Some(1));
    let shown = ok(cli.call("retention.show", json!({}), None).await);
    assert_eq!(
        shown["global"]["run_max_count"], 1,
        "the record is the limit"
    );
    let output = cli.call("run.output", json!({"run_id": first}), None).await;
    assert_eq!(refusal(&output).0, "payload_expired");
    assert!(
        cli.call("run.output", json!({"run_id": second}), None)
            .await
            .ok
    );

    // For one command, metadata only: its next run keeps nothing, as its record says.
    let mut quiet = retention(Some(KEEPER));
    quiet["metadata_only"] = json!(true);
    ok(app.retain(quiet).await);
    let shown = ok(cli
        .call("retention.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(shown["command"]["metadata_only"], true);
    let third = finished(&mut cli, "keeper", "k-3").await;
    let output = cli.call("run.output", json!({"run_id": third}), None).await;
    assert_eq!(refusal(&output).2, json!({"payload": "output"}));

    // Both endpoints read what the decisions set: the global value in force and the command's
    // own, which leaves the rest null.
    let mut expected = retention(Some(KEEPER));
    expected["metadata_only"] = json!(true);
    for client in [&mut cli, &mut app] {
        let shown = ok(client
            .call("retention.show", json!({"command": KEEPER}), None)
            .await);
        assert_eq!(shown["global"]["run_max_count"], 1);
        assert_eq!(shown["global"]["run_max_age_ms"], 2_592_000_000_u64);
        assert_eq!(shown["command"], expected);
    }
    outside_intact(&outside);
    running.stop().await;
}

/// Deleting removes the content now and keeps the listing; protecting clears the expiry so the
/// job never removes it; neither is served to a client.
#[tokio::test]
async fn a_person_deletes_or_protects_an_artifact() {
    let (temp, outside) = world();
    let running = support::start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let run = finished(&mut cli, "keeper", "a-1").await;
    let decide = |name: &str, action: &str| json!({"run_id": run, "name": name, "action": action});

    let answer = cli
        .call("decision.artifact", decide("a.txt", "delete"), None)
        .await;
    assert_eq!(refusal(&answer).0, "approval_channel_required");
    let deleted = ok(app
        .call("decision.artifact", decide("a.txt", "delete"), None)
        .await);
    assert_eq!(deleted["artifact"]["removal_reason"], "person");
    let artifacts = temp.support.join("runs").join(&run).join("artifacts");
    assert!(!artifacts.join("a.txt").exists());
    let again = app
        .call("decision.artifact", decide("a.txt", "delete"), None)
        .await;
    assert_eq!(refusal(&again).2, json!({"payload": "artifact"}));
    let absent = app
        .call("decision.artifact", decide("zz.txt", "protect"), None)
        .await;
    assert_eq!(refusal(&absent).2, json!({"resource": "artifact"}));
    let unknown = app
        .call(
            "decision.artifact",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9", "name": "a.txt", "action": "delete"}),
            None,
        )
        .await;
    assert_eq!(refusal(&unknown).0, "run_not_found");

    // An artifact whose expiry has passed, protected before the job runs, is never removed.
    db(&temp)
        .execute(
            "UPDATE artifacts SET expires_at = 1 WHERE run_id = ?1 AND path = 'b.txt'",
            [&run],
        )
        .unwrap();
    let protected = ok(app
        .call("decision.artifact", decide("b.txt", "protect"), None)
        .await);
    assert_eq!(protected["artifact"]["expires_at"], Value::Null);
    assert_eq!(protected["artifact"]["removed_at"], Value::Null);
    let _ = finished(&mut cli, "keeper", "a-2").await;
    let listed = ok(cli
        .call("artifact.list", json!({"run_id": run}), None)
        .await);
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items[1]["name"], "b.txt");
    assert_eq!(items[1]["removed_at"], Value::Null);
    assert!(artifacts.join("b.txt").exists());

    // Deleting the last kept artifact removes the run directory.
    ok(app
        .call("decision.artifact", decide("b.txt", "delete"), None)
        .await);
    assert!(!temp.support.join("runs").join(&run).exists());
    outside_intact(&outside);
    running.stop().await;
}

/// A run records whether it found its state absent; the command object reports the state's
/// measurement, links not followed; a reset keeps one backup of regular files and directories,
/// never copies or touches what a link points at, and is refused while a run could be writing.
#[tokio::test]
async fn routine_state_is_measured_reported_and_reset_by_the_person() {
    let (temp, outside) = world();
    let running = support::start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let shown = ok(cli
        .call("command.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(shown["state"], Value::Null, "never measured");

    let first = finished(&mut cli, "keeper", "s-1").await;
    let status = ok(cli.call("run.status", json!({"run_id": first}), None).await);
    assert_eq!(status["run"]["state_started_empty"], true);
    let second = finished(&mut cli, "keeper", "s-2").await;
    let status = ok(cli
        .call("run.status", json!({"run_id": second}), None)
        .await);
    assert_eq!(status["run"]["state_started_empty"], false);
    let shown = ok(cli
        .call("command.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(
        (
            &shown["state"]["files"],
            &shown["state"]["size_bytes"],
            &shown["state"]["over_limit"]
        ),
        (&json!(1), &json!(10), &json!(false)),
        "the link to the outside folder is not followed: {shown:?}"
    );
    let listed = ok(cli.call("command.list", json!({}), None).await);
    let entry = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == KEEPER)
        .unwrap()
        .clone();
    assert_eq!(entry["state"], shown["state"]);

    let state = temp.support.join("state");
    let answer = cli
        .call("decision.state_reset", json!({"command_id": KEEPER}), None)
        .await;
    assert_eq!(refusal(&answer).0, "approval_channel_required");
    let answer = app
        .call("decision.state_reset", json!({"command_id": UNKNOWN}), None)
        .await;
    assert_eq!(refusal(&answer).0, "command_not_found");
    let reset = ok(app
        .call("decision.state_reset", json!({"command_id": KEEPER}), None)
        .await);
    assert_eq!(reset["backed_up"], true);
    let backup = state.join(format!("{KEEPER}.backup"));
    assert_eq!(
        fs::read_to_string(backup.join("seen")).unwrap(),
        "seen\nseen\n"
    );
    assert!(
        fs::symlink_metadata(backup.join("outside")).is_err(),
        "no link is copied"
    );
    assert_eq!(fs::read_dir(state.join(KEEPER)).unwrap().count(), 0);
    let shown = ok(cli
        .call("command.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(shown["state"]["files"], 0);
    outside_intact(&outside);

    // A second reset replaces the backup with the (now empty) state.
    let _ = finished(&mut cli, "keeper", "s-3").await;
    ok(app
        .call("decision.state_reset", json!({"command_id": KEEPER}), None)
        .await);
    assert_eq!(fs::read_to_string(backup.join("seen")).unwrap(), "seen\n");

    // A command with no state directory gets an empty one and no backup.
    let reset = ok(app
        .call("decision.state_reset", json!({"command_id": HELD}), None)
        .await);
    assert_eq!(reset["backed_up"], false);
    assert!(state.join(HELD).is_dir());

    // Refused while a run of the command is past the boundary.
    let requested = ok(cli
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("s-held"),
        )
        .await);
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    cli.wait_until_running(&run_id).await;
    let busy = app
        .call("decision.state_reset", json!({"command_id": HELD}), None)
        .await;
    assert_eq!(refusal(&busy).0, "already_running");
    assert_eq!(refusal(&busy).2, json!({"active_run_id": run_id}));
    release(&temp);
    assert_eq!(cli.wait_for_run(&run_id).await["state"], "succeeded");
    running.stop().await;
}

/// `retention.show` measures what a scope keeps when asked, and previews what lower limits would
/// remove at once, checked as the decision checks them and removing and recording nothing; a
/// command entry reports the command's own values once a decision gave it some.
#[tokio::test]
async fn usage_and_a_preview_say_what_lower_limits_remove_and_remove_nothing() {
    let (temp, outside) = world();
    let running = support::start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let mut runs = Vec::new();
    for id in ["u-1", "u-2", "u-3"] {
        runs.push(finished(&mut cli, "keeper", id).await);
    }
    let before = records(&temp).len();

    // Neither member unless asked for.
    let shown = ok(cli
        .call("retention.show", json!({"command": "keeper"}), None)
        .await);
    assert!(!shown.contains_key("usage") && !shown.contains_key("preview"));

    // What the command keeps: its runs, their output, their artifacts and its state.
    let measured = ok(cli
        .call(
            "retention.show",
            json!({"command": "keeper", "usage": true}),
            None,
        )
        .await);
    let usage = &measured["usage"];
    assert_eq!(usage["runs"], 3);
    assert_eq!(usage["runs_with_payloads"], 3);
    assert_eq!(usage["output_bytes"], 9, "three runs of \"hi\\n\"");
    assert_eq!(usage["artifacts"], 6);
    assert_eq!(usage["artifact_bytes"], 6);
    let entry = ok(cli
        .call("command.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(usage["state_bytes"], entry["state"]["size_bytes"]);
    assert_eq!(usage["state_files"], entry["state"]["files"]);
    assert_eq!(entry["retention"], Value::Null, "no values of its own yet");
    assert!(!measured.contains_key("preview"));

    // Keeping one run of it would remove the output of the other two, and nothing else.
    let mut fewer = retention(Some(KEEPER));
    fewer["run_max_count"] = json!(1);
    let previewed = ok(cli
        .call(
            "retention.show",
            json!({"command": "keeper", "preview": fewer}),
            None,
        )
        .await);
    assert_eq!(
        previewed["preview"],
        json!({"runs": 2, "output_bytes": 6, "repair_packages": 0, "source_revisions": 0, "source_bytes": 0})
    );
    assert!(!previewed.contains_key("usage"));
    let mut everything = retention(None);
    everything["run_max_count"] = json!(1);
    let global = ok(app
        .call("retention.show", json!({"preview": everything}), None)
        .await);
    assert_eq!(global["preview"]["runs"], 2);

    // The preview removed nothing and recorded nothing.
    for run_id in &runs {
        assert!(
            cli.call("run.output", json!({"run_id": run_id}), None)
                .await
                .ok,
            "{run_id} kept its output"
        );
    }
    assert_eq!(records(&temp).len(), before);

    // A preview is checked as a decision is, at its members under the preview.
    let mut over = retention(Some(KEEPER));
    over["run_max_count"] = json!(100_001);
    let mut flagged = retention(None);
    flagged["metadata_only"] = json!(true);
    for (params, field) in [
        (
            json!({"command": "keeper", "preview": over}),
            "/params/preview/run_max_count",
        ),
        (json!({"preview": flagged}), "/params/preview/metadata_only"),
        (
            json!({"command": "keeper", "preview": retention(None)}),
            "/params/preview/command_id",
        ),
        (
            json!({"preview": retention(Some(KEEPER))}),
            "/params/preview/command_id",
        ),
    ] {
        let answer = cli.call("retention.show", params.clone(), None).await;
        assert_eq!(
            (refusal(&answer).0.as_str(), refusal(&answer).1.as_deref()),
            ("invalid_params", Some(field)),
            "{params}"
        );
    }

    // Once a decision gives the command values of its own, its entry reports them.
    let mut own = retention(Some(KEEPER));
    own["run_max_age_ms"] = json!(86_400_000);
    ok(app.retain(own.clone()).await);
    let entry = ok(cli
        .call("command.show", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(entry["retention"], own);
    let listing = ok(cli.call("command.list", json!({}), None).await);
    let held = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == HELD)
        .unwrap();
    assert_eq!(held["retention"], Value::Null);
    outside_intact(&outside);
    running.stop().await;
}
