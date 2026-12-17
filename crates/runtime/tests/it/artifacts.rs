//! A run's artifacts over the real sockets (`spec/results/run-directories.md`,
//! `spec/protocol/operations.md`, `spec/storage/retention.md`): the runtime admits what a run
//! left in `OC_ARTIFACT_DIR` at its finish, refuses rather than evicts once the budget is spent,
//! reclaims expired artifacts first, lists every admitted artifact with its removal, reads a
//! byte range only through the file it admitted, and keeps no payload for a command that keeps
//! metadata only. The two `retention` points of `spec/storage/crash-points.json` are walked by
//! stopping the transaction there and starting a runtime on the same store.
//!
//! Every directory touched is one this test created; the "outside" folder a link points at is
//! checked to be intact after every cleanup.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::PathBuf;

use overcoil_runtime::artifacts;
use overcoil_store::artifacts::RetentionPoint;
use overcoil_store::chain::StoreError;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const THIRTY_DAYS_MS: i64 = 2_592_000_000;

    /// A command running `/bin/sh -c <script>` with the test's outside folder as `$1`, allowed
    /// for any valid inputs so it starts without a confirmation.
    pub fn shell(suffix: &str, name: &str, script: &str, outside: &std::path::Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            script,
            "sh",
            outside.to_string_lossy()
        ]))
        .unwrap();
        format!(
            "---\novercoil: 1\nid: \"5c4b3a2d-1e0f-4a9b-8c7d-6e5f4a3b{suffix}\"\nname: {name}\n\
             title: {name}\nrisk: low\ncwd: /tmp\ntimeout_seconds: 10\n---\n\n# {name}\n\n\
             Leaves artifacts.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    pub fn command_id(suffix: &str) -> String {
        format!("5c4b3a2d-1e0f-4a9b-8c7d-6e5f4a3b{suffix}")
    }

    /// A folder beside the support directory that no cleanup may reach, with one file in it.
    pub fn outside(temp: &Temp) -> PathBuf {
        let dir = temp.support.parent().unwrap().join("outside");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("keep.txt"), b"mine").unwrap();
        dir
    }

    pub fn outside_intact(outside: &std::path::Path) {
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"mine");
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

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    pub fn ok(response: overcoil_protocol::envelope::Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn code(response: &overcoil_protocol::envelope::Response) -> (String, Value) {
        let error = response.error.as_ref().expect("an error");
        (
            error.code.clone(),
            serde_json::to_value(&error.details).unwrap(),
        )
    }

    pub async fn connected(temp: &Temp, running: &overcoil_runtime::serve::Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// Requests a run and waits for it to end; returns its ID.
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

    pub async fn listed(client: &mut Client, run_id: &str) -> Vec<Value> {
        ok(client
            .call("artifact.list", json!({"run_id": run_id}), None)
            .await)["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub fn names(items: &[Value]) -> Vec<&str> {
        items
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect()
    }

    pub async fn read(
        client: &mut Client,
        run_id: &str,
        name: &str,
        range: Value,
    ) -> overcoil_protocol::envelope::Response {
        let mut params = json!({"run_id": run_id, "name": name});
        for (key, value) in range.as_object().unwrap() {
            params[key] = value.clone();
        }
        client.call("artifact.read", params, None).await
    }

    pub fn decoded(result: &Map<String, Value>) -> Vec<u8> {
        let data = result["data"].as_str().unwrap();
        match result["encoding"].as_str().unwrap() {
            "utf8" => data.as_bytes().to_vec(),
            _ => overcoil_runtime::base64::decode_standard(data).unwrap(),
        }
    }

    pub async fn diagnostics(client: &mut Client, run_id: &str) -> Vec<String> {
        ok(client
            .call("result.get", json!({"run_id": run_id}), None)
            .await)["result_diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap().to_owned())
            .collect()
    }
}

use helpers::*;

/// A run's regular files are admitted with their size, type and a 30-day expiry, in byte order;
/// a link is not admitted and is removed as a link; the directory's diagnostic follows the
/// result file's; and a read returns exactly the admitted bytes, in ranges.
#[tokio::test]
async fn a_runs_files_are_admitted_listed_and_read() {
    let base = Temp::new();
    let outside = outside(&base);
    let temp = world(&[(
        "report",
        shell(
            "6001",
            "report",
            r#"cd "$OC_ARTIFACT_DIR" && printf '# Error report\n' > report.md && mkdir out && printf '{"a":1}' > out/data.json && ln -s "$1/keep.txt" link && printf '{"overcoil_result":1,"status":"complete","deliverables":[{"path":"report.md"}],"extra":1}' > "$OC_RESULT""#,
            &outside,
        ),
    )]);
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let run = finished(&mut client, "report", "a-1").await;

    let items = listed(&mut client, &run).await;
    assert_eq!(names(&items), ["out/data.json", "report.md"]);
    let report = &items[1];
    assert_eq!(report["size"], 15);
    assert_eq!(report["media_type"], "text/markdown");
    assert_eq!(items[0]["media_type"], "application/json");
    assert_eq!(report["removed_at"], Value::Null);
    assert_eq!(report["removal_reason"], Value::Null);
    let created =
        overcoil_store::instant::parse_time(report["created_at"].as_str().unwrap()).unwrap();
    let expires =
        overcoil_store::instant::parse_time(report["expires_at"].as_str().unwrap()).unwrap();
    assert_eq!(expires - created, THIRTY_DAYS_MS);
    assert_eq!(
        diagnostics(&mut client, &run).await,
        ["result_field_unknown", "artifact_entry_skipped"]
    );
    let run_dir = temp.support.join("runs").join(&run);
    assert!(fs::symlink_metadata(run_dir.join("artifacts").join("link")).is_err());
    outside_intact(&outside);

    let whole = ok(read(&mut client, &run, "report.md", json!({})).await);
    assert_eq!(decoded(&whole), b"# Error report\n");
    assert_eq!(
        (
            &whole["size"],
            &whole["offset"],
            &whole["length"],
            &whole["eof"]
        ),
        (&json!(15), &json!(0), &json!(15), &json!(true))
    );
    // A text artifact reads as text.
    assert_eq!(whole["encoding"], "utf8");
    assert_eq!(whole["data"], "# Error report\n");
    let part = ok(read(
        &mut client,
        &run,
        "report.md",
        json!({"offset": 2, "length": 5}),
    )
    .await);
    assert_eq!(decoded(&part), b"Error");
    assert_eq!(part["eof"], false);
    let tail = ok(read(&mut client, &run, "report.md", json!({"offset": 10})).await);
    assert_eq!(decoded(&tail), b"port\n");
    assert_eq!(tail["eof"], true);
    let past = ok(read(&mut client, &run, "report.md", json!({"offset": 99})).await);
    assert_eq!((&past["length"], &past["eof"]), (&json!(0), &json!(true)));

    for (name, expected) in [("link", "artifact"), ("absent.md", "artifact")] {
        let refused = read(&mut client, &run, name, json!({})).await;
        assert_eq!(
            code(&refused),
            ("not_found".to_owned(), json!({"resource": expected}))
        );
    }
    let refused = read(&mut client, &run, "report.md", json!({"length": 0})).await;
    assert_eq!(code(&refused).0, "invalid_params");
    let refused = client
        .call(
            "artifact.list",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
            None,
        )
        .await;
    assert_eq!(code(&refused).0, "run_not_found");
    running.stop().await;
}

/// A read re-checks the file it reaches: a file that grew serves only its admitted bytes, and a
/// file or directory swapped for a link after admission is never read through.
#[tokio::test]
async fn a_read_reaches_only_the_file_that_was_admitted() {
    let base = Temp::new();
    let outside = outside(&base);
    let temp = world(&[(
        "nested",
        shell(
            "6002",
            "nested",
            r#"cd "$OC_ARTIFACT_DIR" && mkdir out && printf 'one' > out/a.txt && printf 'two' > b.txt"#,
            &outside,
        ),
    )]);
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let run = finished(&mut client, "nested", "b-1").await;
    let artifacts_dir = temp.support.join("runs").join(&run).join("artifacts");

    // A later write past the admitted size is not served.
    fs::write(artifacts_dir.join("b.txt"), b"two and more").unwrap();
    let grown = ok(read(&mut client, &run, "b.txt", json!({})).await);
    assert_eq!(decoded(&grown), b"two");
    assert_eq!((&grown["size"], &grown["eof"]), (&json!(3), &json!(true)));

    // The file replaced by a link to a file outside.
    fs::remove_file(artifacts_dir.join("b.txt")).unwrap();
    std::os::unix::fs::symlink(outside.join("keep.txt"), artifacts_dir.join("b.txt")).unwrap();
    let refused = read(&mut client, &run, "b.txt", json!({})).await;
    assert_eq!(
        code(&refused),
        ("not_found".to_owned(), json!({"resource": "artifact"}))
    );
    // A directory on the way replaced by a link to a folder holding a file of the same name.
    fs::write(outside.join("a.txt"), b"not the artifact").unwrap();
    fs::remove_dir_all(artifacts_dir.join("out")).unwrap();
    std::os::unix::fs::symlink(&outside, artifacts_dir.join("out")).unwrap();
    let refused = read(&mut client, &run, "out/a.txt", json!({})).await;
    assert_eq!(code(&refused).0, "not_found");
    // The artifact directory itself replaced by a link.
    fs::remove_file(artifacts_dir.join("out")).unwrap();
    fs::rename(&artifacts_dir, artifacts_dir.with_file_name("moved")).unwrap();
    std::os::unix::fs::symlink(artifacts_dir.with_file_name("moved"), &artifacts_dir).unwrap();
    let refused = read(&mut client, &run, "b.txt", json!({})).await;
    assert_eq!(code(&refused).0, "not_found");
    outside_intact(&outside);
    running.stop().await;
}

/// The budget refuses rather than evicts: a run whose files don't fit keeps none past the first
/// that doesn't, says why, and nothing an earlier run kept is removed. Expired artifacts are
/// reclaimed first, so a later run finds their bytes free again.
#[tokio::test]
async fn the_budget_refuses_new_artifacts_and_reclaims_expired_ones_first() {
    let base = Temp::new();
    let outside = outside(&base);
    let temp = world(&[(
        "ten",
        shell(
            "6003",
            "ten",
            r#"printf '0123456789' > "$OC_ARTIFACT_DIR/a.txt"; printf '0123456789' > "$OC_ARTIFACT_DIR/b.txt""#,
            &outside,
        ),
    )]);
    temp.decide_retention(overcoil_store::policy::RetentionSettings {
        artifact_budget_bytes: Some(25),
        ..support::retention(None)
    });
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;

    let first = finished(&mut client, "ten", "c-1").await;
    assert_eq!(
        names(&listed(&mut client, &first).await),
        ["a.txt", "b.txt"]
    );
    assert!(diagnostics(&mut client, &first).await.is_empty());

    let second = finished(&mut client, "ten", "c-2").await;
    assert!(listed(&mut client, &second).await.is_empty());
    assert_eq!(
        diagnostics(&mut client, &second).await,
        ["artifact_budget_exhausted"]
    );
    let message = ok(client
        .call("result.get", json!({"run_id": second}), None)
        .await)["result_diagnostics"][0]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(message.contains("25 bytes"), "{message}");
    let runs = temp.support.join("runs");
    assert!(
        !runs.join(&second).exists(),
        "nothing of the refused run stays"
    );
    assert!(runs.join(&first).join("artifacts").join("a.txt").exists());

    // The first run's artifacts expire; the next finish reclaims them before it admits.
    db(&temp)
        .execute(
            "UPDATE artifacts SET expires_at = 1 WHERE run_id = ?1",
            [&first],
        )
        .unwrap();
    let third = finished(&mut client, "ten", "c-3").await;
    assert_eq!(
        names(&listed(&mut client, &third).await),
        ["a.txt", "b.txt"]
    );
    let expired = listed(&mut client, &first).await;
    assert!(
        expired
            .iter()
            .all(|item| item["removal_reason"] == "expired" && item["removed_at"].is_string()),
        "{expired:?}"
    );
    let refused = read(&mut client, &first, "a.txt", json!({})).await;
    assert_eq!(
        code(&refused),
        ("payload_expired".to_owned(), json!({"payload": "artifact"}))
    );
    assert!(
        !runs.join(&first).exists(),
        "its last artifact went with it"
    );
    outside_intact(&outside);
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2, metadata-only retention works: a command that keeps metadata only keeps no
/// output, no result and no artifact content, while its outcome, byte counts, diagnostics and
/// what it produced stay visible.
#[tokio::test]
async fn a_metadata_only_command_keeps_no_payload() {
    let base = Temp::new();
    let outside = outside(&base);
    let temp = world(&[(
        "quiet",
        shell(
            "6004",
            "quiet",
            r#"echo private; printf 'secret stuff' > "$OC_ARTIFACT_DIR/data.txt"; ln -s "$1" "$OC_ARTIFACT_DIR/link"; printf '{"overcoil_result":1,"status":"complete"}' > "$OC_RESULT""#,
            &outside,
        ),
    )]);
    temp.decide_retention(overcoil_store::policy::RetentionSettings {
        metadata_only: true,
        ..support::retention(Some(command_id("6004")))
    });
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let run = finished(&mut client, "quiet", "d-1").await;

    let status = ok(client
        .call("run.status", json!({"run_id": run}), None)
        .await);
    assert_eq!(status["run"]["state"], "succeeded");
    assert_eq!(
        status["run"]["task_outcome"],
        json!({"status": "complete", "result_file": "valid"})
    );
    assert_eq!(status["run"]["process_outcome"]["stdout"]["total_bytes"], 8);
    let refused = client
        .call("run.output", json!({"run_id": run}), None)
        .await;
    assert_eq!(
        code(&refused),
        ("payload_expired".to_owned(), json!({"payload": "output"}))
    );
    let refused = client
        .call("result.get", json!({"run_id": run}), None)
        .await;
    assert_eq!(
        code(&refused),
        ("payload_expired".to_owned(), json!({"payload": "result"}))
    );
    let items = listed(&mut client, &run).await;
    assert_eq!(names(&items), ["data.txt"]);
    assert_eq!(items[0]["size"], 12);
    assert_eq!(items[0]["removal_reason"], "metadata_only");
    let refused = read(&mut client, &run, "data.txt", json!({})).await;
    assert_eq!(
        code(&refused),
        ("payload_expired".to_owned(), json!({"payload": "artifact"}))
    );
    let diagnostics: String = db(&temp)
        .query_row(
            "SELECT diagnostics_json FROM run_results WHERE run_id = ?1",
            [&run],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        diagnostics.contains("artifact_entry_skipped"),
        "{diagnostics}"
    );
    let chunks: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM output_chunks WHERE run_id = ?1",
            [&run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(chunks, 0);
    assert!(!temp.support.join("runs").join(&run).exists());
    outside_intact(&outside);
    running.stop().await;
}

/// The `retention` points of `spec/storage/crash-points.json`. A stop after the mark leaves rows
/// marked removed with their files present: a listing already shows them removed, and the next
/// start deletes the files at reconciliation. A stop after the delete leaves the rows and the
/// file system in agreement, and nothing outside the store's directories was touched.
#[tokio::test]
async fn every_retention_crash_point_leaves_what_the_registry_says() {
    let registry = overcoil_fixtures::spec_json("storage/crash-points.json").unwrap();
    for point in RetentionPoint::ALL {
        let entry = registry["points"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["point"] == point.as_str())
            .expect("the point is in the registry");
        assert_eq!(entry["transaction"], "retention");

        let base = Temp::new();
        let outside = outside(&base);
        let temp = world(&[(
            "pair",
            shell(
                "6005",
                "pair",
                r#"printf 'x' > "$OC_ARTIFACT_DIR/x.txt"; printf 'y' > "$OC_ARTIFACT_DIR/y.txt""#,
                &outside,
            ),
        )]);
        let running = support::start_runtime(&temp).await;
        let mut client = connected(&temp, &running).await;
        let old = finished(&mut client, "pair", "e-1").await;
        let young = finished(&mut client, "pair", "e-2").await;
        drop(client);
        running.stop().await;

        let runs = temp.support.join("runs");
        db(&temp)
            .execute(
                "UPDATE artifacts SET expires_at = 1 WHERE run_id = ?1",
                [&old],
            )
            .unwrap();
        {
            let mut store = temp.open_store();
            let stopped =
                artifacts::reclaim(&mut store, &runs, support::NOW_MS, &mut |at| at == point);
            assert!(
                matches!(stopped, Err(StoreError::RetentionCrashed(at)) if at == point),
                "{}: {stopped:?}",
                point.as_str()
            );
        }
        let old_dir = runs.join(&old);
        match point {
            RetentionPoint::AfterMark => {
                // finds: artifact rows marked removed whose files exist.
                assert!(old_dir.join("artifacts").join("x.txt").exists());
            }
            RetentionPoint::AfterDelete => {
                // finds: the rows and the file system in agreement.
                assert!(!old_dir.exists());
            }
        }
        let reasons: Vec<Option<String>> = db(&temp)
            .prepare("SELECT removal_reason FROM artifacts WHERE run_id = ?1 ORDER BY path")
            .unwrap()
            .query_map([&old], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            reasons,
            [Some("expired".to_owned()), Some("expired".to_owned())]
        );

        // A new runtime on the same store: its listing shows the artifacts removed, and its
        // reconciliation settles the files.
        let running = support::start_runtime(&temp).await;
        let mut client = connected(&temp, &running).await;
        let items = listed(&mut client, &old).await;
        assert!(items.iter().all(|item| item["removal_reason"] == "expired"));
        assert!(!old_dir.exists(), "{}: the files are gone", point.as_str());
        assert_eq!(
            names(&listed(&mut client, &young).await),
            ["x.txt", "y.txt"]
        );
        assert!(runs.join(&young).join("artifacts").join("y.txt").exists());
        outside_intact(&outside);
        running.stop().await;
    }
}
