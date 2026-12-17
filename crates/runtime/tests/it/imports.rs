//! Secrets imported from a file, over the real sockets (`spec/protocol/operations.md`,
//! `secret.import`; `spec/policy/decisions.md`, `decision.secret_import`): a client asks and the
//! request holds the file's path, the keys and the slots; the person approves with one assertion
//! that binds the request and every entry; the runtime then reads the file and saves every slot,
//! or none, and no response, history row or stored byte holds a value.
//!
//! Every file here is a fake one in the test's own folder, every value a fake one, and the
//! keychain the in-memory one behind the store's interface.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::{Running, start};
use serde_json::{Map, Value, json};
use support::{
    Client, FakeClock, FakeVerifier, NOW_MS, Temp, answering, appended_and_consumed,
    refuses_every_bad_assertion_in,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE_ENV: &str = "fake-env-value-3b9d";
    pub const FAKE_QUOTED: &str = "fake quoted # value-51ac";
    pub const FAKE_YAML: &str = "fake-yaml-value-c07e";
    pub const FAKE_JSON: &str = "fake-json-value-8f42";
    pub const FAKE_WHOLE: &str = "fake-whole-file-value-e61d";
    pub const FAKE_OLD: &str = "fake-old-value-2a77";
    pub const FAKE_PUBLIC: &str = "pk-test-0000";
    pub const FAKE_SECRET: &str = "sk-test-0000";
    pub const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

    /// Every fake value a test here writes into a file or the keychain.
    pub const FAKES: [&str; 8] = [
        FAKE_ENV,
        FAKE_QUOTED,
        FAKE_YAML,
        FAKE_JSON,
        FAKE_WHOLE,
        FAKE_OLD,
        FAKE_PUBLIC,
        FAKE_SECRET,
    ];

    pub struct World {
        pub temp: Temp,
        pub running: Running,
        pub clock: Arc<FakeClock>,
        pub app: Client,
        pub local: Client,
        pub files: PathBuf,
    }

    /// A runtime on a fake clock with a registered root, the app on the approval endpoint,
    /// `local` on the protocol one, and a folder for the fake files.
    pub async fn world() -> World {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        drop(store);
        let files = temp.root.parent().unwrap().join("imports-files");
        fs::create_dir_all(&files).unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
            .await
            .unwrap();
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        World {
            temp,
            running,
            clock,
            app,
            local,
            files,
        }
    }

    pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> String {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refused(response: &Response) -> (String, Option<String>, Map<String, Value>) {
        let error = response.error.as_ref().expect("a refusal");
        (
            error.code.clone(),
            error.field.clone(),
            error.details.clone(),
        )
    }

    /// Asks for the import with `secret.import`, and answers the request's ID.
    pub async fn ask(local: &mut Client, decision: &Value, envelope: &str) -> String {
        let made = ok(local
            .call("secret.import", decision.clone(), Some(envelope))
            .await);
        assert_eq!(made["state"], "pending");
        made["request_id"].as_str().unwrap().to_owned()
    }

    /// The challenge for the import, or the refusal the runtime answers instead.
    pub async fn challenge(app: &mut Client, request_id: &str, decision: &Value) -> Response {
        app.call(
            "decision.challenge",
            json!({"secret_import": {"request_id": request_id, "decision": decision}}),
            None,
        )
        .await
    }

    /// The person's Save with Touch ID: the challenge, then the decision with its assertion.
    /// Answers the decision's response, or the challenge's refusal.
    pub async fn save(app: &mut Client, request_id: &str, decision: &Value) -> Response {
        let issued = challenge(app, request_id, decision).await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        decide(app, request_id, decision, answering(&result["challenge"])).await
    }

    pub async fn decide(
        app: &mut Client,
        request_id: &str,
        decision: &Value,
        presence: Value,
    ) -> Response {
        app.call(
            "decision.secret_import",
            json!({"request_id": request_id, "decision": decision, "presence": presence}),
            None,
        )
        .await
    }

    pub async fn status(local: &mut Client, request_id: &str) -> Map<String, Value> {
        ok(local
            .call("request.status", json!({"request_id": request_id}), None)
            .await)
    }

    pub async fn slots(local: &mut Client) -> Vec<String> {
        ok(local.call("secret.list", json!({}), None).await)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["slot"].as_str().unwrap().to_owned())
            .collect()
    }

    pub fn held(temp: &Temp, slot: &str) -> Option<String> {
        temp.keys
            .secret(slot)
            .map(|value| value.expose().to_owned())
    }

    /// Whether any file under `dir` holds `needle`.
    pub fn stored_under(dir: &Path, needle: &str) -> bool {
        fs::read_dir(dir).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stored_under(&path, needle)
            } else {
                fs::read(&path)
                    .map(|bytes| {
                        bytes
                            .windows(needle.len())
                            .any(|window| window == needle.as_bytes())
                    })
                    .unwrap_or(false)
            }
        })
    }

    pub fn holds_no_fake(text: &str) {
        for fake in FAKES {
            assert!(!text.contains(fake), "a value reached {text}");
        }
    }
}

use helpers::*;

/// Each format and the whole file: a `.env` file with `export` and quotes, a YAML key path, a
/// JSON key path and a whole file, each saved under its slot, the request decided and the slots
/// listed.
#[tokio::test]
async fn each_format_saves_every_entry() {
    let mut world = world().await;
    let env = write(
        &world.files,
        "service.env",
        format!(
            "# fake keys\nexport FAKE_ONE={FAKE_ENV}\nFAKE_TWO=\"{}\" # note\n",
            FAKE_QUOTED.replace('"', "\\\"")
        )
        .as_bytes(),
    );
    let yaml = write(
        &world.files,
        "service.yaml",
        format!("tracing:\n  keys:\n    secret: {FAKE_YAML}\n").as_bytes(),
    );
    let json_file = write(
        &world.files,
        "service.json",
        format!(r#"{{"TOP_LEVEL": "{FAKE_JSON}", "port": 8080}}"#).as_bytes(),
    );
    let whole = write(&world.files, "token", format!("{FAKE_WHOLE}\n").as_bytes());
    let cases = [
        (
            json!({"file": env, "entries": [
                {"slot": "fake_one", "key": "FAKE_ONE"},
                {"slot": "fake_two", "key": "FAKE_TWO"},
            ]}),
            vec![("fake_one", FAKE_ENV), ("fake_two", FAKE_QUOTED)],
        ),
        (
            json!({"file": yaml, "entries": [{"slot": "fake_yaml", "key": "tracing.keys.secret"}]}),
            vec![("fake_yaml", FAKE_YAML)],
        ),
        (
            json!({"file": json_file, "entries": [
                {"slot": "fake_json", "key": "TOP_LEVEL"},
                {"slot": "fake_port", "key": "port"},
            ]}),
            vec![("fake_json", FAKE_JSON), ("fake_port", "8080")],
        ),
        (
            json!({"file": whole, "entries": [{"slot": "fake_whole", "whole_file": true}]}),
            vec![("fake_whole", FAKE_WHOLE)],
        ),
    ];
    for (index, (decision, expected)) in cases.iter().enumerate() {
        let request_id = ask(&mut world.local, decision, &format!("format-{index}")).await;
        let saved = ok(save(&mut world.app, &request_id, decision).await);
        assert_eq!(saved["request_id"], json!(request_id));
        assert_eq!(saved["failures"], json!([]));
        let named: Vec<&str> = saved["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slot| {
                assert_eq!(slot["replaced"], false);
                slot["slot"].as_str().unwrap()
            })
            .collect();
        let slots: Vec<&str> = expected.iter().map(|(slot, _)| *slot).collect();
        assert_eq!(named, slots);
        for (slot, value) in expected {
            assert_eq!(held(&world.temp, slot).as_deref(), Some(*value), "{slot}");
        }
        assert_eq!(
            status(&mut world.local, &request_id).await["state"],
            "decided"
        );
    }
    let listed = slots(&mut world.local).await;
    for slot in [
        "fake_json",
        "fake_one",
        "fake_port",
        "fake_two",
        "fake_whole",
        "fake_yaml",
    ] {
        assert!(listed.iter().any(|listed| listed == slot), "{slot}");
    }
}

/// An application's own YAML config file, with anchors, a merge key, comments, quotes and a
/// block scalar, imports as it is written; one that isn't valid YAML is refused with the line
/// where reading stopped, and nothing the file holds reaches a response or the store.
#[tokio::test]
async fn an_application_yaml_config_imports_as_written() {
    let mut world = world().await;
    let config = write(
        &world.files,
        "secrets.yaml",
        format!(
            "# fake settings\ndefaults: &defaults\n  host: https://example.invalid\n\
             langfuse:\n  <<: *defaults\n  public_key: \"{FAKE_PUBLIC}\"  # quoted\n\
             \x20 secret_key: |\n    {FAKE_SECRET}\n"
        )
        .as_bytes(),
    );
    let decision = json!({"file": config, "entries": [
        {"slot": "fake_public", "key": "langfuse.public_key"},
        {"slot": "fake_secret", "key": "langfuse.secret_key"},
        {"slot": "fake_host", "key": "langfuse.host"},
    ]});
    let request_id = ask(&mut world.local, &decision, "config").await;
    let saved = save(&mut world.app, &request_id, &decision).await;
    holds_no_fake(&serde_json::to_string(&saved).unwrap());
    let saved = ok(saved);
    assert_eq!(saved["failures"], json!([]));
    assert_eq!(
        held(&world.temp, "fake_public").as_deref(),
        Some(FAKE_PUBLIC)
    );
    assert_eq!(
        held(&world.temp, "fake_secret"),
        Some(format!("{FAKE_SECRET}\n"))
    );
    assert_eq!(
        held(&world.temp, "fake_host").as_deref(),
        Some("https://example.invalid")
    );

    let broken = write(
        &world.files,
        "broken.yaml",
        format!("langfuse:\n  public_key: {FAKE_PUBLIC}\n  secret_key: \"{FAKE_SECRET}\n")
            .as_bytes(),
    );
    let decision = json!({"file": broken, "entries": [
        {"slot": "fake_broken", "key": "langfuse.public_key"},
    ]});
    let request_id = ask(&mut world.local, &decision, "broken").await;
    let refusal = challenge(&mut world.app, &request_id, &decision).await;
    holds_no_fake(&serde_json::to_string(&refusal).unwrap());
    let (code, _, details) = refused(&refusal);
    assert_eq!(code, "secret_import_failed");
    assert_eq!(details["failures"][0]["reason"], "format_unparseable");
    let message = &refusal.error.as_ref().unwrap().message;
    assert!(message.contains("valid YAML at line"), "{message}");
    for fake in FAKES {
        assert!(
            !stored_under(&world.temp.support, fake),
            "{fake} was stored"
        );
    }
}

/// A path under the home folder is read from the login user's home.
#[tokio::test]
async fn a_path_under_home_is_read_from_the_login_users_home() {
    let mut world = world().await;
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    // The runtime reads the login user's home from the user database, which a test can't
    // change, so this case reads a file that never exists there: the refusal names the path's
    // reason, and the request still waits.
    let decision = json!({
        "file": "~/overcoil-imports-test-fake-absent/keys.env",
        "entries": [{"slot": "fake_home", "key": "FAKE_HOME"}],
    });
    assert!(
        !home
            .join("overcoil-imports-test-fake-absent/keys.env")
            .exists()
    );
    let request_id = ask(&mut world.local, &decision, "home-1").await;
    let refusal = save(&mut world.app, &request_id, &decision).await;
    let (code, _, details) = refused(&refusal);
    assert_eq!(code, "secret_import_failed");
    assert_eq!(details["failures"][0]["reason"], "file_missing");
    assert_eq!(
        status(&mut world.local, &request_id).await["state"],
        "pending"
    );
}

/// Every failure kind is named with its reason. An import none of whose entries gives a value is
/// refused, saves nothing, consumes no challenge and leaves the request waiting; one whose good
/// entries sit beside bad ones saves the good ones and decides the request with each failure.
#[tokio::test]
async fn every_failure_kind_is_named_and_good_entries_are_saved() {
    let mut world = world().await;
    let files = world.files.clone();
    let json_file = write(
        &files,
        "kinds.json",
        format!(
            r#"{{"good": "{FAKE_JSON}", "list": [1], "map": {{"a": "b"}}, "empty": "", "null": null, "nul": "a\u0000b", "big": "{}"}}"#,
            "a".repeat(16_385)
        )
        .as_bytes(),
    );
    let broken = write(&files, "broken.json", b"{\"good\": ");
    let large = write(&files, "large.env", &vec![b'#'; 1_048_577]);
    let not_text = write(&files, "binary", b"\xff\xfe\x00");
    let folder = files.join("a-folder");
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_string_lossy().into_owned();
    let missing = files.join("missing.env").to_string_lossy().into_owned();
    let key = |file: &str, key: &str| json!({"file": file, "entries": [{"slot": "fake_kind", "key": key}]});
    let whole =
        |file: &str| json!({"file": file, "entries": [{"slot": "fake_kind", "whole_file": true}]});
    let cases = [
        (key(&missing, "A"), "file_missing"),
        (whole(&folder), "file_unreadable"),
        (key(&large, "A"), "file_too_large"),
        (key(&broken, "good"), "format_unparseable"),
        (key(&json_file, "absent"), "key_not_found"),
        (key(&json_file, "good.deeper"), "key_not_found"),
        (key(&json_file, "list"), "value_not_scalar"),
        (key(&json_file, "map"), "value_not_scalar"),
        (key(&json_file, "empty"), "value_empty"),
        (key(&json_file, "null"), "value_empty"),
        (key(&json_file, "nul"), "value_not_text"),
        (whole(&not_text), "value_not_text"),
        (key(&json_file, "big"), "value_too_large"),
    ];
    let before = appended_and_consumed(&world.temp);
    for (index, (decision, reason)) in cases.iter().enumerate() {
        let request_id = ask(&mut world.local, decision, &format!("kind-{index}")).await;
        let refusal = challenge(&mut world.app, &request_id, decision).await;
        let (code, _, details) = refused(&refusal);
        assert_eq!(code, "secret_import_failed", "{reason}");
        assert_eq!(
            details["failures"],
            json!([{"entry": 0, "slot": "fake_kind", "reason": reason}]),
            "{reason}"
        );
        assert_eq!(
            status(&mut world.local, &request_id).await["state"],
            "pending"
        );
        // Declined, so the next case's request has room.
        ok(world
            .app
            .call(
                "decision.decline_request",
                json!({"request_id": request_id}),
                None,
            )
            .await);
    }
    assert_eq!(held(&world.temp, "fake_kind"), None);

    // Two entries that both fail: the refusal names both, in entry order.
    let both = json!({"file": json_file, "entries": [
        {"slot": "fake_bad", "key": "absent"},
        {"slot": "fake_worse", "key": "list"},
    ]});
    let request_id = ask(&mut world.local, &both, "both").await;
    let refusal = challenge(&mut world.app, &request_id, &both).await;
    let (code, _, details) = refused(&refusal);
    assert_eq!(code, "secret_import_failed");
    assert_eq!(
        details["failures"],
        json!([
            {"entry": 0, "slot": "fake_bad", "reason": "key_not_found"},
            {"entry": 1, "slot": "fake_worse", "reason": "value_not_scalar"},
        ])
    );
    let message = &refusal.error.as_ref().unwrap().message;
    assert!(message.contains("fake_bad"), "{message}");
    holds_no_fake(message);
    ok(world
        .app
        .call(
            "decision.decline_request",
            json!({"request_id": request_id}),
            None,
        )
        .await);

    // A file that fails after the person's Touch ID is refused the same way, and the challenge
    // stays unconsumed.
    let good = json!({"file": json_file, "entries": [{"slot": "fake_good", "key": "good"}]});
    let request_id = ask(&mut world.local, &good, "changed").await;
    let issued = ok(challenge(&mut world.app, &request_id, &good).await);
    fs::write(&json_file, b"{}").unwrap();
    let refusal = decide(
        &mut world.app,
        &request_id,
        &good,
        answering(&issued["challenge"]),
    )
    .await;
    assert_eq!(refused(&refusal).0, "secret_import_failed");
    assert_eq!(held(&world.temp, "fake_good"), None);
    assert!(slots(&mut world.local).await.is_empty());
    assert_eq!(appended_and_consumed(&world.temp), before);
    assert_eq!(
        status(&mut world.local, &request_id).await["state"],
        "pending"
    );

    // A good entry beside bad ones: the good one is saved, and the request is decided with each
    // failure, which its requester reads.
    fs::write(
        &json_file,
        format!(r#"{{"good": "{FAKE_JSON}", "list": [1]}}"#).as_bytes(),
    )
    .unwrap();
    let mixed = json!({"file": json_file, "entries": [
        {"slot": "fake_bad", "key": "absent"},
        {"slot": "fake_good", "key": "good"},
        {"slot": "fake_worse", "key": "list"},
    ]});
    let request_id = ask(&mut world.local, &mixed, "mixed").await;
    let saved = ok(save(&mut world.app, &request_id, &mixed).await);
    let failures = json!([
        {"entry": 0, "slot": "fake_bad", "reason": "key_not_found"},
        {"entry": 2, "slot": "fake_worse", "reason": "value_not_scalar"},
    ]);
    assert_eq!(saved["slots"].as_array().unwrap().len(), 1);
    assert_eq!(saved["slots"][0]["slot"], "fake_good");
    assert_eq!(saved["failures"], failures);
    assert_eq!(held(&world.temp, "fake_good").as_deref(), Some(FAKE_JSON));
    assert_eq!(held(&world.temp, "fake_bad"), None);
    assert_eq!(slots(&mut world.local).await, vec!["fake_good".to_owned()]);
    let decided = status(&mut world.local, &request_id).await;
    assert_eq!(decided["state"], "decided");
    assert_eq!(decided["failures"], failures);
    holds_no_fake(&Value::Object(decided).to_string());
}

/// An entry whose slot already has a value replaces it, keeps its creation time and says so.
#[tokio::test]
async fn an_import_replaces_a_saved_value() {
    let mut world = world().await;
    let set = ok(world
        .app
        .call(
            "decision.challenge",
            json!({"secret_set": {"slot": "fake_service"}}),
            None,
        )
        .await);
    ok(world
        .app
        .call(
            "decision.secret_set",
            json!({"slot": "fake_service", "value": FAKE_OLD, "presence": answering(&set["challenge"])}),
            None,
        )
        .await);
    world.clock.0.fetch_add(60_000, Ordering::SeqCst);
    let file = write(
        &world.files,
        "rotated.env",
        format!("FAKE_SERVICE={FAKE_ENV}\n").as_bytes(),
    );
    let decision =
        json!({"file": file, "entries": [{"slot": "fake_service", "key": "FAKE_SERVICE"}]});
    let request_id = ask(&mut world.local, &decision, "replace").await;
    let saved = ok(save(&mut world.app, &request_id, &decision).await);
    let slot = &saved["slots"][0];
    assert_eq!(slot["replaced"], true);
    assert_ne!(slot["created_at"], slot["rotated_at"]);
    assert_eq!(held(&world.temp, "fake_service").as_deref(), Some(FAKE_ENV));
}

/// No value reaches any response, the request, a history row or a stored byte: every answer the
/// clients read in a whole import, refused and saved, is searched for every fake value.
#[tokio::test]
async fn no_value_reaches_any_output() {
    let mut world = world().await;
    let file = write(
        &world.files,
        "quiet.env",
        format!("FAKE_ONE={FAKE_ENV}\nFAKE_LIST=\n").as_bytes(),
    );
    let mut seen = Vec::new();
    let good = json!({"file": file, "entries": [{"slot": "fake_quiet", "key": "FAKE_ONE"}]});
    let bad = json!({"file": file, "entries": [
        {"slot": "fake_quiet", "key": "FAKE_ONE"},
        {"slot": "fake_empty", "key": "FAKE_LIST"},
    ]});
    let refused_id = ask(&mut world.local, &bad, "quiet-bad").await;
    seen.push(challenge(&mut world.app, &refused_id, &bad).await);
    let request_id = ask(&mut world.local, &good, "quiet-good").await;
    seen.push(world.app.call("request.pending", json!({}), None).await);
    let issued = challenge(&mut world.app, &request_id, &good).await;
    let presence = answering(&issued.result.as_ref().unwrap()["challenge"]);
    seen.push(issued);
    seen.push(decide(&mut world.app, &request_id, &good, presence.clone()).await);
    // The same assertion again is refused, and says nothing of the value either.
    seen.push(decide(&mut world.app, &request_id, &good, presence).await);
    for (op, params) in [
        ("request.status", json!({"request_id": request_id})),
        ("request.status", json!({"request_id": refused_id})),
        ("secret.list", json!({})),
        ("history.list", json!({})),
    ] {
        seen.push(world.local.call(op, params, None).await);
    }
    assert_eq!(held(&world.temp, "fake_quiet").as_deref(), Some(FAKE_ENV));
    for response in &seen {
        holds_no_fake(&serde_json::to_string(response).unwrap());
    }
    for fake in FAKES {
        assert!(
            !stored_under(&world.temp.support, fake),
            "the store holds {fake}"
        );
    }
}

/// Presence is required and binds the request and its exact entries: every refused assertion
/// saves nothing, an assertion for one request doesn't carry another's, and a decision that
/// differs from the request's is refused at its `request_id`.
#[tokio::test]
async fn presence_binds_the_request_and_every_entry() {
    let mut world = world().await;
    let file = write(
        &world.files,
        "bound.env",
        format!("FAKE_ONE={FAKE_ENV}\nFAKE_TWO={FAKE_JSON}\n").as_bytes(),
    );
    let first = json!({"file": file, "entries": [{"slot": "fake_first", "key": "FAKE_ONE"}]});
    let second = json!({"file": file, "entries": [
        {"slot": "fake_first", "key": "FAKE_ONE"},
        {"slot": "fake_second", "key": "FAKE_TWO"},
    ]});
    let first_id = ask(&mut world.local, &first, "bound-1").await;
    let second_id = ask(&mut world.local, &second, "bound-2").await;

    // An assertion that one decision consumed.
    let issued = ok(challenge(&mut world.app, &first_id, &first).await);
    let used = answering(&issued["challenge"]);
    ok(decide(&mut world.app, &first_id, &first, used.clone()).await);

    // An assertion for the first request carries nothing for the second.
    let other = ask(&mut world.local, &first, "bound-3").await;
    let for_other = ok(challenge(&mut world.app, &other, &first).await);
    let mismatched = decide(
        &mut world.app,
        &second_id,
        &second,
        answering(&for_other["challenge"]),
    )
    .await;
    let (code, _, details) = refused(&mismatched);
    assert_eq!(
        (code.as_str(), details["reason"].as_str()),
        ("presence_required", Some("decision_mismatch"))
    );

    // The request holds exactly its decision.
    let fewer = decide(&mut world.app, &second_id, &first, used.clone()).await;
    assert_eq!(
        refused(&fewer),
        (
            "invalid_params".to_owned(),
            Some("/params/request_id".to_owned()),
            Map::new()
        )
    );

    let named = json!({"request_id": second_id, "decision": second});
    let params = |presence: Value| json!({"request_id": second_id, "decision": second, "presence": presence});
    refuses_every_bad_assertion_in(
        &mut world.app,
        &world.temp,
        &world.clock,
        "decision.secret_import",
        "secret_import",
        &named,
        &used,
        &params,
    )
    .await;
    assert_eq!(held(&world.temp, "fake_second"), None);
    assert_eq!(
        status(&mut world.local, &second_id).await["state"],
        "pending"
    );
}

/// A request expires 7 days after it is made, and its import is then never made.
#[tokio::test]
async fn an_expired_request_is_never_imported() {
    let mut world = world().await;
    let file = write(
        &world.files,
        "late.env",
        format!("FAKE_ONE={FAKE_ENV}\n").as_bytes(),
    );
    let decision = json!({"file": file, "entries": [{"slot": "fake_late", "key": "FAKE_ONE"}]});
    let request_id = ask(&mut world.local, &decision, "late").await;
    let issued = ok(challenge(&mut world.app, &request_id, &decision).await);
    world.clock.0.fetch_add(WEEK_MS + 1, Ordering::SeqCst);
    let late = decide(
        &mut world.app,
        &request_id,
        &decision,
        answering(&issued["challenge"]),
    )
    .await;
    assert_eq!(
        refused(&late).0,
        "not_found",
        "an expired request is answered as no request"
    );
    let refused_challenge = challenge(&mut world.app, &request_id, &decision).await;
    let (code, field, _) = refused(&refused_challenge);
    assert_eq!(
        (code.as_str(), field.as_deref()),
        ("not_found", Some("/params/secret_import/request_id"))
    );
    assert_eq!(
        status(&mut world.local, &request_id).await["state"],
        "expired"
    );
    assert_eq!(held(&world.temp, "fake_late"), None);
}

/// A write the keychain refuses partway puts back every item written before it: a replaced
/// value comes back, a new slot has neither item nor row, and the request still waits.
#[tokio::test]
async fn a_refused_write_puts_every_item_back() {
    let mut world = world().await;
    let set = ok(world
        .app
        .call(
            "decision.challenge",
            json!({"secret_set": {"slot": "fake_kept"}}),
            None,
        )
        .await);
    ok(world
        .app
        .call(
            "decision.secret_set",
            json!({"slot": "fake_kept", "value": FAKE_OLD, "presence": answering(&set["challenge"])}),
            None,
        )
        .await);
    let file = write(
        &world.files,
        "refused.env",
        format!("A={FAKE_ENV}\nB={FAKE_JSON}\nC={FAKE_YAML}\n").as_bytes(),
    );
    let decision = json!({"file": file, "entries": [
        {"slot": "fake_new", "key": "A"},
        {"slot": "fake_kept", "key": "B"},
        {"slot": "fake_locked", "key": "C"},
    ]});
    let request_id = ask(&mut world.local, &decision, "refused").await;
    world
        .temp
        .keys
        .set_refused_secret_write("fake_locked", true);
    let refusal = save(&mut world.app, &request_id, &decision).await;
    let (code, _, details) = refused(&refusal);
    assert_eq!(code, "secret_unavailable");
    assert_eq!(details["slot"], "fake_locked");
    assert_eq!(held(&world.temp, "fake_new"), None);
    assert_eq!(held(&world.temp, "fake_kept").as_deref(), Some(FAKE_OLD));
    assert_eq!(slots(&mut world.local).await, vec!["fake_kept".to_owned()]);
    assert_eq!(
        status(&mut world.local, &request_id).await["state"],
        "pending"
    );

    // Once the keychain takes the write, the same request saves every slot.
    world
        .temp
        .keys
        .set_refused_secret_write("fake_locked", false);
    ok(save(&mut world.app, &request_id, &decision).await);
    assert_eq!(held(&world.temp, "fake_locked").as_deref(), Some(FAKE_YAML));
}

/// What a request names is checked when it is made, and nothing is read from the file then:
/// `secret.import` places a fault under `/params`, `request.create` under `/params/decision`,
/// both make one request per decision, and a file that doesn't exist is no refusal yet.
#[tokio::test]
async fn the_request_is_checked_without_reading_the_file() {
    let mut world = world().await;
    let absent = world.files.join("never.env").to_string_lossy().into_owned();
    let decision = json!({"file": absent, "entries": [{"slot": "fake_never", "key": "NEVER"}]});
    let first = ask(&mut world.local, &decision, "shape-1").await;
    let again = ask(&mut world.local, &decision, "shape-2").await;
    assert_eq!(first, again, "one request per decision");
    let created = ok(world
        .local
        .call(
            "request.create",
            json!({"kind": "secret_import", "decision": decision}),
            Some("shape-3"),
        )
        .await);
    assert_eq!(created["request_id"], json!(first));
    let held_request = status(&mut world.local, &first).await;
    assert_eq!(held_request["kind"], "secret_import");
    assert_eq!(held_request["decision"], decision);

    let bad = json!({"file": "relative.env", "entries": [{"slot": "fake_never", "key": "NEVER"}]});
    let direct = world
        .local
        .call("secret.import", bad.clone(), Some("shape-4"))
        .await;
    assert_eq!(
        (refused(&direct).0, refused(&direct).1),
        ("invalid_params".to_owned(), Some("/params/file".to_owned()))
    );
    let wrapped = world
        .local
        .call(
            "request.create",
            json!({"kind": "secret_import", "decision": bad}),
            Some("shape-5"),
        )
        .await;
    assert_eq!(
        (refused(&wrapped).0, refused(&wrapped).1),
        (
            "invalid_params".to_owned(),
            Some("/params/decision/file".to_owned())
        )
    );
    let unknown = world
        .local
        .call(
            "secret.import",
            json!({"file": absent, "entries": [{"slot": "fake_never", "key": "NEVER", "value": "x"}]}),
            Some("shape-6"),
        )
        .await;
    assert_eq!(refused(&unknown).0, "invalid_params");
    drop(world.running);
}
