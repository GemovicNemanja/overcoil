//! The settings file (`spec/storage/settings-file.md`): the runtime reads `~/Overcoil/overcoil.yaml`
//! when it starts and again on every save. Editing the running cap changes how many runs run at
//! once, a higher cap starting what waits at once and a lower one stopping no run; a malformed
//! member falls back to its default with each problem in `runtime.status`, a whole file that
//! can't be read as settings keeps the last good read beside its problem, and `runtime.status`
//! numbers every read; no decision sets the cap. Every file is in the test's own directory, never
//! the person's.

#![cfg(debug_assertions)]

use crate::support;

use std::path::Path;
use std::time::Duration;

use overcoil_protocol::ops::{RUNNING_LIMIT_DEFAULT, RUNNING_LIMIT_MIN};
use overcoil_runtime::gates::QUEUE_LIMIT;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp, outlasting, start_runtime, variant};

const PARALLEL_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0300";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A command that runs until `release` exists, so each run holds a running slot for as long
    /// as the test needs it, [`outlasting`] any test.
    pub fn hold(release: &Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            "while [ ! -e \"$0\" ]; do /bin/sleep 0.05; done",
            release.to_string_lossy(),
        ]))
        .unwrap();
        outlasting(variant("0300", "parallel", &argv))
    }

    /// The holding command admitted for any valid input, in a fresh support directory.
    pub fn prepared() -> (Temp, std::path::PathBuf) {
        let temp = Temp::new();
        let release = temp.root.join("release");
        let bytes = hold(&release);
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("parallel", &bytes);
        temp.admit(
            &mut store,
            "parallel.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        (temp, release)
    }

    /// The app on the approval endpoint, with the command allowed parallel runs, and the
    /// built-in `local` principal on the protocol endpoint.
    pub async fn clients(temp: &Temp, running: &Running) -> (Client, Client) {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let allowed = app
            .call(
                "decision.command_settings",
                json!({"command_id": PARALLEL_ID, "allow_parallel_runs": true}),
                None,
            )
            .await;
        assert!(allowed.ok, "{:?}", allowed.error);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (app, local)
    }

    /// Saves the running cap in the settings file and waits until the runtime holds it; the
    /// run counts `runtime.status` reports then.
    pub async fn set_limit(temp: &Temp, client: &mut Client, limit: u64) -> Value {
        let status = temp
            .saved_settings(
                client,
                &format!("runs:\n  at_the_same_time: {limit}\n"),
                |status| status["runs"]["running_limit"] == limit,
            )
            .await;
        status["runs"].clone()
    }

    pub async fn request(client: &mut Client, request_id: &str) -> Map<String, Value> {
        let response = client
            .call(
                "run.request",
                json!({"command": "parallel", "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{request_id}: {:?}", response.error);
        response.result.unwrap()
    }

    pub async fn state_of(client: &mut Client, run_id: &str) -> Value {
        client
            .call("run.status", json!({"run_id": run_id}), None)
            .await
            .result
            .unwrap()["run"]["state"]
            .clone()
    }

    pub async fn wait_for_state(client: &mut Client, run_id: &str, state: &str) {
        for _ in 0..200 {
            if state_of(client, run_id).await == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the run {run_id} never reached {state}");
    }

    pub async fn runs_settings(client: &mut Client) -> Value {
        let response = client.call("runtime.status", json!({}), None).await;
        assert!(response.ok, "{:?}", response.error);
        Value::Object(response.result.unwrap())
    }

    pub async fn runs(client: &mut Client) -> Value {
        let response = client.call("runtime.status", json!({}), None).await;
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()["runs"].clone()
    }

    /// Each run that was asked for, by ID.
    pub async fn requested(client: &mut Client, prefix: &str, count: usize) -> Vec<String> {
        let mut ids = Vec::new();
        for index in 0..count {
            let run = request(client, &format!("{prefix}-{index}")).await;
            ids.push(run["run_id"].as_str().unwrap().to_owned());
        }
        ids
    }
}

use helpers::*;

#[tokio::test]
async fn editing_the_cap_starts_what_waits_and_a_lower_one_stops_no_run() {
    let (temp, release) = prepared();
    let running = start_runtime(&temp).await;
    let (_app, mut local) = clients(&temp, &running).await;
    assert_eq!(
        runs(&mut local).await["running_limit"],
        RUNNING_LIMIT_DEFAULT
    );

    // At one run at a time, the first run starts and the others wait.
    let answer = set_limit(&temp, &mut local, 1).await;
    assert_eq!(
        answer,
        json!({"running": 0, "serving": 0, "queued": 0, "running_limit": 1, "queue_limit": QUEUE_LIMIT})
    );
    let ids = requested(&mut local, "one", 3).await;
    wait_for_state(&mut local, &ids[0], "running").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    for id in &ids[1..] {
        assert_eq!(state_of(&mut local, id).await, "queued", "{id}");
    }

    // Raised, what waits starts at once, with no run ending first.
    set_limit(&temp, &mut local, 3).await;
    for id in &ids {
        wait_for_state(&mut local, id, "running").await;
    }

    // Lowered below what runs, nothing is stopped, and a new run waits until fewer run.
    let answer = set_limit(&temp, &mut local, RUNNING_LIMIT_MIN).await;
    assert_eq!(answer["running"], 3);
    let late = requested(&mut local, "late", 1).await.remove(0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    for id in &ids {
        assert_eq!(state_of(&mut local, id).await, "running", "{id}");
    }
    assert_eq!(state_of(&mut local, &late).await, "queued");
    let doctor = local
        .call("doctor.report", json!({"checks": ["runtime.queue"]}), None)
        .await;
    assert!(doctor.ok, "{:?}", doctor.error);
    let queue = doctor.result.unwrap()["findings"][0].clone();
    assert_eq!(queue["details"]["running_limit"], RUNNING_LIMIT_MIN);

    // Once released, every run ends, the late one after a slot frees.
    std::fs::write(&release, b"").unwrap();
    for id in ids.iter().chain([&late]) {
        let run = local.wait_for_run(id).await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
    }
    running.stop().await;
}

/// A client's entry caps the runs that client requested below the top level's cap, and raising
/// it starts what waits at once (`spec/policy/decisions.md`, the running cap).
#[tokio::test]
async fn a_clients_entry_caps_the_runs_it_requested() {
    let (temp, release) = prepared();
    let agent = support::enroll_agent_host(&mut temp.open_store(), false);
    let running = start_runtime(&temp).await;
    let (_app, mut local) = clients(&temp, &running).await;
    let mut second = Client::connect(&running.protocol_socket()).await;
    assert!(second.authenticate(&temp.credential()).await.ok);
    let mut other = Client::connect(&running.protocol_socket()).await;
    assert!(other.authenticate(&agent).await.ok);
    let mut read = runs_settings(&mut local).await["settings"]["read"]["number"].as_u64();
    let mut save = async |local: &mut Client, limit: u64| {
        let after = read;
        let status = temp
            .saved_settings(
                local,
                &format!("runs:\n  at_the_same_time: 4\n\nclients:\n  local:\n    runs:\n      at_the_same_time: {limit}\n"),
                |status| {
                    status["settings"]["read"]["number"].as_u64() > after
                        && status["settings"]["problems"] == json!([])
                },
            )
            .await;
        read = status["settings"]["read"]["number"].as_u64();
        status
    };
    let status = save(&mut local, 1).await;
    assert_eq!(status["runs"]["running_limit"], 4, "the top level's cap");
    let first = requested(&mut local, "first", 1).await.remove(0);
    wait_for_state(&mut local, &first, "running").await;
    let next = requested(&mut second, "second", 1).await.remove(0);
    // The later request entering running proves the dispatcher considered
    // the earlier one. Two sessions still share one client's limit.
    let passed = requested(&mut other, "other", 1).await.remove(0);
    wait_for_state(&mut other, &passed, "running").await;
    assert_eq!(state_of(&mut second, &next).await, "queued");

    // Raised, the client's run that waits starts at once.
    save(&mut local, 2).await;
    wait_for_state(&mut second, &next, "running").await;
    save(&mut local, 1).await;
    assert_eq!(state_of(&mut local, &first).await, "running");
    assert_eq!(state_of(&mut second, &next).await, "running");
    std::fs::write(&release, b"").unwrap();
    assert_eq!(local.wait_for_run(&first).await["state"], "succeeded");
    assert_eq!(second.wait_for_run(&next).await["state"], "succeeded");
    assert_eq!(other.wait_for_run(&passed).await["state"], "succeeded");
    running.stop().await;
}

/// The file is read at start and its cap wins over the configured default, which holds while
/// the file gives none.
#[tokio::test]
async fn the_cap_is_read_at_start_and_the_default_holds_without_one() {
    let (temp, _release) = prepared();
    let mut config = temp.config();
    config.limits.running = 2;
    let running = start(config).await.unwrap();
    let (_app, mut local) = clients(&temp, &running).await;
    assert_eq!(runs(&mut local).await["running_limit"], 2, "no file");
    running.stop().await;

    temp.write_settings("runs:\n  at_the_same_time: 7\n");
    let mut config = temp.config();
    config.limits.running = 2;
    let running = start(config).await.unwrap();
    let (_app, mut local) = clients(&temp, &running).await;
    assert_eq!(runs(&mut local).await["running_limit"], 7);
    running.stop().await;
}

/// A cap past the range is the default, never the nearest bound, and every problem is in
/// `runtime.status` with its member, its line and its reason, an unknown member with the nearest
/// key; fixing the file clears them, and a file that isn't YAML in the subset keeps the last good
/// read with that one problem, the read it found numbered apart from the read in force.
#[tokio::test]
async fn a_malformed_file_falls_back_with_its_problem_shown() {
    let (temp, _release) = prepared();
    let running = start_runtime(&temp).await;
    let (_app, mut local) = clients(&temp, &running).await;
    let status = runs_settings(&mut local).await;
    assert_eq!(
        status["settings"]["problems"],
        json!([]),
        "no file is no problem"
    );
    assert_eq!(status["settings"]["read"]["number"], 1, "read at start");
    assert_eq!(status["settings"]["in_force"], status["settings"]["read"]);

    set_limit(&temp, &mut local, 6).await;
    let status = temp
        .saved_settings(
            &mut local,
            "runs:\n  at_the_same_time: 9\n  at_the_same_tim: 3\nappearance: dark\n",
            |status| status["runs"]["running_limit"] == RUNNING_LIMIT_DEFAULT,
        )
        .await;
    assert_eq!(
        status["settings"]["problems"],
        json!([
            {"member": "runs.at_the_same_time", "line": 2, "reason": "invalid_value",
             "nearest": null, "other": null},
            {"member": "runs.at_the_same_tim", "line": 3, "reason": "unknown_member",
             "nearest": "runs.at_the_same_time", "other": null}
        ])
    );
    assert_eq!(
        status["settings"]["appearance"], "dark",
        "the others keep theirs"
    );

    let status = temp
        .saved_settings(
            &mut local,
            "runs:\n  at_the_same_time: 5\nappearance: dark\n",
            |status| status["runs"]["running_limit"] == 5,
        )
        .await;
    assert_eq!(status["settings"]["problems"], json!([]));
    let good = status["settings"]["in_force"].clone();

    let status = temp
        .saved_settings(
            &mut local,
            "appearance: light\nruns:\n  at_the_same_time: yes\n",
            |status| status["settings"]["problems"] != json!([]),
        )
        .await;
    assert_eq!(
        status["settings"]["problems"],
        json!([{"member": null, "line": 3, "reason": "not_yaml", "nearest": null, "other": null}])
    );
    assert_eq!(status["runs"]["running_limit"], 5, "the last good read");
    assert_eq!(status["settings"]["appearance"], "dark");
    assert_eq!(status["settings"]["in_force"], good);
    assert!(
        status["settings"]["read"]["number"].as_u64() > good["number"].as_u64(),
        "{status}"
    );
    running.stop().await;
}

/// A link in the file's place is unreadable and a file larger than 256 KiB too large: before
/// any good read every default holds, and after one its values stay.
#[tokio::test]
async fn a_file_that_cant_be_trusted_is_unreadable() {
    let (temp, _release) = prepared();
    let elsewhere = temp.root.parent().unwrap().join("elsewhere.yaml");
    std::fs::write(&elsewhere, "runs:\n  at_the_same_time: 2\n").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &temp.settings).unwrap();
    let running = start_runtime(&temp).await;
    let (_app, mut local) = clients(&temp, &running).await;
    let status = runs_settings(&mut local).await;
    assert_eq!(status["runs"]["running_limit"], RUNNING_LIMIT_DEFAULT);
    assert_eq!(
        status["settings"]["problems"],
        json!([{"member": null, "line": null, "reason": "unreadable", "nearest": null, "other": null}])
    );
    assert_eq!(
        status["settings"]["in_force"],
        Value::Null,
        "no good read yet"
    );
    std::fs::remove_file(&temp.settings).unwrap();
    set_limit(&temp, &mut local, 3).await;

    let large = format!(
        "runs:\n  at_the_same_time: 2\n{}",
        "# padding\n".repeat(27_000)
    );
    assert!(large.len() > 256 * 1024);
    let status = temp
        .saved_settings(&mut local, &large, |status| {
            status["settings"]["problems"] != json!([])
        })
        .await;
    assert_eq!(status["runs"]["running_limit"], 3, "the last good read");
    assert_eq!(
        status["settings"]["problems"],
        json!([{"member": null, "line": null, "reason": "too_large", "nearest": null, "other": null}])
    );
    // A file at the limit is read.
    let at_limit = format!(
        "runs:\n  at_the_same_time: 2\n{}",
        "#".repeat(256 * 1024 - "runs:\n  at_the_same_time: 2\n".len())
    );
    assert_eq!(at_limit.len(), 256 * 1024);
    let status = temp
        .saved_settings(&mut local, &at_limit, |status| {
            status["runs"]["running_limit"] == 2
        })
        .await;
    assert_eq!(status["settings"]["problems"], json!([]));
    running.stop().await;
}

/// No decision sets the cap: `decision.running_limit` is no operation on either endpoint.
#[tokio::test]
async fn no_decision_sets_the_cap() {
    let (temp, _release) = prepared();
    let running = start_runtime(&temp).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    for client in [&mut app, &mut local] {
        let refused = client
            .call("decision.running_limit", json!({"running_limit": 8}), None)
            .await;
        assert_eq!(refused.error.unwrap().code, "unknown_operation");
    }
    assert_eq!(
        runs(&mut local).await["running_limit"],
        RUNNING_LIMIT_DEFAULT
    );
    running.stop().await;
}

/// The app changes one line of the file on the approval endpoint (`settings.set`): with no file
/// it writes setup's file with that line, then changes the line in place, and `runtime.status`
/// reports the new value at once. The answer is the line as written.
#[tokio::test]
async fn the_app_changes_one_line_and_the_status_follows() {
    let (temp, _release) = prepared();
    let running = start_runtime(&temp).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    let set = |member: &str, value: Value| json!({"member": member, "value": value});

    let answer = app
        .call("settings.set", set("agent.use", json!("codex")), None)
        .await;
    assert!(answer.ok, "{:?}", answer.error);
    assert_eq!(
        Value::Object(answer.result.unwrap()),
        set("agent.use", json!("codex"))
    );
    let written = std::fs::read_to_string(&temp.settings).unwrap();
    assert!(written.starts_with("# Overcoil settings."), "{written}");
    assert!(written.contains("  use: codex        # or claude-code\n"));
    let status = runs_settings(&mut local).await;
    assert_eq!(status["settings"]["agent"]["use"], "codex");

    for (member, value, read) in [
        ("appearance", json!("light"), "/settings/appearance"),
        ("agent.open_in", json!("app"), "/settings/agent/open_in"),
        (
            "fix_failed_runs.ask_each_time",
            json!(true),
            "/settings/fix_failed_runs/ask_each_time",
        ),
    ] {
        let answer = app
            .call("settings.set", set(member, value.clone()), None)
            .await;
        assert!(answer.ok, "{member}: {:?}", answer.error);
        let status = runs_settings(&mut local).await;
        assert_eq!(status.pointer(read), Some(&value), "{member}");
    }
    let after = std::fs::read_to_string(&temp.settings).unwrap();
    assert_eq!(
        after,
        written
            .replace("appearance: system", "appearance: light")
            .replace("open_in: terminal", "open_in: app")
            .replace("ask_each_time: false", "ask_each_time: true")
    );
    running.stop().await;
}

/// A member outside the allowlist or a value its schema refuses is `invalid_params` at its
/// member; a file the runtime can't change is `settings_file_unwritable` with its reason and is
/// left as it was; and the protocol endpoint serves the operation to nobody.
#[tokio::test]
async fn a_line_the_app_cant_set_is_refused_and_the_file_left() {
    let (temp, _release) = prepared();
    let running = start_runtime(&temp).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    for (params, field) in [
        (
            json!({"member": "runs.at_the_same_time", "value": 8}),
            "/params/member",
        ),
        (
            json!({"member": "agent.terminal", "value": "kitty"}),
            "/params/member",
        ),
        (json!({"value": "dark"}), "/params/member"),
        (
            json!({"member": "appearance", "value": "Dark"}),
            "/params/value",
        ),
        (
            json!({"member": "agent.use", "value": "claude"}),
            "/params/value",
        ),
        (
            json!({"member": "fix_failed_runs.ask_each_time", "value": "yes"}),
            "/params/value",
        ),
        (
            json!({"member": "appearance", "value": "dark", "presence": null}),
            "/params/presence",
        ),
    ] {
        let refused = app.call("settings.set", params.clone(), None).await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "invalid_params", "{params}");
        assert_eq!(error.field.as_deref(), Some(field), "{params}");
    }
    assert!(!temp.settings.exists(), "nothing written");

    temp.write_settings("agent: claude-code\n");
    let refused = app
        .call(
            "settings.set",
            json!({"member": "agent.use", "value": "codex"}),
            None,
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "settings_file_unwritable");
    assert_eq!(
        Value::Object(error.details),
        json!({"reason": "not_a_mapping"})
    );
    assert_eq!(
        std::fs::read_to_string(&temp.settings).unwrap(),
        "agent: claude-code\n"
    );

    let refused = local
        .call(
            "settings.set",
            json!({"member": "appearance", "value": "dark"}),
            None,
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    running.stop().await;
}
