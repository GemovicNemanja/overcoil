//! The retention job in a real runtime (`spec/storage/retention.md`, The job): it runs at startup
//! after reconciliation, after every finish, and once a day on the runtime's clock; a run that
//! loses its payloads keeps its row, outcome and byte counts while `run.output` and `result.get`
//! answer `payload_expired`. The two `retention` points of `spec/storage/crash-points.json` are
//! walked through `retention::sweep` by stopping a batch there and starting a runtime on the same
//! store. Every directory touched is one this test created.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use overcoil_runtime::retention;
use overcoil_runtime::serve::start;
use overcoil_store::artifacts::RetentionPoint;
use overcoil_store::chain::StoreError;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const DAY_MS: i64 = 86_400_000;

    /// A command that prints a line, leaves an artifact and writes a result.
    pub fn world() -> Temp {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            r#"echo hello; printf 'x' > "$OC_ARTIFACT_DIR/x.txt"; printf '{"overcoil_result":1,"status":"complete"}' > "$OC_RESULT""#
        ]))
        .unwrap();
        let bytes = format!(
            "---\novercoil: 1\nid: \"6d5c4b3a-2e1f-4a0b-9c8d-7e6f5a4b3c01\"\nname: keeper\n\
             title: keeper\nrisk: low\ncwd: /tmp\ntimeout_seconds: 10\n---\n\n# keeper\n\n\
             Leaves output, a result and an artifact.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes();
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("keeper", &bytes);
        temp.admit(
            &mut store,
            "keeper.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        temp
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    /// Keeps the payloads of the newest `count` runs only.
    pub fn keep_newest(temp: &Temp, count: u64) {
        temp.decide_retention(overcoil_store::policy::RetentionSettings {
            run_max_count: Some(count),
            ..support::retention(None)
        });
    }

    pub async fn connected(temp: &Temp, running: &overcoil_runtime::serve::Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub async fn finished(client: &mut Client, id: &str) -> String {
        let requested = client
            .call(
                "run.request",
                json!({"command": "keeper", "inputs": {}, "expected_schema_digest": null}),
                Some(id),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        let run_id = requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        client.wait_for_run(&run_id).await;
        run_id
    }

    /// Whether the run still has its output and result, checked through both operations, and
    /// that its record stays whatever the answer.
    pub async fn has_payloads(client: &mut Client, run_id: &str) -> bool {
        let status = client
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        let run: Map<String, Value> = status.result.unwrap()["run"].as_object().unwrap().clone();
        assert_eq!(run["state"], "succeeded");
        assert_eq!(run["process_outcome"]["stdout"]["total_bytes"], 6);
        assert_eq!(run["task_outcome"]["status"], "complete");
        let output = client
            .call("run.output", json!({"run_id": run_id}), None)
            .await;
        let result = client
            .call("result.get", json!({"run_id": run_id}), None)
            .await;
        for (response, payload) in [(&output, "output"), (&result, "result")] {
            if let Some(error) = &response.error {
                assert_eq!(error.code, "payload_expired");
                assert_eq!(
                    serde_json::to_value(&error.details).unwrap(),
                    json!({"payload": payload})
                );
            }
        }
        assert_eq!(output.ok, result.ok, "output and result go together");
        output.ok
    }

    /// Waits until the run has lost its payloads, for a `job` that runs after the operation the
    /// test last saw answer; the bound is one no healthy run reaches. It polls the result alone,
    /// since the job can run between the two reads [`has_payloads`] makes, and checks both once
    /// the result is gone.
    pub async fn until_expired(client: &mut Client, run_id: &str, job: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while client
            .call("result.get", json!({"run_id": run_id}), None)
            .await
            .ok
        {
            assert!(Instant::now() < deadline, "{job} did not run");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!has_payloads(client, run_id).await);
    }
}

use helpers::*;

/// The job at startup and after a finish: with the newest run's payloads the only ones the count
/// allows, the older run loses its output and result and keeps its record and artifact.
#[tokio::test]
async fn the_job_runs_at_startup_and_after_every_finish() {
    let temp = world();
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let first = finished(&mut client, "r-1").await;
    let second = finished(&mut client, "r-2").await;
    assert!(has_payloads(&mut client, &first).await);
    drop(client);
    running.stop().await;

    // At startup, after reconciliation.
    keep_newest(&temp, 1);
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    assert!(!has_payloads(&mut client, &first).await);
    assert!(has_payloads(&mut client, &second).await);
    let artifact = client
        .call(
            "artifact.read",
            json!({"run_id": first, "name": "x.txt"}),
            None,
        )
        .await;
    assert!(
        artifact.ok,
        "an artifact follows its own expiry, not the run's payloads"
    );

    // After a finish: the new run is the newest, so the one before it loses, by the time the new
    // run shows its end.
    let third = finished(&mut client, "r-3").await;
    assert!(!has_payloads(&mut client, &second).await);
    assert!(has_payloads(&mut client, &third).await);
    running.stop().await;
}

/// Once a day on the runtime's clock: with no finish and no restart, a run past the age limit
/// loses its payloads when the day has passed. The day counts from the job after the run's
/// finish, which has read the clock by the time the run shows its end.
#[tokio::test]
async fn the_job_runs_once_a_day() {
    let temp = world();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = connected(&temp, &running).await;
    let run = finished(&mut client, "d-1").await;
    // Thirty days and a moment later, but not yet a day since the job last ran at the finish:
    // nothing is swept until the day is up.
    clock
        .0
        .store(NOW_MS + retention::INTERVAL_MS - 1, Ordering::SeqCst);
    db(&temp)
        .execute(
            "UPDATE runs SET ended_at = ?2 WHERE run_id = ?1",
            rusqlite::params![run, NOW_MS - 30 * DAY_MS],
        )
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(has_payloads(&mut client, &run).await);
    clock
        .0
        .store(NOW_MS + retention::INTERVAL_MS, Ordering::SeqCst);
    until_expired(&mut client, &run, "the daily job").await;
    running.stop().await;
}

/// The `retention` points of `spec/storage/crash-points.json` for the job: a stop after the mark
/// leaves the payload rows gone and artifact rows marked whose files exist, which a listing
/// already shows removed and the next start deletes; a stop after the delete leaves the rows and
/// the file system in agreement.
#[tokio::test]
async fn every_retention_crash_point_of_the_job_leaves_what_the_registry_says() {
    let registry = overcoil_fixtures::spec_json("storage/crash-points.json").unwrap();
    for point in RetentionPoint::ALL {
        assert!(
            registry["points"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["point"] == point.as_str() && p["transaction"] == "retention")
        );
        let temp = world();
        let running = support::start_runtime(&temp).await;
        let mut client = connected(&temp, &running).await;
        let old = finished(&mut client, "c-1").await;
        let young = finished(&mut client, "c-2").await;
        drop(client);
        running.stop().await;

        keep_newest(&temp, 1);
        db(&temp)
            .execute(
                "UPDATE artifacts SET expires_at = 1 WHERE run_id = ?1",
                [&old],
            )
            .unwrap();
        let runs = temp.support.join("runs");
        {
            let mut store = temp.open_store();
            let stopped = retention::sweep(
                &mut store,
                &overcoil_runtime::support::Paths::under(&temp.support),
                NOW_MS,
                &mut |at| at == point,
            );
            assert!(
                matches!(stopped, Err(StoreError::RetentionCrashed(at)) if at == point),
                "{}: {stopped:?}",
                point.as_str()
            );
        }
        let old_dir = runs.join(&old);
        match point {
            RetentionPoint::AfterMark => assert!(old_dir.join("artifacts").join("x.txt").exists()),
            RetentionPoint::AfterDelete => assert!(!old_dir.exists()),
        }
        let chunks: i64 = db(&temp)
            .query_row(
                "SELECT count(*) FROM output_chunks WHERE run_id = ?1",
                [&old],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(chunks, 0, "{}: the commit came first", point.as_str());

        let running = support::start_runtime(&temp).await;
        let mut client = connected(&temp, &running).await;
        assert!(!has_payloads(&mut client, &old).await);
        assert!(has_payloads(&mut client, &young).await);
        let listed = client
            .call("artifact.list", json!({"run_id": old}), None)
            .await;
        assert_eq!(
            listed.result.unwrap()["items"][0]["removal_reason"],
            "expired"
        );
        assert!(!old_dir.exists(), "{}: the files are gone", point.as_str());
        assert!(runs.join(&young).join("artifacts").join("x.txt").exists());
        running.stop().await;
    }
}

/// Fix with's file goes with the run (`spec/storage/retention.md`, The job): a run that loses its
/// payloads loses its file and any partial one beside it, a run whose repair package expires
/// loses its file too, and a run whose payloads and package stay keeps its file.
#[tokio::test]
async fn the_job_removes_fix_with_files_with_the_runs_payloads_or_package() {
    use overcoil_runtime::repair::write_fix_file;
    use overcoil_runtime::support::Paths;

    let temp = world();
    let running = support::start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let old = finished(&mut client, "c-1").await;
    let packaged = finished(&mut client, "c-2").await;
    let kept = finished(&mut client, "c-3").await;
    let built = client
        .call(
            "repair.build",
            json!({"run_id": packaged, "note": null}),
            Some("r-1"),
        )
        .await;
    assert!(built.ok, "{:?}", built.error);
    let package_id = built.result.unwrap()["repair_package_id"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(client);
    running.stop().await;

    let paths = Paths::under(&temp.support);
    for run_id in [&old, &packaged, &kept] {
        write_fix_file(&paths, run_id, b"{}").unwrap();
    }
    std::fs::write(paths.fix_partial_of(&old), b"{").unwrap();
    keep_newest(&temp, 2);
    db(&temp)
        .execute(
            "UPDATE repair_packages SET created_at = 0 WHERE repair_package_id = ?1",
            [&package_id],
        )
        .unwrap();
    {
        let mut store = temp.open_store();
        let swept = retention::sweep(&mut store, &paths, NOW_MS, &mut |_| false).unwrap();
        assert!(
            swept
                .iter()
                .any(|batch| batch.payloads_removed.contains(&old))
        );
        assert!(
            swept
                .iter()
                .any(|batch| batch.packages_expired.contains(&package_id))
        );
    }
    assert!(!paths.fix_file_of(&old).exists());
    assert!(!paths.fix_partial_of(&old).exists());
    assert!(!paths.fix_file_of(&packaged).exists());
    assert!(paths.fix_file_of(&kept).exists());
}
