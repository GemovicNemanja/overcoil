//! The dispatch boundary over the real socket: a run that waits for a running slot passes every
//! gate again at its own boundary, against the file as it is then, however long it waited
//! (`spec/policy/dispatch.md`).

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_runtime::gates::RUNNING_LIMIT;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{Client, Temp, base_command, exact_word, outlasting, variant};

/// A command that runs until `release` exists, so it holds a running slot for as long as the
/// test needs it, [`outlasting`] any test.
#[cfg(test)]
fn blocker(index: u64, release: &str) -> Vec<u8> {
    outlasting(variant(
        &format!("{:04}", 10 + index),
        &format!("blocker-{index}"),
        &format!(
            "[\"/bin/sh\", \"-c\", \"while [ ! -e \\\"$0\\\" ]; do /bin/sleep 0.05; done\", \"{release}\"]"
        ),
    ))
}

#[tokio::test]
async fn a_queued_run_is_refused_at_its_boundary_when_its_file_changed_while_it_waited() {
    let temp = Temp::new();
    let release = temp.root.join("release");
    let release = release.to_string_lossy().into_owned();
    let scoped = temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &scoped,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
        for index in 0..RUNNING_LIMIT {
            let path = format!("blocker-{index}.md");
            let bytes = temp.write_command(&format!("blocker-{index}"), &blocker(index, &release));
            temp.admit(
                &mut store,
                &path,
                &bytes,
                Policy::AllowScoped,
                Some(overcoil_store::invocation::Scope::AnyValid),
            );
        }
    }
    let running = support::start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    // Every running slot taken.
    let mut blockers = Vec::new();
    for index in 0..RUNNING_LIMIT {
        let started = client
            .call(
                "run.request",
                json!({"command": format!("blocker-{index}"), "inputs": {}, "expected_schema_digest": null}),
                Some(&format!("b-{index}")),
            )
            .await
            .result
            .unwrap();
        blockers.push(started["run_id"].as_str().unwrap().to_owned());
    }
    for run_id in &blockers {
        wait_for_state(&mut client, run_id, "running").await;
    }

    // The scoped run passes every gate at the request and waits for a slot.
    let waiting = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("w-1"),
        )
        .await
        .result
        .unwrap();
    assert_eq!(waiting["state"], "queued");
    let run_id = waiting["run_id"].as_str().unwrap().to_owned();
    let status = client
        .call("run.status", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["run"]["state"], "queued");

    // A behavior edit while it waits; then the slots free up. The edit replaces the file in one
    // step: the executor may attempt the queued run at any moment, and a file it read half
    // written would be refused as invalid rather than as changed.
    let text = String::from_utf8(scoped).unwrap();
    let edited = temp.root.join("base.md.edited");
    fs::write(
        &edited,
        text.replace("timeout_seconds: 10", "timeout_seconds: 11"),
    )
    .unwrap();
    fs::rename(&edited, temp.root.join("base.md")).unwrap();
    fs::write(&release, b"").unwrap();
    for run_id in &blockers {
        let run = client.wait_for_run(run_id).await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
        // A dispatched run carries what its dispatch record fixed.
        assert_eq!(run["policy"], "allow_scoped", "{run:?}");
        assert_eq!(run["working_directory"], "/tmp", "{run:?}");
        assert_eq!(run["accepted_exit_codes"], json!([0]), "{run:?}");
    }
    let refused = client.wait_for_run(&run_id).await;
    assert_eq!(refused["state"], "rejected", "{refused:?}");
    assert_eq!(refused["rejection"]["code"], "not_approved");
    assert_eq!(
        refused["rejection"]["details"]["reason"],
        "changed_since_approval"
    );
    assert_eq!(refused["process_outcome"], Value::Null, "nothing spawned");
    assert_eq!(refused["environment"], Value::Null, "no dispatch record");
    assert_eq!(refused["policy"], Value::Null, "no dispatch record");
    assert_eq!(
        refused["working_directory"],
        Value::Null,
        "no dispatch record"
    );
    assert_eq!(refused["accepted_exit_codes"], Value::Null, "never started");
    running.stop().await;
}

/// Polls `run.status` until the run reaches `state`.
#[cfg(test)]
async fn wait_for_state(client: &mut Client, run_id: &str, state: &str) {
    for _ in 0..200 {
        let run = client
            .call("run.status", json!({"run_id": run_id}), None)
            .await
            .result
            .unwrap();
        if run["run"]["state"] == state {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the run {run_id} never reached {state}");
}
