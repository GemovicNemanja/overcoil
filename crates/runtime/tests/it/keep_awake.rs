//! Keeping the Mac awake while something runs (`spec/policy/decisions.md`, keeping the Mac
//! awake): with the person's setting on, the runtime holds one power assertion from the moment
//! the first run passes its dispatch boundary until the last one ends, and releases it when the
//! setting is turned off, when the runtime drains and when it stops. With the setting off it takes
//! none. The setting is the settings file's `runs.keep_mac_awake`, read at start and on every
//! save, and `runtime.status` and `doctor` report where it stands. The power assertions are a fake that
//! records, so no test holds off the Mac's sleep.

#![cfg(debug_assertions)]

use crate::support;

use std::path::Path;
use std::sync::Arc;

use overcoil_runtime::awake::PowerAssertions;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, FakePower, Temp, outlasting, variant};

const PARALLEL_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0300";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A command that runs until `release` exists, or the file that releases only its own run
    /// ([`release_one`]), [`outlasting`] any test.
    pub fn hold(release: &Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            "while [ ! -e \"$0\" ] && [ ! -e \"$0.$OC_RUN_ID\" ]; do /bin/sleep 0.05; done",
            release.to_string_lossy(),
        ]))
        .unwrap();
        outlasting(variant("0300", "parallel", &argv))
    }

    /// Ends one run of the holding command, which `release` would end with every other.
    pub fn release_one(release: &Path, run_id: &str) {
        std::fs::write(release.with_file_name(format!("release.{run_id}")), b"").unwrap();
    }

    /// The holding command admitted for any valid input, in a fresh support directory, with the
    /// file that releases every run of it.
    pub fn prepared() -> (Temp, std::path::PathBuf) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let release = temp.root.join("release");
        let bytes = hold(&release);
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

    /// Starts the runtime over the fake power assertions.
    pub async fn serve(temp: &Temp, power: &Arc<FakePower>) -> Running {
        let mut config = temp.config();
        config.power = Arc::clone(power) as Arc<dyn PowerAssertions>;
        start(config).await.unwrap()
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

    /// The person or their agent turns the setting on or off in the settings file; the
    /// `keep_awake` `runtime.status` reports once the runtime read it.
    pub async fn set(temp: &Temp, client: &mut Client, on: bool) -> Value {
        let status = temp
            .saved_settings(
                client,
                &format!("runs:\n  keep_mac_awake: {on}\n"),
                |status| status["keep_awake"]["on"] == on,
            )
            .await;
        status["keep_awake"].clone()
    }

    pub async fn request(client: &mut Client, request_id: &str) -> String {
        let response = client
            .call(
                "run.request",
                json!({"command": "parallel", "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{request_id}: {:?}", response.error);
        response.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// `doctor`'s `runtime.keep_awake` finding.
    pub async fn doctor(client: &mut Client) -> Value {
        let response = client
            .call(
                "doctor.report",
                json!({"checks": ["runtime.keep_awake"]}),
                None,
            )
            .await;
        assert!(response.ok, "{:?}", response.error);
        let finding = response.result.unwrap()["findings"][0].clone();
        assert_eq!(finding["check"], "runtime.keep_awake");
        finding
    }

    pub async fn status(client: &mut Client) -> Map<String, Value> {
        let response = client.call("runtime.status", json!({}), None).await;
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn with_the_setting_off_no_run_takes_an_assertion() {
    let (temp, release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (_app, mut local) = clients(&temp, &running).await;
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": false, "holding": false})
    );
    let run = request(&mut local, "off").await;
    local.wait_until_running(&run).await;
    assert_eq!(power.counts(), (0, 0));
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": false, "holding": false})
    );
    std::fs::write(&release, b"").unwrap();
    assert_eq!(local.wait_for_run(&run).await["state"], "succeeded");
    assert_eq!(power.counts(), (0, 0));
    running.stop().await;
}

#[tokio::test]
async fn one_assertion_is_held_from_the_first_run_to_the_last() {
    let (temp, release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    // On with nothing running, nothing is held yet.
    assert_eq!(
        set(&temp, &mut app, true).await,
        json!({"on": true, "holding": false})
    );
    assert_eq!(power.counts(), (0, 0));

    let first = request(&mut local, "first").await;
    local.wait_until_running(&first).await;
    assert_eq!(power.counts(), (1, 1), "the first run takes it");
    let second = request(&mut local, "second").await;
    local.wait_until_running(&second).await;
    assert_eq!(power.counts(), (1, 1), "a second run holds the same one");
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": true, "holding": true})
    );
    let finding = doctor(&mut local).await;
    assert_eq!(finding["severity"], "ok");
    assert_eq!(finding["details"], json!({"on": true, "holding": true}));

    // The first run ends while the second goes on, which keeps it held.
    release_one(&release, &first);
    assert_eq!(local.wait_for_run(&first).await["state"], "succeeded");
    assert_eq!(power.counts(), (1, 1), "the second run still holds it");
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": true, "holding": true})
    );
    // Once the last has ended it is released.
    release_one(&release, &second);
    assert_eq!(local.wait_for_run(&second).await["state"], "succeeded");
    assert_eq!(power.counts(), (1, 0), "the last run's end releases it");
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": true, "holding": false})
    );
    running.stop().await;
}

/// `doctor`'s `runtime.keep_awake` warns only while the setting wants the assertion and it could
/// not be taken, with the reason, and says plainly where the setting stands otherwise.
#[tokio::test]
async fn doctor_warns_while_the_assertion_is_wanted_and_refused() {
    let (temp, release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    let off = doctor(&mut local).await;
    assert_eq!(off["severity"], "ok");
    assert_eq!(
        off["summary"],
        "Overcoil lets this Mac sleep when it is idle unless a command or schedule asks to keep it awake."
    );
    assert_eq!(off["details"], json!({"on": false, "holding": false}));
    set(&temp, &mut app, true).await;
    let idle = doctor(&mut local).await;
    assert_eq!(idle["severity"], "ok");
    assert_eq!(
        idle["summary"],
        "Overcoil keeps this Mac awake by default during runs. No run is keeping it awake now."
    );
    assert_eq!(idle["details"], json!({"on": true, "holding": false}));

    power.refuse(true);
    let refused = request(&mut local, "refused").await;
    local.wait_until_running(&refused).await;
    assert_eq!(power.counts(), (0, 0));
    let warned = doctor(&mut local).await;
    assert_eq!(warned["severity"], "warning");
    assert_eq!(
        warned["summary"],
        format!(
            "Overcoil could not keep this Mac awake while something runs: {}.",
            FakePower::REFUSAL
        )
    );
    assert_eq!(warned["details"], json!({"on": true, "holding": false}));

    // The next change that wants it tries again, and the warning goes once it is held.
    power.refuse(false);
    let taken = request(&mut local, "taken").await;
    local.wait_until_running(&taken).await;
    assert_eq!(power.counts(), (1, 1));
    let holding = doctor(&mut local).await;
    assert_eq!(holding["severity"], "ok");
    assert_eq!(
        holding["summary"],
        "Overcoil is keeping this Mac out of idle sleep while something runs."
    );
    assert_eq!(holding["details"], json!({"on": true, "holding": true}));
    std::fs::write(&release, b"").unwrap();
    assert_eq!(local.wait_for_run(&refused).await["state"], "succeeded");
    assert_eq!(local.wait_for_run(&taken).await["state"], "succeeded");
    assert_eq!(power.counts(), (1, 0));
    running.stop().await;
}

#[tokio::test]
async fn turning_it_off_releases_the_assertion_and_on_again_takes_one() {
    let (temp, release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    let run = request(&mut local, "running").await;
    local.wait_until_running(&run).await;
    assert_eq!(power.counts(), (0, 0));
    // Turned on while a run runs, it is held from the answer on.
    assert_eq!(
        set(&temp, &mut app, true).await,
        json!({"on": true, "holding": true})
    );
    assert_eq!(power.counts(), (1, 1));
    assert_eq!(
        set(&temp, &mut app, false).await,
        json!({"on": false, "holding": false})
    );
    assert_eq!(power.counts(), (1, 0), "turning it off releases it");
    assert_eq!(
        set(&temp, &mut app, true).await,
        json!({"on": true, "holding": true})
    );
    assert_eq!(power.counts(), (2, 1));
    std::fs::write(&release, b"").unwrap();
    assert_eq!(local.wait_for_run(&run).await["state"], "succeeded");
    assert_eq!(power.counts(), (2, 0));
    running.stop().await;
}

#[tokio::test]
async fn a_drain_releases_the_assertion_while_runs_go_on() {
    let (temp, release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    set(&temp, &mut app, true).await;
    let run = request(&mut local, "drained").await;
    local.wait_until_running(&run).await;
    assert_eq!(power.counts(), (1, 1));
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    assert_eq!(power.counts(), (1, 0), "the drain releases it");
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": true, "holding": false})
    );
    // The run goes on, and turning the setting on again takes nothing for a drained runtime.
    assert_eq!(
        set(&temp, &mut app, true).await,
        json!({"on": true, "holding": false})
    );
    std::fs::write(&release, b"").unwrap();
    assert_eq!(local.wait_for_run(&run).await["state"], "succeeded");
    assert_eq!(power.counts(), (1, 0));
    running.stop().await;
}

#[tokio::test]
async fn stopping_the_runtime_releases_the_assertion() {
    let (temp, _release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    set(&temp, &mut app, true).await;
    let run = request(&mut local, "stopped").await;
    local.wait_until_running(&run).await;
    assert_eq!(power.counts(), (1, 1));
    drop((app, local));
    running.stop().await;
    assert_eq!(power.counts(), (1, 0));
}

/// The file is read when the runtime starts, so the setting holds from the first run on.
#[tokio::test]
async fn the_setting_is_read_when_the_runtime_starts() {
    let (temp, release) = prepared();
    temp.write_settings("runs:\n  keep_mac_awake: true\n");
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (_app, mut local) = clients(&temp, &running).await;
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": true, "holding": false})
    );
    let run = request(&mut local, "after-start").await;
    local.wait_until_running(&run).await;
    assert_eq!(power.counts(), (1, 1));
    std::fs::write(&release, b"").unwrap();
    assert_eq!(local.wait_for_run(&run).await["state"], "succeeded");
    running.stop().await;
}

/// No decision sets it: `decision.keep_awake` is no operation on either endpoint, and a value
/// that isn't a boolean in the file is its default, off, with the problem reported.
#[tokio::test]
async fn no_decision_sets_it_and_a_malformed_value_is_off() {
    let (temp, _release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    for client in [&mut app, &mut local] {
        let refused = client
            .call("decision.keep_awake", json!({"on": true}), None)
            .await;
        assert_eq!(refused.error.unwrap().code, "unknown_operation");
    }
    set(&temp, &mut app, true).await;
    let status = temp
        .saved_settings(
            &mut local,
            "runs:\n  keep_mac_awake: \"true\"\n",
            |status| status["keep_awake"]["on"] == false,
        )
        .await;
    assert_eq!(
        status["settings"]["problems"],
        json!([{"member": "runs.keep_mac_awake", "line": 2, "reason": "invalid_value",
                "nearest": null, "other": null}])
    );
    running.stop().await;
}

/// A command's entry decides for its runs over the top level, either way; `runtime.status`'s
/// `on` stays the top level's (`spec/policy/decisions.md`, keeping the Mac awake).
#[tokio::test]
async fn a_commands_entry_decides_whether_its_runs_keep_the_mac_awake() {
    let (temp, release) = prepared();
    let power = Arc::new(FakePower::default());
    let running = serve(&temp, &power).await;
    let (mut app, mut local) = clients(&temp, &running).await;
    let before = status(&mut local).await["settings"]["read"]["number"].as_u64();
    temp.saved_settings(
        &mut app,
        &format!(
            "runs:\n  keep_mac_awake: false\n\ncommands:\n  \"{PARALLEL_ID}\":\n    runs:\n      \
             keep_mac_awake: true\n"
        ),
        |status| {
            status["settings"]["read"]["number"].as_u64() > before
                && status["settings"]["problems"] == json!([])
        },
    )
    .await;
    let first = request(&mut local, "scoped-on").await;
    local.wait_until_running(&first).await;
    assert_eq!(power.counts(), (1, 1), "the command's entry holds it");
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": false, "holding": true})
    );
    assert_eq!(
        doctor(&mut local).await["details"],
        json!({"on":false, "holding":true})
    );
    release_one(&release, &first);
    assert_eq!(local.wait_for_run(&first).await["state"], "succeeded");
    assert_eq!(power.counts(), (1, 0));

    temp.saved_settings(
        &mut app,
        &format!(
            "runs:\n  keep_mac_awake: true\n\ncommands:\n  \"{PARALLEL_ID}\":\n    runs:\n      \
             keep_mac_awake: false\n"
        ),
        |status| status["keep_awake"]["on"] == true,
    )
    .await;
    let second = request(&mut local, "scoped-off").await;
    local.wait_until_running(&second).await;
    assert_eq!(power.counts(), (1, 0), "the command's entry holds nothing");
    assert_eq!(
        status(&mut local).await["keep_awake"],
        json!({"on": true, "holding": false})
    );
    // A live override must settle the one assertion even when the top-level
    // value stays unchanged and the process has not moved.
    let saved = temp.saved_settings(
        &mut app,
        &format!("runs:\n  keep_mac_awake: true\ncommands:\n  \"{PARALLEL_ID}\":\n    runs:\n      keep_mac_awake: true\n"),
        |status| status["keep_awake"]["holding"] == true,
    ).await;
    assert_eq!(saved["settings"]["problems"], json!([]));
    assert_eq!(power.counts(), (2, 1));
    let saved = temp.saved_settings(
        &mut app,
        &format!("runs:\n  keep_mac_awake: true\ncommands:\n  \"{PARALLEL_ID}\":\n    runs:\n      keep_mac_awake: false\n"),
        |status| status["keep_awake"]["holding"] == false,
    ).await;
    assert_eq!(saved["settings"]["problems"], json!([]));
    assert_eq!(power.counts(), (2, 0));
    release_one(&release, &second);
    assert_eq!(local.wait_for_run(&second).await["state"], "succeeded");
    running.stop().await;
}
