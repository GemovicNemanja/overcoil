//! Secret slots over the real sockets (`ARCHITECTURE.md` section 8.4, `spec/policy/decisions.md` secret
//! slots, `spec/policy/dispatch.md`): the person sets, rotates and removes a slot on the approval
//! endpoint and nowhere else, `secret.list` names slots and grants and never a value, and a run
//! whose approval grants a slot receives its value in the granted variable, resolved after the
//! dispatch commit, with the value redacted from its output. A slot that does not resolve ends
//! the run with `secret_unavailable` and no process.
//!
//! Every keychain here is the in-memory one behind the store's interface; values are fake, and
//! their absence is proved by searching every byte the runtime wrote.

#![cfg(debug_assertions)]

use crate::support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::keys::SecretFailure;
use overcoil_store::policy::{Policy, SecretGrant};
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE: &str = "fake-secret-a41f9c27";
    pub const ROTATED: &str = "fake-rotated-5d02be8e";
    pub const SLOT: &str = "fake_service_slot";
    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7900";
    pub const ASKING_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7901";

    /// A command that writes its `SERVICE_TOKEN` to both streams, and its length, which is not
    /// redacted, so a test sees the run received the whole value.
    pub fn command() -> Vec<u8> {
        let script = r#"printf 'out:%s|len:%s' "$SERVICE_TOKEN" "${#SERVICE_TOKEN}"; printf 'err:%s' "$SERVICE_TOKEN" >&2"#;
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{COMMAND_ID}\"\nname: token-user\ntitle: Token user\n\
             risk: low\ncwd: /tmp\ntimeout_seconds: 30\nenv:\n  SERVICE_TOKEN: {{secret: {SLOT}}}\n\
             ---\n\n# Token user\n\nUses a token.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A world with the command admitted to run unprompted, granting `SLOT` to `SERVICE_TOKEN`,
    /// the runtime started, the app on the approval endpoint and `local` on the protocol one.
    pub async fn started() -> (Temp, Running, Client, Client) {
        let temp = Temp::new();
        let bytes = temp.write_command("token-user", &command());
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit_granting(
            &mut store,
            "token-user.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
            vec![SecretGrant {
                slot: SLOT.to_owned(),
                variable: "SERVICE_TOKEN".to_owned(),
            }],
        );
        drop(store);
        let running = start_runtime(&temp).await;
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (temp, running, app, local)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refusal(response: &Response) -> (String, Option<String>, Map<String, Value>) {
        let error = response.error.as_ref().expect("an error response");
        (
            error.code.clone(),
            error.field.clone(),
            error.details.clone(),
        )
    }

    /// Saves `value` under `slot` as the app does after the person's Touch ID: the challenge
    /// naming the slot alone, then `decision.secret_set` with the assertion it binds. A refused
    /// challenge is answered as the decision would be.
    pub async fn set(app: &mut Client, slot: &str, value: &str) -> Response {
        let issued = app
            .call(
                "decision.challenge",
                json!({"secret_set": {"slot": slot}}),
                None,
            )
            .await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        app.call(
            "decision.secret_set",
            json!({"slot": slot, "value": value, "presence": support::answering(&result["challenge"])}),
            None,
        )
        .await
    }

    /// Deletes the secret saved under `slot` as the app does after the person's Touch ID.
    pub async fn remove(app: &mut Client, slot: &str) -> Response {
        let issued = app
            .call(
                "decision.challenge",
                json!({"secret_remove": {"slot": slot}}),
                None,
            )
            .await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        app.call(
            "decision.secret_remove",
            json!({"slot": slot, "presence": support::answering(&result["challenge"])}),
            None,
        )
        .await
    }

    pub async fn run(local: &mut Client, request_id: &str) -> Map<String, Value> {
        let requested = ok(local
            .call(
                "run.request",
                json!({"command": "token-user", "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await);
        let run_id = requested["run_id"].as_str().unwrap().to_owned();
        local.wait_for_run(&run_id).await
    }

    /// Every byte of stored output for the run, both streams, in order.
    pub async fn output(local: &mut Client, run_id: &str) -> String {
        let result = ok(local
            .call(
                "run.output",
                json!({"run_id": run_id, "after_seq": 0, "limit": 1000}),
                None,
            )
            .await);
        result["chunks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|chunk| chunk["data"].as_str())
            .collect()
    }

    /// What `secret.list`, `command.list` and `command.show` answer now.
    pub async fn results(local: &mut Client) -> Vec<Map<String, Value>> {
        let mut results = Vec::new();
        for (op, params) in [
            ("secret.list", json!({})),
            ("command.list", json!({})),
            ("command.show", json!({"command": COMMAND_ID})),
        ] {
            results.push(ok(local.call(op, params, None).await));
        }
        results
    }

    /// Whether any file under `dir` holds `needle`.
    pub fn stored_under(dir: &Path, needle: &str) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stored_under(&path, needle)
            } else {
                std::fs::read(&path)
                    .map(|bytes| {
                        bytes
                            .windows(needle.len())
                            .any(|window| window == needle.as_bytes())
                    })
                    .unwrap_or(false)
            }
        })
    }
}

use helpers::*;

/// The invariant that a granted secret reaches only its variable: before the slot is set the run
/// ends with `slot_missing` and no process; once set, the run receives the value, its output
/// holds only the redaction marker, and no file the runtime wrote holds the value.
#[tokio::test]
async fn a_granted_slot_reaches_the_run_and_nothing_else() {
    let (temp, running, mut app, mut local) = started().await;

    let missing = run(&mut local, "token-1").await;
    assert_eq!(missing["state"], "rejected", "{missing:?}");
    assert_eq!(missing["rejection"]["code"], "secret_unavailable");
    assert_eq!(
        missing["rejection"]["details"],
        json!({"reason": "slot_missing", "slot": SLOT})
    );
    assert!(missing["started_at"].is_null(), "no process: {missing:?}");

    let created = ok(set(&mut app, SLOT, FAKE).await);
    assert_eq!(created["slot"], SLOT);
    assert_eq!(created["replaced"], false);
    assert_eq!(created["created_at"], created["rotated_at"]);
    assert!(!Value::Object(created).to_string().contains(FAKE));

    let succeeded = run(&mut local, "token-2").await;
    assert_eq!(succeeded["state"], "succeeded", "{succeeded:?}");
    let run_id = succeeded["run_id"].as_str().unwrap().to_owned();
    let text = output(&mut local, &run_id).await;
    assert!(
        text.contains(&format!("len:{}", FAKE.len())),
        "the run received the whole value: {text}"
    );
    assert!(!text.contains(FAKE), "{text}");
    assert!(text.contains("out:"), "{text}");
    let status = ok(local
        .call("run.status", json!({"run_id": run_id}), None)
        .await);
    let variable = status["run"]["environment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variable| variable["name"] == "SERVICE_TOKEN")
        .unwrap()
        .clone();
    assert_eq!(variable["source"], "secret");
    assert_eq!(variable["slot"], SLOT);
    assert!(!status.values().any(|v| v.to_string().contains(FAKE)));

    running.stop().await;
    assert!(
        !stored_under(&temp.support, FAKE),
        "no stored byte holds the value"
    );
    assert_eq!(temp.keys.secret(SLOT).unwrap().expose(), FAKE);
}

/// Rotating keeps the grant and the next run receives the new value; removing leaves the approval
/// in force, reports it, and the next run ends with `slot_missing` again.
#[tokio::test]
async fn a_rotated_slot_reaches_the_next_run_and_a_removed_one_none() {
    let (temp, running, mut app, mut local) = started().await;
    ok(set(&mut app, SLOT, FAKE).await);
    let rotated = ok(set(&mut app, SLOT, ROTATED).await);
    assert_eq!(rotated["replaced"], true);

    let listed = ok(local
        .call(
            "secret.list",
            json!({"page": {"limit": 50, "cursor": null}}),
            None,
        )
        .await);
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["slot"], SLOT);
    assert_eq!(items[0]["created_at"], rotated["created_at"]);
    assert_eq!(items[0]["grants"][0]["command_id"], COMMAND_ID);
    assert_eq!(items[0]["grants"][0]["variable"], "SERVICE_TOKEN");
    assert!(!listed.values().any(|v| v.to_string().contains(ROTATED)));

    let succeeded = run(&mut local, "rotated-1").await;
    assert_eq!(succeeded["state"], "succeeded", "{succeeded:?}");
    let text = output(&mut local, succeeded["run_id"].as_str().unwrap()).await;
    assert!(text.contains(&format!("len:{}", ROTATED.len())), "{text}");
    assert!(!text.contains(ROTATED) && !text.contains(FAKE), "{text}");

    let removed = ok(remove(&mut app, SLOT).await);
    assert_eq!(removed["slot"], SLOT);
    assert_eq!(removed["grants"][0]["command_id"], COMMAND_ID);
    assert!(temp.keys.secret(SLOT).is_none());
    let listed = ok(local.call("secret.list", json!({}), None).await);
    assert_eq!(listed["items"], json!([]));
    let missing = run(&mut local, "rotated-2").await;
    assert_eq!(
        missing["rejection"]["details"]["reason"], "slot_missing",
        "{missing:?}"
    );
    let again = remove(&mut app, SLOT).await;
    assert_eq!(
        refusal(&again),
        (
            "not_found".to_owned(),
            Some("/params/slot".to_owned()),
            json!({"resource": "secret_slot"})
                .as_object()
                .unwrap()
                .clone()
        )
    );
    running.stop().await;
    assert!(!stored_under(&temp.support, FAKE));
    assert!(!stored_under(&temp.support, ROTATED));
}

/// `secret.list` says when a slot's value was last set and which commands' current files name
/// it, granted or not, and nothing derived from the value: replacing a value at the same instant
/// leaves every catalogue and slot result byte for byte as it was, and neither value, nor its
/// digest, reaches a result, an error or a stored byte.
#[tokio::test]
async fn a_slot_says_when_it_was_set_and_who_asks_for_it_and_nothing_of_its_value() {
    let temp = Temp::new();
    let bytes = temp.write_command("token-user", &command());
    // A proposal that names the same slot for another variable, which no approval grants, and
    // an invalid file that names it too, which is no current, valid file.
    let asking = String::from_utf8(command())
        .unwrap()
        .replace("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7900", ASKING_ID)
        .replace("name: token-user", "name: token-asker")
        .replace("SERVICE_TOKEN: {secret", "OTHER_TOKEN: {secret");
    temp.write_command("token-asker", asking.as_bytes());
    temp.write_command(
        "token-broken",
        asking
            .replace(ASKING_ID, "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7902")
            .replace("name: token-asker", "name: token-broken")
            .replace("risk: low", "risk: unheard-of")
            .as_bytes(),
    );
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    temp.admit_granting(
        &mut store,
        "token-user.md",
        &bytes,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
        vec![SecretGrant {
            slot: SLOT.to_owned(),
            variable: "SERVICE_TOKEN".to_owned(),
        }],
    );
    drop(store);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let created = ok(set(&mut app, SLOT, FAKE).await);
    let listed = ok(local.call("secret.list", json!({}), None).await);
    let item = &listed["items"][0];
    assert_eq!(item["created_at"], created["created_at"]);
    assert_eq!(item["value_set_at"], created["created_at"]);
    assert_eq!(
        item["referenced_by"],
        json!([
            {"command_id": COMMAND_ID, "variable": "SERVICE_TOKEN"},
            {"command_id": ASKING_ID, "variable": "OTHER_TOKEN"},
        ])
    );
    assert_eq!(
        item["grants"].as_array().unwrap().len(),
        1,
        "only the approval grants it: {item:?}"
    );

    // Replaced later: the time moves, and nothing else does.
    clock.0.fetch_add(60_000, Ordering::SeqCst);
    let before = results(&mut local).await;
    let replaced = ok(set(&mut app, SLOT, ROTATED).await);
    assert_eq!(replaced["replaced"], true);
    let listed = ok(local.call("secret.list", json!({}), None).await);
    assert_eq!(listed["items"][0]["created_at"], created["created_at"]);
    assert_eq!(listed["items"][0]["value_set_at"], replaced["rotated_at"]);
    assert_ne!(
        listed["items"][0]["value_set_at"],
        listed["items"][0]["created_at"]
    );

    // Replaced again at the same instant with another value: every result reads as it did, so
    // nothing in them is derived from a value.
    let again = results(&mut local).await;
    ok(set(&mut app, SLOT, FAKE).await);
    assert_eq!(results(&mut local).await, again);
    assert_ne!(
        before[0], again[0],
        "the earlier reading had the earlier time"
    );

    // No value and no digest of one in any result, an error naming the slot, or a stored byte.
    let digests: Vec<String> = [FAKE, ROTATED]
        .iter()
        .map(|value| overcoil_runtime::digests::sha256_hex(value.as_bytes()))
        .collect();
    let refused = local
        .call("secret.list", json!({"page": {"limit": 0}}), None)
        .await;
    let mut texts: Vec<String> = again
        .iter()
        .map(|result| Value::Object(result.clone()).to_string())
        .collect();
    texts.push(format!("{refused:?}"));
    for text in &texts {
        for needle in [FAKE, ROTATED, &digests[0], &digests[1]] {
            assert!(!text.contains(needle), "{needle} reached {text}");
        }
    }
    running.stop().await;
    for needle in [FAKE, ROTATED, &digests[0], &digests[1]] {
        assert!(!stored_under(&temp.support, needle), "{needle} was stored");
    }
}

/// A keychain that needs a person, or isn't there, ends the run with that reason; a set it
/// refuses commits nothing and never echoes the value.
#[tokio::test]
async fn a_keychain_that_cannot_be_read_or_written_refuses_without_a_value() {
    let (temp, running, mut app, mut local) = started().await;
    ok(set(&mut app, SLOT, FAKE).await);
    for (failure, reason) in [
        (SecretFailure::Locked, "keychain_locked"),
        (SecretFailure::Missing, "keychain_missing"),
    ] {
        temp.keys.set_secret_failure(Some(failure));
        let refused = run(&mut local, &format!("keychain-{reason}")).await;
        assert_eq!(refused["state"], "rejected");
        assert_eq!(
            refused["rejection"]["details"],
            json!({"reason": reason, "slot": SLOT})
        );
        let response = set(&mut app, "fake_other_slot", ROTATED).await;
        let (code, _, details) = refusal(&response);
        assert_eq!(code, "secret_unavailable");
        assert_eq!(details["reason"], reason);
        assert!(!format!("{response:?}").contains(ROTATED));
    }
    temp.keys.set_secret_failure(None);
    let listed = ok(local.call("secret.list", json!({}), None).await);
    assert_eq!(listed["items"].as_array().unwrap().len(), 1, "{listed:?}");
    running.stop().await;
}

/// Setting and removing a slot are human decisions: the protocol endpoint refuses both whatever
/// the principal, and the approval endpoint refuses a name no command can reference and a value
/// out of bounds, naming the member and never echoing the value.
#[tokio::test]
async fn only_the_app_sets_a_slot_and_a_bad_one_is_refused_without_its_value() {
    let (temp, running, mut app, mut local) = started().await;
    for op in ["decision.secret_set", "decision.secret_remove"] {
        let refused = local
            .call(op, json!({"slot": SLOT, "value": FAKE}), None)
            .await;
        assert_eq!(refusal(&refused).0, "approval_channel_required", "{op}");
    }
    assert!(temp.keys.secret_slots().is_empty());

    let long = "x".repeat(16_385);
    let cases = [
        (
            json!({"slot": "Fake-Slot", "value": FAKE, "presence": null}),
            "invalid_params",
            "/params/slot",
        ),
        (
            json!({"slot": "a".repeat(65), "value": FAKE, "presence": null}),
            "invalid_params",
            "/params/slot",
        ),
        (
            json!({"slot": SLOT, "value": "", "presence": null}),
            "invalid_params",
            "/params/value",
        ),
        (
            json!({"slot": SLOT, "value": format!("{FAKE}\u{0}"), "presence": null}),
            "invalid_params",
            "/params/value",
        ),
        (
            json!({"slot": SLOT, "value": long, "presence": null}),
            "too_large",
            "/params/value",
        ),
        (
            json!({"slot": SLOT, "value": FAKE, "presence": null, "extra": 1}),
            "invalid_params",
            "/params/extra",
        ),
        (
            json!({"slot": SLOT, "presence": null}),
            "invalid_params",
            "/params/value",
        ),
        (
            json!({"slot": SLOT, "value": FAKE}),
            "invalid_params",
            "/params/presence",
        ),
    ];
    for (params, code, field) in cases {
        let response = app.call("decision.secret_set", params.clone(), None).await;
        let (found, at, _) = refusal(&response);
        assert_eq!(
            (found.as_str(), at.as_deref()),
            (code, Some(field)),
            "{params}"
        );
        assert!(!format!("{response:?}").contains(FAKE), "{params}");
    }
    let exactly = "y".repeat(16_384);
    assert!(set(&mut app, SLOT, &exactly).await.ok);
    assert!(temp.keys.secret(SLOT).is_some());
    running.stop().await;
}

/// Helpers for the approval and presence tests below, which unwrap.
#[cfg(test)]
mod approving {
    use super::*;

    /// A command that writes the length of each variable a secret fills, and the file's `env`
    /// lines, so a test changes which secrets it names.
    pub fn naming(env: &str) -> Vec<u8> {
        let script = r#"printf 'len:%s,%s' "${#SERVICE_TOKEN}" "${#API_KEY}""#;
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{COMMAND_ID}\"\nname: token-user\ntitle: Token user\n\
             risk: low\ncwd: /tmp\ntimeout_seconds: 30\nenv:\n{env}---\n\n# Token user\n\n\
             Uses tokens.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// The approval decision for the command's current digests, granting `grants`.
    pub async fn approval(local: &mut Client, grants: Value) -> Value {
        let shown = ok(local
            .call("command.show", json!({"command": COMMAND_ID}), None)
            .await);
        json!({
            "command_id": COMMAND_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "allow_scoped",
            "scope": {"kind": "any_valid"},
            "target": null,
            "profiles": [],
            "secret_grants": grants,
        })
    }

    /// The challenge the runtime issues for `params`.
    pub async fn issue(app: &mut Client, params: Value) -> Map<String, Value> {
        ok(app.call("decision.challenge", params, None).await)
    }

    /// The runtime over `temp`, with the app and `local` connected.
    pub async fn connected(temp: &Temp) -> (Running, Client, Client) {
        let running = start_runtime(temp).await;
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (running, app, local)
    }
}

use approving::*;

/// The invariants that one tap grants exactly the saved secrets a version names and that a new
/// secret reference can't reuse an old approval (`spec/policy/approval.md`, saved secrets): an
/// approval that leaves a reference out, adds one, points one elsewhere or lists them out of
/// variable order is refused at `secret_grants`; a name nothing is saved under is still
/// approved, and its runs end `secret_unavailable` until the person saves it; adding a reference
/// refuses runs until the new version's tap; and deleting a secret leaves the approval in force
/// and ends its runs with `secret_unavailable` and no process.
#[tokio::test]
async fn one_tap_grants_the_secrets_the_file_names_and_a_deleted_one_ends_its_runs() {
    const API_SLOT: &str = "fake_api_slot";
    let temp = Temp::new();
    temp.write_command(
        "token-user",
        &naming(&format!("  SERVICE_TOKEN: {{secret: {SLOT}}}\n")),
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let (running, mut app, mut local) = connected(&temp).await;
    let service = json!({"slot": SLOT, "variable": "SERVICE_TOKEN"});
    for grants in [
        json!([]),
        json!([{"slot": SLOT, "variable": "OTHER_TOKEN"}]),
        json!([{"slot": API_SLOT, "variable": "SERVICE_TOKEN"}]),
        json!([service, {"slot": API_SLOT, "variable": "API_KEY"}]),
    ] {
        let decision = approval(&mut local, grants.clone()).await;
        let refused = app.admit(json!({"decision": decision})).await;
        let (code, field, _) = refusal(&refused);
        assert_eq!(
            (code.as_str(), field.as_deref()),
            ("invalid_params", Some("/params/decision/secret_grants")),
            "{grants}"
        );
    }
    let decision = approval(&mut local, json!([service])).await;
    let admitted = app.admit(json!({"decision": decision})).await;
    assert!(
        admitted.ok,
        "a name nothing is saved under: {:?}",
        admitted.error
    );
    let missing = run(&mut local, "unsaved").await;
    assert_eq!(
        (&missing["state"], &missing["rejection"]["details"]),
        (
            &json!("rejected"),
            &json!({"reason": "slot_missing", "slot": SLOT})
        ),
        "{missing:?}"
    );
    assert!(missing["started_at"].is_null(), "no process: {missing:?}");
    ok(set(&mut app, SLOT, FAKE).await);
    let used = run(&mut local, "saved").await;
    assert_eq!(used["state"], "succeeded", "{used:?}");
    let text = output(&mut local, used["run_id"].as_str().unwrap()).await;
    assert!(text.contains(&format!("len:{},0", FAKE.len())), "{text}");
    running.stop().await;

    // The file names a second secret: the old approval covers nothing of it.
    temp.write_command(
        "token-user",
        &naming(&format!(
            "  SERVICE_TOKEN: {{secret: {SLOT}}}\n  API_KEY: {{secret: {API_SLOT}}}\n"
        )),
    );
    let (running, mut app, mut local) = connected(&temp).await;
    let refused = local
        .call(
            "run.request",
            json!({"command": "token-user", "inputs": {}, "expected_schema_digest": null}),
            Some("added"),
        )
        .await;
    let (code, _, details) = refusal(&refused);
    assert_eq!(
        (code.as_str(), details["reason"].as_str()),
        ("not_approved", Some("changed_since_approval"))
    );
    let api = json!({"slot": API_SLOT, "variable": "API_KEY"});
    let decision = approval(&mut local, json!([service, api])).await;
    let refused = app.admit(json!({"decision": decision})).await;
    assert_eq!(
        refusal(&refused).1.as_deref(),
        Some("/params/decision/secret_grants"),
        "the grants follow the variables' order"
    );
    let decision = approval(&mut local, json!([api, service])).await;
    let admitted = ok(app.admit(json!({"decision": decision})).await);
    assert_eq!(admitted["generation"], 2);
    let missing = run(&mut local, "api-unsaved").await;
    assert_eq!(
        missing["rejection"]["details"],
        json!({"reason": "slot_missing", "slot": API_SLOT})
    );
    ok(set(&mut app, API_SLOT, ROTATED).await);
    let used = run(&mut local, "both-saved").await;
    assert_eq!(used["state"], "succeeded", "{used:?}");
    let text = output(&mut local, used["run_id"].as_str().unwrap()).await;
    assert!(
        text.contains(&format!("len:{},{}", FAKE.len(), ROTATED.len())),
        "{text}"
    );

    // Deleting a saved secret revokes nothing; its commands' runs end without a process.
    let removed = ok(remove(&mut app, SLOT).await);
    assert_eq!(
        removed["grants"],
        json!([{"command_id": COMMAND_ID, "variable": "SERVICE_TOKEN", "executable_digest": decision["executable_digest"]}])
    );
    let shown = ok(local
        .call("command.show", json!({"command": COMMAND_ID}), None)
        .await);
    assert_eq!(shown["review_state"], "approved");
    let ended = run(&mut local, "deleted").await;
    assert_eq!(
        (
            &ended["state"],
            &ended["rejection"]["code"],
            &ended["rejection"]["details"]
        ),
        (
            &json!("rejected"),
            &json!("secret_unavailable"),
            &json!({"reason": "slot_missing", "slot": SLOT})
        ),
        "{ended:?}"
    );
    assert!(ended["started_at"].is_null(), "no process: {ended:?}");
    running.stop().await;
    for needle in [FAKE, ROTATED] {
        assert!(!stored_under(&temp.support, needle), "{needle} was stored");
    }
}

/// Saving, replacing and deleting a secret each take presence (`spec/policy/presence.md`): the
/// challenge names the slot alone, answers with no payload, and binds the operation and the
/// slot, so an assertion for another slot or the other operation is `decision_mismatch`; every
/// refused assertion leaves the keychain item and the row as they were and consumes nothing;
/// the accepted decision consumes its challenge with no record, so a replay is `used`; and no
/// value, nor anything derived from one, reaches a challenge, a result or a stored byte.
#[tokio::test]
async fn saving_and_deleting_a_secret_take_presence_bound_to_the_slot_alone() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let challenge = |member: &str, slot: &str| json!({ member: {"slot": slot} });

    let issued = issue(&mut app, challenge("secret_set", SLOT)).await;
    assert!(!issued.contains_key("payload"), "no record: {issued:?}");
    assert_eq!(
        issued["challenge"]["decision_fingerprint"],
        overcoil_runtime::digests::sha256_hex(
            format!(r#"{{"secret_set":{{"slot":"{SLOT}"}}}}"#).as_bytes()
        )
    );
    let other = issue(&mut app, challenge("secret_set", "fake_other_slot")).await;
    let mut altered = support::answering(&issued["challenge"]);
    altered["decision_fingerprint"] = json!("0".repeat(64));
    let never = json!({
        "presence_assertion": 1,
        "challenge": "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY",
        "decision_fingerprint": issued["challenge"]["decision_fingerprint"],
        "method": "biometry",
        "authenticated_at": issued["challenge"]["issued_at"],
    });
    let saving = |presence: Value| json!({"slot": SLOT, "value": FAKE, "presence": presence});
    let before = support::appended_and_consumed(&temp);
    for (reason, presence) in [
        ("missing", Value::Null),
        ("unknown_challenge", never),
        ("decision_mismatch", altered),
        ("decision_mismatch", support::answering(&other["challenge"])),
    ] {
        let refused = app
            .call("decision.secret_set", saving(presence), None)
            .await;
        let (code, _, details) = refusal(&refused);
        assert_eq!(
            (code.as_str(), details["reason"].as_str()),
            ("presence_required", Some(reason))
        );
        assert!(!format!("{refused:?}").contains(FAKE));
    }
    let late = issue(&mut app, challenge("secret_set", SLOT)).await;
    clock.0.fetch_add(120_001, Ordering::SeqCst);
    let refused = app
        .call(
            "decision.secret_set",
            saving(support::answering(&late["challenge"])),
            None,
        )
        .await;
    assert_eq!(refusal(&refused).2["reason"], "expired");
    assert!(temp.keys.secret(SLOT).is_none(), "nothing was written");
    assert_eq!(support::appended_and_consumed(&temp), before);

    let issued = issue(&mut app, challenge("secret_set", SLOT)).await;
    let assertion = support::answering(&issued["challenge"]);
    ok(app
        .call("decision.secret_set", saving(assertion.clone()), None)
        .await);
    assert_eq!(
        support::appended_and_consumed(&temp),
        (before.0, before.1 + 1),
        "consumed with no record"
    );
    let replayed = app
        .call(
            "decision.secret_set",
            json!({"slot": SLOT, "value": ROTATED, "presence": assertion}),
            None,
        )
        .await;
    assert_eq!(refusal(&replayed).2["reason"], "used");
    assert_eq!(temp.keys.secret(SLOT).unwrap().expose(), FAKE);

    // Deleting: an unlisted slot has no challenge, and one for saving doesn't delete.
    let unlisted = app
        .call(
            "decision.challenge",
            challenge("secret_remove", "fake_other_slot"),
            None,
        )
        .await;
    assert_eq!(
        (
            refusal(&unlisted).0.as_str(),
            refusal(&unlisted).1.as_deref()
        ),
        ("not_found", Some("/params/slot"))
    );
    let bad_name = app
        .call("decision.challenge", challenge("secret_set", "Fake"), None)
        .await;
    assert_eq!(refusal(&bad_name).1.as_deref(), Some("/params/slot"));
    let saving_again = issue(&mut app, challenge("secret_set", SLOT)).await;
    for (reason, presence) in [
        ("missing", Value::Null),
        (
            "decision_mismatch",
            support::answering(&saving_again["challenge"]),
        ),
    ] {
        let refused = app
            .call(
                "decision.secret_remove",
                json!({"slot": SLOT, "presence": presence}),
                None,
            )
            .await;
        assert_eq!(refusal(&refused).2["reason"], reason);
    }
    assert!(temp.keys.secret(SLOT).is_some(), "nothing was deleted");
    let removing = issue(&mut app, challenge("secret_remove", SLOT)).await;
    assert!(!removing.contains_key("payload"));
    let assertion = support::answering(&removing["challenge"]);
    ok(app
        .call(
            "decision.secret_remove",
            json!({"slot": SLOT, "presence": assertion}),
            None,
        )
        .await);
    assert!(temp.keys.secret(SLOT).is_none());
    ok(set(&mut app, SLOT, ROTATED).await);
    let replayed = app
        .call(
            "decision.secret_remove",
            json!({"slot": SLOT, "presence": assertion}),
            None,
        )
        .await;
    assert_eq!(refusal(&replayed).2["reason"], "used");
    assert_eq!(temp.keys.secret(SLOT).unwrap().expose(), ROTATED);

    running.stop().await;
    let digests: Vec<String> = [FAKE, ROTATED]
        .iter()
        .map(|value| overcoil_runtime::digests::sha256_hex(value.as_bytes()))
        .collect();
    for needle in [FAKE, ROTATED, &digests[0], &digests[1]] {
        assert!(!stored_under(&temp.support, needle), "{needle} was stored");
    }
}
