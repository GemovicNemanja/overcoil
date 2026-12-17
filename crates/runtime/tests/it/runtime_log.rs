//! The runtime log over the real sockets (`spec/storage/runtime-log.md`, decision 0038): a
//! runtime writes its start, its stop, a store it created, a refused second start, a broken
//! frame and each problem it recorded, pointing at the problem by its ID; no entry holds a secret
//! slot's value, an argument, an environment variable or a run's output; `log.read` serves the
//! entries under `diagnostics.read` with its filters and refuses what its schema refuses; a
//! watch the platform refuses and a keychain item a removal left are logged by kind alone, never
//! with the platform's text or the slot's name; and a log that can't be written stops no run.
//!
//! The secret is a fake value in a fake slot of the in-memory keychain, as every secrets test
//! uses, and its absence is proved by reading every byte of the log.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::FullDiskAccess;
use overcoil_runtime::access::AccessProbe;
use overcoil_runtime::clock::SystemClock;
use overcoil_runtime::runtime_log::RuntimeLog;
use overcoil_runtime::serve::{StartError, start};
use overcoil_runtime::watching::{RootWatcher, Sink, Watch};
use overcoil_store::invocation::Scope;
use overcoil_store::keys::SecretFailure;
use overcoil_store::policy::{Policy, SecretGrant};
use serde_json::{Map, Value, json};
use support::{Client, Temp, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE: &str = "fake-secret-log-3c91e07a";
    pub const SLOT: &str = "fake_log_slot";
    pub const ARGUMENT: &str = "argument-marker-8d24f1";
    pub const ENV_NAME: &str = "MARKER_VARIABLE_B7";
    pub const ENV_VALUE: &str = "environment-marker-60ae2c";
    pub const OUTPUT: &str = "output-marker-f3a915";
    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7a10";
    pub const NAME: &str = "log-marker-command";
    /// What the refusing platform watches say, a path and a fake secret among it.
    pub const REFUSAL: &str = "/Users/someone/fake-secret-watch-5e17 is not watched";

    /// A file-system watcher whose every watch the platform refuses with [`REFUSAL`].
    pub struct RefusingWatcher;

    impl RootWatcher for RefusingWatcher {
        fn watch(&self, _paths: &[PathBuf], _sink: Sink) -> Result<Box<dyn Watch>, String> {
            Err(REFUSAL.to_owned())
        }
    }

    /// A Full Disk Access probe that can't check, as the default one, and whose watch the
    /// platform refuses with [`REFUSAL`].
    pub struct RefusingAccess;

    impl AccessProbe for RefusingAccess {
        fn probe(&self) -> FullDiskAccess {
            FullDiskAccess::Unknown
        }

        fn watch(&self, _on_change: Box<dyn Fn() + Send + Sync>) -> Result<(), String> {
            Err(REFUSAL.to_owned())
        }
    }

    /// The test's configuration with both refusing watches.
    pub fn refusing(temp: &Temp) -> overcoil_runtime::serve::Config {
        let mut config = temp.config();
        config.watcher = Arc::new(RefusingWatcher);
        config.access = Arc::new(RefusingAccess);
        config
    }

    /// Deletes the secret saved under `slot` as the app does after the person's Touch ID.
    pub async fn remove(app: &mut Client, slot: &str) -> Map<String, Value> {
        let issued = ok(app
            .call(
                "decision.challenge",
                json!({"secret_remove": {"slot": slot}}),
                None,
            )
            .await);
        ok(app
            .call(
                "decision.secret_remove",
                json!({"slot": slot, "presence": support::answering(&issued["challenge"])}),
                None,
            )
            .await)
    }

    /// A command that prints its secret, its argument, its environment value and a marker to
    /// both streams, then fails with exit code 3, so its run records a `run_failed` problem.
    pub fn command() -> Vec<u8> {
        let script = format!(
            r#"printf '{OUTPUT}:%s:%s:%s' "$SERVICE_TOKEN" "$1" "${ENV_NAME}"; printf '{OUTPUT}:%s' "$SERVICE_TOKEN" >&2; exit 3"#
        );
        let argv =
            serde_json::to_string(&json!(["/bin/sh", "-c", script, "sh", ARGUMENT])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{COMMAND_ID}\"\nname: {NAME}\ntitle: Log marker\n\
             risk: low\ncwd: /tmp\ntimeout_seconds: 30\nenv:\n  SERVICE_TOKEN: {{secret: {SLOT}}}\n  {ENV_NAME}: {ENV_VALUE}\n\
             ---\n\n# Log marker\n\nPrints markers.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// The command admitted to run unprompted, granting `SLOT` to `SERVICE_TOKEN`.
    pub fn admitted(temp: &Temp) {
        let bytes = temp.write_command(NAME, &command());
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit_granting(
            &mut store,
            &format!("{NAME}.md"),
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
            vec![SecretGrant {
                slot: SLOT.to_owned(),
                variable: "SERVICE_TOKEN".to_owned(),
            }],
        );
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub async fn run(local: &mut Client, request_id: &str) -> Map<String, Value> {
        let requested = ok(local
            .call(
                "run.request",
                json!({"command": NAME, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await);
        let run_id = requested["run_id"].as_str().unwrap().to_owned();
        local.wait_for_run(&run_id).await
    }

    /// Saves `value` under `slot` as the app does after the person's Touch ID.
    pub async fn set(app: &mut Client, slot: &str, value: &str) {
        let issued = ok(app
            .call(
                "decision.challenge",
                json!({"secret_set": {"slot": slot}}),
                None,
            )
            .await);
        ok(app
            .call(
                "decision.secret_set",
                json!({"slot": slot, "value": value, "presence": support::answering(&issued["challenge"])}),
                None,
            )
            .await);
    }

    /// Every byte of every kept file of the log in `dir`.
    pub fn log_text(dir: &Path) -> String {
        let mut text = String::new();
        for name in ["runtime.log.2", "runtime.log.1", "runtime.log"] {
            if let Ok(bytes) = fs::read(dir.join(name)) {
                text.push_str(&String::from_utf8(bytes).unwrap());
            }
        }
        text
    }

    /// Every entry of the log in `dir`, oldest first.
    pub fn entries(dir: &Path) -> Vec<Value> {
        log_text(dir)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub fn events(entries: &[Value]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| entry["event"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Enrolls a principal of the Raycast kind with its kind's proposed set, and answers its
    /// credential.
    pub fn enroll_raycast(
        store: &mut overcoil_store::open::Store,
    ) -> overcoil_protocol::credential::Credential {
        use overcoil_protocol::capabilities;
        use overcoil_protocol::ops::ClientKind;
        use overcoil_store::policy::{ClientEnrollment, Payload};
        use overcoil_store::runs::PrincipalRow;
        const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7rc";
        const ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7rc";
        const KEY: [u8; 32] = [9; 32];
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PRINCIPAL.to_owned(),
                name: "raycast".to_owned(),
                kind: ClientKind::Raycast,
                display_name: "Raycast".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: KEY,
                created_at: support::NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: capabilities::proposed(ClientKind::Raycast).unwrap(),
                    client_kind: ClientKind::Raycast,
                    enrollment_id: ENROLLMENT.to_owned(),
                    name: "raycast".to_owned(),
                    principal_id: PRINCIPAL.to_owned(),
                    writable_roots: Vec::new(),
                }),
                support::NOW_MS,
            )
            .unwrap();
        overcoil_protocol::credential::Credential {
            overcoil_credential: 1,
            principal_id: PRINCIPAL.to_owned(),
            name: "raycast".to_owned(),
            key: overcoil_runtime::base64::encode_url(&KEY),
            enrollment_id: ENROLLMENT.to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        }
    }
}

use helpers::*;

/// The secrets invariant for the log: a run that received a secret slot's value, an argument and
/// an environment value, and printed all three, records its problems in the log by ID and code
/// alone. The platform refuses the runtime's watches with text that holds a path and a fake
/// secret, and the keychain refuses to delete the slot's item when the person removes it; each is
/// logged by its kind alone. No byte of the log holds the value, the argument, the environment
/// variable's name or value, the output, the command's name or ID, a run's ID, the slot's name
/// or the platform's text; every problem the runtime recorded is logged once with its ID and code.
#[tokio::test]
async fn the_log_points_at_problems_and_holds_no_secret_argument_environment_or_output() {
    let temp = Temp::new();
    admitted(&temp);
    let running = start(refusing(&temp)).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    // Refused before the slot holds a value, then failed with exit code 3 once it does.
    let refused = run(&mut local, "log-1").await;
    assert_eq!(refused["state"], "rejected", "{refused:?}");
    set(&mut app, SLOT, FAKE).await;
    let failed = run(&mut local, "log-2").await;
    assert_eq!(failed["state"], "failed", "{failed:?}");
    let failed_id = failed["run_id"].as_str().unwrap().to_owned();
    let refused_id = refused["run_id"].as_str().unwrap().to_owned();

    let problems = ok(local
        .call("problem.list", json!({"state": "all"}), None)
        .await);
    let mut recorded: Vec<(String, String)> = problems["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|problem| {
            let code = problem["code"]
                .as_str()
                .or_else(|| problem["reason"].as_str())
                .unwrap()
                .to_owned();
            (problem["problem_id"].as_str().unwrap().to_owned(), code)
        })
        .collect();
    recorded.sort();
    assert_eq!(recorded.len(), 2, "{problems:?}");

    // `log.read` serves what the file holds.
    let served = ok(local
        .call("log.read", json!({"events": ["problem_recorded"]}), None)
        .await);
    // The keychain refuses to delete the item, so the removal leaves it.
    temp.keys.set_secret_failure(Some(SecretFailure::Locked));
    remove(&mut app, SLOT).await;
    temp.keys.set_secret_failure(None);
    running.stop().await;

    let dir = temp.support.join("logs");
    let text = log_text(&dir);
    for needle in [
        FAKE,
        ARGUMENT,
        ENV_NAME,
        ENV_VALUE,
        OUTPUT,
        NAME,
        COMMAND_ID,
        &failed_id,
        &refused_id,
        "SERVICE_TOKEN",
        "/bin/sh",
        SLOT,
        REFUSAL,
        "someone",
        "fake-secret-watch",
    ] {
        assert!(!text.contains(needle), "the log holds {needle}:\n{text}");
    }
    let all = entries(&dir);
    let names = events(&all);
    // The test opened the store before the runtime, so the runtime found it current; only the
    // watches its start couldn't make come before it served.
    let started = names
        .iter()
        .position(|name| name == "runtime_started")
        .unwrap();
    assert!(
        names[..started].iter().all(|name| name == "watch_failed"),
        "{names:?}"
    );
    assert!(!names.contains(&"store_created".to_owned()), "{names:?}");
    assert_eq!(
        &names[names.len() - 2..],
        ["runtime_stopping", "runtime_stopped"]
    );
    let mut logged: Vec<(String, String)> = all
        .iter()
        .filter(|entry| entry["event"] == "problem_recorded")
        .map(|entry| {
            assert_eq!(entry["level"], "warning");
            (
                entry["ids"]["problem_id"].as_str().unwrap().to_owned(),
                entry["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    logged.sort();
    assert_eq!(logged, recorded, "each problem once, with its code");
    assert!(
        logged.iter().any(|(_, code)| code == "secret_unavailable"),
        "{logged:?}"
    );
    assert!(
        logged.iter().any(|(_, code)| code == "failed"),
        "{logged:?}"
    );
    // Each refusal is logged by its kind, with no code and nothing of the platform's text.
    let failures: Vec<&Value> = all
        .iter()
        .filter(|entry| {
            ["watch_failed", "keychain_item_left"].contains(&entry["event"].as_str().unwrap())
        })
        .collect();
    for (event, sentence) in [
        (
            "watch_failed",
            "The registered roots aren\u{2019}t watched, so changes are found only at the runtime\u{2019}s checks.",
        ),
        (
            "watch_failed",
            "Full Disk Access changes aren\u{2019}t watched; the grant is still checked before every run.",
        ),
        (
            "keychain_item_left",
            "The keychain item of a removed secret slot was left in the keychain.",
        ),
    ] {
        let found = failures
            .iter()
            .find(|entry| entry["event"] == event && entry["message"] == sentence)
            .unwrap_or_else(|| panic!("no {event}: {failures:?}"));
        assert_eq!(found["level"], "warning");
        assert_eq!(found["code"], Value::Null);
        assert_eq!(found["ids"], json!({}));
    }
    let served: Vec<Value> = served["entries"].as_array().unwrap().clone();
    assert_eq!(served.len(), 2, "{served:?}");
    assert!(
        served
            .iter()
            .all(|entry| all.contains(entry) && entry["event"] == "problem_recorded")
    );
    // Every line is an entry of the schema's shape, with the runtime's apostrophe.
    for entry in &all {
        let members: Vec<&String> = entry.as_object().unwrap().keys().collect();
        assert_eq!(
            members,
            ["at", "code", "event", "ids", "level", "message"],
            "{entry}"
        );
        let message = entry["message"].as_str().unwrap();
        assert!(
            overcoil_fixtures::words::straight_apostrophe(message).is_none(),
            "{message}"
        );
    }
}

/// A second runtime on the same support directory logs its refused start, and a frame that
/// breaks the framing logs the session's failure, naming the endpoint.
#[tokio::test]
async fn a_refused_start_and_a_broken_frame_are_logged() {
    let temp = Temp::new();
    let running = start_runtime(&temp).await;
    let second = start(temp.config()).await;
    assert!(
        matches!(second, Err(StartError::AlreadyRunning)),
        "{second:?}"
    );

    let mut broken = Client::connect(&running.protocol_socket()).await;
    broken.send_bytes(&[0xff, 0xff, 0xff, 0xff, b'{']).await;
    let _ = broken.next_object().await;

    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let served = ok(local
        .call(
            "log.read",
            json!({"events": ["runtime_start_failed", "session_failed"]}),
            None,
        )
        .await);
    running.stop().await;
    let entries = served["entries"].as_array().unwrap();
    let failed = entries
        .iter()
        .find(|entry| entry["event"] == "runtime_start_failed")
        .unwrap();
    assert_eq!(failed["code"], "runtime_already_running");
    assert_eq!(failed["level"], "warning");
    let session = entries
        .iter()
        .find(|entry| entry["event"] == "session_failed")
        .unwrap();
    assert_eq!(session["code"], "invalid_frame");
    assert!(
        session["message"]
            .as_str()
            .unwrap()
            .contains("protocol endpoint"),
        "{session}"
    );
}

/// `log.read` keeps the newest entries asked for, by level and since an instant, and refuses a
/// count out of range, an empty or repeated event list and a time that isn't one. A principal
/// without `diagnostics.read` is refused.
#[tokio::test]
async fn log_read_filters_and_refuses_what_its_schema_refuses() {
    let temp = Temp::new();
    let running = start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);

    let newest = ok(local.call("log.read", json!({"lines": 1}), None).await);
    let entries = newest["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["event"], "runtime_started");
    assert_eq!(newest["truncated"], true, "store_created came first");
    let errors = ok(local
        .call("log.read", json!({"min_level": "error"}), None)
        .await);
    assert_eq!(errors["entries"], json!([]));
    assert_eq!(errors["truncated"], false);
    let later = ok(local
        .call("log.read", json!({"since": "2999-01-01T00:00:00Z"}), None)
        .await);
    assert_eq!(later["entries"], json!([]));

    for (params, field) in [
        (json!({"lines": 0}), "/params/lines"),
        (json!({"lines": 1001}), "/params/lines"),
        (json!({"events": []}), "/params/events"),
        (json!({"events": ["panic", "panic"]}), "/params/events"),
        (json!({"since": "yesterday"}), "/params/since"),
    ] {
        let refused = local.call("log.read", params.clone(), None).await;
        let error = refused.error.as_ref().expect("a refusal");
        assert_eq!(error.code, "invalid_params", "{params}");
        assert_eq!(error.field.as_deref(), Some(field), "{params}");
    }
    let unknown = local
        .call("log.read", json!({"min_level": "debug"}), None)
        .await;
    assert_eq!(unknown.error.unwrap().code, "invalid_params");

    // The Raycast kind holds no `diagnostics.read`.
    running.stop().await;
    let mut store = temp.open_store();
    let raycast = enroll_raycast(&mut store);
    drop(store);
    let running = start_runtime(&temp).await;
    let mut button = Client::connect(&running.protocol_socket()).await;
    assert!(button.authenticate(&raycast).await.ok);
    let denied = button.call("log.read", json!({}), None).await;
    let error = denied.error.unwrap();
    assert_eq!(error.code, "capability_denied");
    assert_eq!(error.details["capability"], "diagnostics.read");
    running.stop().await;
}

/// A log whose folder can't be created drops every entry, the failures of refused watches among
/// them, and the runtime starts, runs a command and stops as it would with one; `log.read` then
/// reads nothing.
#[tokio::test]
async fn a_log_that_cant_be_written_stops_no_run() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &support::base_command());
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    temp.admit(
        &mut store,
        "base.md",
        &bytes,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    drop(store);
    // A file holds the folder's place, so no entry can be written.
    let blocked = temp.root.parent().unwrap().join("not-a-folder");
    fs::write(&blocked, b"a file").unwrap();
    let mut config = refusing(&temp);
    config.log = RuntimeLog::open(blocked.join("logs"), Arc::new(SystemClock));
    let running = start(config).await.unwrap();
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let requested = ok(local
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "logged"}, "expected_schema_digest": null}),
            Some("blocked-1"),
        )
        .await);
    let ended = local
        .wait_for_run(requested["run_id"].as_str().unwrap())
        .await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let read = ok(local.call("log.read", json!({}), None).await);
    assert_eq!(read["entries"], json!([]));
    running.stop().await;
    assert_eq!(fs::read(&blocked).unwrap(), b"a file");
}
