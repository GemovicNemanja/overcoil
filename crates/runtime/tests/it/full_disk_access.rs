//! Full Disk Access over the real socket (`ARCHITECTURE.md` §2.5, decision 0008), with the probe behind
//! the platform interface answering what the test says: the startup check, a change the privacy
//! daemon announces and one a status read finds once the latest check has stood its interval
//! reach `runtime.status` and `doctor`, and a run that names a
//! protected location is refused with `full_disk_access_missing` at its request and again inside
//! its dispatch transaction, while a run outside every protected location runs without the
//! grant. The protected location is a volume that is not mounted, so nothing is read even when
//! the fake says the grant is there.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_protocol::ops::FullDiskAccess;
use overcoil_runtime::access::Recheck;
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::start;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{
    Client, FakeAccess, FakeClock, FakeNotifier, FakeVerifier, NOW_MS, Temp, base_command, variant,
};

/// The base command with its working directory on a volume that is not mounted.
#[cfg(test)]
fn on_a_volume() -> Vec<u8> {
    String::from_utf8(variant(
        "0077",
        "on-a-volume",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    ))
    .unwrap()
    .replace(
        "cwd: /tmp\n",
        &format!(
            "cwd: /Volumes/OvercoilTestNoSuchVolume{}/reports\n",
            std::process::id()
        ),
    )
    .into_bytes()
}

#[cfg(test)]
fn world(policy: Policy) -> Temp {
    let temp = Temp::new();
    let base = temp.write_command("base", &base_command());
    let volume = temp.write_command("on-a-volume", &on_a_volume());
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    for (path, bytes) in [("base.md", &base), ("on-a-volume.md", &volume)] {
        let scope = (policy == Policy::AllowScoped).then_some(Scope::AnyValid);
        temp.admit(&mut store, path, bytes, policy, scope);
    }
    temp
}

#[cfg(test)]
async fn full_disk_access_of(client: &mut Client) -> (Value, Value) {
    let status = client
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    let report = client
        .call(
            "doctor.report",
            json!({"checks": ["runtime.full_disk_access"]}),
            None,
        )
        .await
        .result
        .unwrap();
    (
        status["full_disk_access"].clone(),
        report["findings"][0].clone(),
    )
}

#[tokio::test]
async fn the_startup_check_and_each_announced_change_reach_status_and_doctor() {
    let temp = world(Policy::AllowScoped);
    let access = FakeAccess::answering(FullDiskAccess::Missing);
    // The clock stands still, so the startup check never stands long enough for a status read
    // to check again.
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let mut config = temp.config_with(FakeVerifier::accepting(), clock);
    config.access = Arc::clone(&access) as _;
    let running = start(config).await.unwrap();
    assert!(
        access.checks.load(Ordering::SeqCst) >= 1,
        "the runtime checks at startup"
    );
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    let (state, finding) = full_disk_access_of(&mut client).await;
    assert_eq!(state, "missing");
    assert_eq!(finding["severity"], "error");
    assert_eq!(finding["details"], json!({"state": "missing"}));
    assert_eq!(finding["next_step"]["action"], "grant_full_disk_access");

    // Within the interval, reading the status or the report makes no check: it reports the
    // latest one.
    let checks = access.checks.load(Ordering::SeqCst);
    access.switch(FullDiskAccess::Granted, false);
    assert_eq!(full_disk_access_of(&mut client).await.0, "missing");
    assert_eq!(access.checks.load(Ordering::SeqCst), checks);

    // The privacy daemon's notification makes the runtime check again.
    access.switch(FullDiskAccess::Granted, true);
    let (state, finding) = full_disk_access_of(&mut client).await;
    assert_eq!(state, "granted");
    assert_eq!(finding["severity"], "ok");
    assert_eq!(finding["next_step"], Value::Null);
    running.stop().await;

    // A runtime that can't check reports that none has run.
    let temp = world(Policy::AllowScoped);
    let running = start(temp.config()).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);
    let (state, finding) = full_disk_access_of(&mut client).await;
    assert_eq!(state, "unknown");
    assert_eq!(finding["severity"], "warning");
    running.stop().await;
}

/// A grant switched on while the runtime serves, with no notification from the privacy daemon
/// and no run, reaches `runtime.status` once the latest check has stood the interval, and the
/// change clears the Full Disk Access attention item as a run's check would. Reads within the
/// interval make no check.
#[tokio::test]
async fn a_status_read_checks_again_once_the_latest_check_has_stood_the_interval() {
    let temp = world(Policy::AllowScoped);
    let access = FakeAccess::answering(FullDiskAccess::Missing);
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let mut config = temp.config_with(FakeVerifier::accepting(), Arc::clone(&clock) as _);
    config.access = Arc::clone(&access) as _;
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    let status = client
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["full_disk_access"], "missing");
    assert_eq!(status["attention_items"], 1, "the Full Disk Access item");
    assert_eq!(notifier.items(), ["full-disk-access"]);

    // The person switches Overcoil on; the privacy daemon says nothing.
    access.switch(FullDiskAccess::Granted, false);
    let checks = access.checks.load(Ordering::SeqCst);
    clock
        .0
        .store(NOW_MS + Recheck::STATUS.interval_ms - 1, Ordering::SeqCst);
    for _ in 0..3 {
        let status = client
            .call("runtime.status", json!({}), None)
            .await
            .result
            .unwrap();
        assert_eq!(status["full_disk_access"], "missing");
    }
    assert_eq!(
        access.checks.load(Ordering::SeqCst),
        checks,
        "no check within the interval"
    );

    clock
        .0
        .store(NOW_MS + Recheck::STATUS.interval_ms, Ordering::SeqCst);
    let status = client
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["full_disk_access"], "granted");
    assert_eq!(status["attention_items"], 0, "the grant cleared the item");
    // The report follows the status. (How many checks follow is not counted here: the change
    // also scans the roots again, which checks on its own.)
    let (state, finding) = full_disk_access_of(&mut client).await;
    assert_eq!(state, "granted");
    assert_eq!(finding["severity"], "ok");
    assert_eq!(
        notifier.items(),
        ["full-disk-access"],
        "nothing posted again"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: missing Full Disk Access produces `full_disk_access_missing`, not a generic
/// failure, and nothing starts; a command outside every protected location still runs.
#[tokio::test]
async fn without_the_grant_a_run_on_a_protected_location_is_refused_and_others_run() {
    for found in [FullDiskAccess::Missing, FullDiskAccess::Unknown] {
        let temp = world(Policy::AllowScoped);
        let mut config = temp.config();
        config.access = FakeAccess::answering(found);
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);

        let refused = client
            .call(
                "run.request",
                json!({"command": "on-a-volume", "inputs": {}, "expected_schema_digest": null}),
                Some("volume-1"),
            )
            .await;
        let error = refused.error.expect("the request is refused");
        assert_eq!(error.code, "full_disk_access_missing");
        assert_eq!(error.details["location"], "volumes");
        assert_eq!(error.details["named_by"], "working_directory");
        let run_id = error.details["run_id"].as_str().unwrap().to_owned();
        let run = client.wait_for_run(&run_id).await;
        assert_eq!(run["state"], "rejected");
        assert_eq!(run["rejection"]["code"], "full_disk_access_missing");
        assert_eq!(run["process_outcome"], Value::Null, "nothing spawned");

        let ran = client
            .call(
                "run.request",
                json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
                Some("base-1"),
            )
            .await
            .result
            .unwrap();
        let run = client.wait_for_run(ran["run_id"].as_str().unwrap()).await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
        running.stop().await;
    }
}

/// The dispatch transaction makes its own check rather than trusting the request's: a grant
/// switched off after the request, with no notification, is what the boundary finds, and the
/// check it made is the latest `runtime.status` reports. The run names no protected location, so
/// it still runs. (Which location a refusal names is `tests/it/gates.rs`'s, against a home folder
/// the test owns; the runtime here serves the login user's own, which no test reads.)
#[tokio::test]
async fn the_dispatch_transaction_checks_again_after_the_request() {
    let temp = world(Policy::Confirm);
    let access = FakeAccess::answering(FullDiskAccess::Granted);
    let mut config = temp.config();
    config.access = Arc::clone(&access) as _;
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);

    let requested = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("base-1"),
        )
        .await
        .result
        .unwrap();
    assert_eq!(requested["state"], "awaiting_confirmation");
    let run_id = requested["run_id"].as_str().unwrap().to_owned();

    // No notification: only a check the dispatch makes can see the grant gone.
    access.switch(FullDiskAccess::Missing, false);
    let before = access.checks.load(Ordering::SeqCst);
    let _ = app.confirm_pending(&run_id).await;
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert!(access.checks.load(Ordering::SeqCst) > before);
    let status = client
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["full_disk_access"], "missing");
    running.stop().await;
}

/// The platform's probe checks only inside the helper's bundle: a test binary, like
/// `overcoil serve` in a terminal, is not it, so its probe answers `unknown` without reading the
/// privacy database, and no test run adds a record for the terminal that started it.
#[test]
fn outside_the_helpers_bundle_the_platform_probe_can_not_check() {
    let probe = overcoil_runtime::platform::access_probe();
    assert_eq!(probe.probe(), FullDiskAccess::Unknown);
}

/// With the grant, a run whose working directory is on a volume that is not mounted is refused
/// with `volume_unavailable` at its request and spawns nothing, where it used to reach the spawn
/// and fail there; a scheduled run is blocked with that reason by the same boundary check.
#[tokio::test]
async fn with_the_grant_a_run_on_a_volume_that_is_not_mounted_is_refused() {
    let temp = world(Policy::AllowScoped);
    let mut config = temp.config();
    config.access = FakeAccess::answering(FullDiskAccess::Granted);
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    let refused = client
        .call(
            "run.request",
            json!({"command": "on-a-volume", "inputs": {}, "expected_schema_digest": null}),
            Some("volume-1"),
        )
        .await;
    let error = refused.error.expect("the request is refused");
    assert_eq!(error.code, "volume_unavailable", "{}", error.message);
    assert_eq!(error.details["reason"], "volume_not_mounted");
    assert_eq!(error.details["named_by"], "working_directory");
    assert!(
        !error.message.contains("OvercoilTestNoSuchVolume"),
        "the volume's name is not repeated"
    );
    let run_id = error.details["run_id"].as_str().unwrap().to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "rejected");
    assert_eq!(run["process_outcome"], Value::Null, "nothing spawned");
    running.stop().await;
}
