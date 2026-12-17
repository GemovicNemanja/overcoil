//! Draining the runtime for an uninstall or update (`spec/policy/decisions.md`, draining):
//! `decision.drain` on the approval endpoint stops the runtime taking runs, a run already
//! running goes on to its end, a new request is refused with `shutting_down`, `runtime.status`
//! reports the runtime shutting down with the runs it still holds, and draining again answers
//! the first drain. The protocol endpoint never serves it.

#![cfg(debug_assertions)]

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use overcoil_runtime::serve::Running;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{Client, Temp, outlasting};

#[cfg(test)]
mod helpers {
    use super::*;

    /// Writes its process ID into `$0`, then waits until `$0/release` exists.
    pub const HELD: &str = "echo $$ > \"$0/leader\"; \
        while [ ! -f \"$0/release\" ]; do /bin/sleep 0.05; done";

    /// A command that runs `HELD` with `dir` as its `$0`, [`outlasting`] any test.
    pub fn command(dir: &Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", HELD, dir])).unwrap();
        outlasting(
            format!(
                "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7710\"\nname: held\n\
                 title: held\nrisk: low\ncwd: /tmp\ntimeout_seconds: 60\n---\n\n# held\n\n\
                 Waits until it is released.\n\n## Run\n\n```argv\n{argv}\n```\n"
            )
            .into_bytes(),
        )
    }

    /// The command admitted to run without a confirmation, the runtime started, and the app
    /// and the built-in `local` principal connected.
    pub async fn started() -> (Temp, PathBuf, Running, Client, Client) {
        let temp = Temp::new();
        let dir = temp.root.parent().unwrap().join("held");
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = command(&dir);
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("held", &bytes);
        temp.admit(
            &mut store,
            "held.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        drop(store);
        let running = support::start_runtime(&temp).await;
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (temp, dir, running, app, local)
    }

    pub async fn request(
        client: &mut Client,
        request_id: &str,
    ) -> overcoil_protocol::envelope::Response {
        client
            .call(
                "run.request",
                json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await
    }

    pub async fn wait_for_file(path: &Path) {
        for _ in 0..400 {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{} never appeared", path.display());
    }

    pub async fn status(client: &mut Client) -> Value {
        let response = client.call("runtime.status", json!({}), None).await;
        assert!(response.ok, "{:?}", response.error);
        Value::Object(response.result.unwrap())
    }
}

use helpers::*;

#[tokio::test]
async fn a_drained_runtime_lets_its_running_run_end_and_takes_no_new_one() {
    let (_temp, dir, running, mut app, mut local) = started().await;
    let first = request(&mut local, "held-1").await;
    assert!(first.ok, "{:?}", first.error);
    let run_id = first.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    wait_for_file(&dir.join("leader")).await;
    assert_eq!(status(&mut app).await["state"], "ready");

    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let drained = Value::Object(drained.result.unwrap());
    assert_eq!(drained["running"], 1);
    assert_eq!(drained["queued"], 0);
    assert!(drained["draining_since"].is_string());
    let status_now = status(&mut local).await;
    assert_eq!(status_now["state"], "shutting_down");
    assert_eq!(status_now["runs"]["running"], 1);

    // No principal starts a run now, and the refusal names why.
    for client in [&mut local, &mut app] {
        let refused = request(client, "held-2").await;
        assert!(!refused.ok);
        assert_eq!(refused.error.unwrap().code, "shutting_down");
    }
    // Draining again answers the first drain.
    let again = app.call("decision.drain", json!({}), None).await;
    assert_eq!(
        Value::Object(again.result.unwrap())["draining_since"],
        drained["draining_since"]
    );

    // The running run goes on to its end, and every read is still served.
    std::fs::write(dir.join("release"), b"").unwrap();
    let run = local.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded");
    assert_eq!(status(&mut local).await["runs"]["running"], 0);
    running.stop().await;
}

#[tokio::test]
async fn only_the_approval_endpoint_drains_and_it_takes_no_parameters() {
    let (_temp, dir, running, mut app, mut local) = started().await;
    // Released before it starts, so the run this test requests ends at once.
    std::fs::write(dir.join("release"), b"").unwrap();
    let refused = local.call("decision.drain", json!({}), None).await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    let malformed = app.call("decision.drain", json!({"wait": 5}), None).await;
    assert_eq!(malformed.error.unwrap().code, "invalid_params");
    assert_eq!(status(&mut app).await["state"], "ready");
    let accepted = request(&mut local, "held-1").await;
    assert!(accepted.ok, "{:?}", accepted.error);
    let run_id = accepted.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(local.wait_for_run(&run_id).await["state"], "succeeded");
    running.stop().await;
}
