//! The approval endpoint on a real socket, with the verifier substituted behind the platform
//! interface: the peer check before the first frame, the app principal, the human decisions
//! of this milestone and their refusals, human presence, and the protocol endpoint's refusal
//! of every human decision.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_protocol::decisions::APPROVAL_ONLY;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::Capability;
use overcoil_store::policy::{Payload, Policy, Revocation, RevocationSubject};
use serde_json::{Value, json};
use support::{
    Client, FakeClock, FakeVerifier, NOW_MS, Temp, base_command, exact_word, start_runtime,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    /// The decision the fixture command's current digests allow, with a policy.
    pub fn decision(shown: &serde_json::Map<String, Value>, policy: &str, scope: Value) -> Value {
        json!({
            "command_id": COMMAND_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": policy,
            "scope": scope,
            "target": null,
            "profiles": [],
            "secret_grants": [],
        })
    }

    pub fn error_of(response: &Response) -> (&str, Option<&str>, &serde_json::Map<String, Value>) {
        let error = response.error.as_ref().expect("an error response");
        (error.code.as_str(), error.field.as_deref(), &error.details)
    }

    pub async fn show(client: &mut Client) -> serde_json::Map<String, Value> {
        client
            .call("command.show", json!({"command": COMMAND_ID}), None)
            .await
            .result
            .unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn a_verified_peer_is_the_app_principal_and_its_admission_lets_a_run_through() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;

    let mut app = Client::connect(&running.approval_socket()).await;
    let hello = app.hello().await;
    assert!(hello.ok, "{:?}", hello.error);
    let hello = hello.result.unwrap();
    assert_eq!(hello["challenge"], Value::Null);
    assert_eq!(hello["principal"]["kind"], "app");
    assert_eq!(hello["principal"]["name"], "app");
    let operations = hello["operations"].as_array().unwrap();
    for op in APPROVAL_ONLY {
        assert!(operations.iter().any(|o| o == op), "{op} missing");
    }
    assert!(operations.iter().any(|o| o == "command.list"));

    // The app principal reads the catalogue over the same endpoint, and sees the proposal.
    let listing = app
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["review_state"], "proposed");
    let shown = show(&mut app).await;

    // The file's run setting decides the policy: `risk: low` with no `run` is `automatic`, so a
    // decision recording `confirm` is refused at the member, and nothing is appended.
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "confirm", Value::Null), "presence": null}),
            None,
        )
        .await;
    let (code, field, _) = error_of(&refused);
    assert_eq!(
        (code, field),
        ("invalid_params", Some("/params/decision/policy")),
        "{refused:?}"
    );
    // Every approval takes presence: without an assertion it is refused, and nothing is
    // appended.
    let automatic = decision(&shown, "allow_scoped", json!({"kind": "any_valid"}));
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": automatic, "presence": null}),
            None,
        )
        .await;
    let (code, _, details) = error_of(&refused);
    assert_eq!(
        (code, details["reason"].as_str()),
        ("presence_required", Some("missing"))
    );
    assert_eq!(temp.open_store().records().unwrap().len(), 3);

    // One tap: the challenge, then the decision with the assertion it binds.
    let issued = app
        .call("decision.challenge", json!({"decision": automatic}), None)
        .await;
    assert!(issued.ok, "{:?}", issued.error);
    let issued = issued.result.unwrap();
    assert_eq!(issued["payload"]["generation"], 1);
    assert_eq!(issued["payload"]["kind"], "admission");
    let challenge = issued["challenge"].clone();
    assert_eq!(challenge["presence_assertion"], 1);
    assert_eq!(challenge["challenge"].as_str().unwrap().len(), 43);
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": automatic, "presence": support::answering(&challenge)}),
            None,
        )
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let admitted = admitted.result.unwrap();
    assert_eq!(admitted["generation"], 1);
    // The root registration and the built-in principal's enrollment and grant come first.
    assert_eq!(admitted["seq"], 4);
    assert_eq!(admitted["decision_fingerprint"].as_str().unwrap().len(), 64);

    // The record is in the chain as the runtime built it.
    let records = temp.open_store().records().unwrap();
    assert_eq!(records.len(), 4);
    let Payload::Admission(admission) = &records[3].payload else {
        panic!("{:?}", records[3].payload);
    };
    assert_eq!(admission.generation, 1);
    assert_eq!(admission.policy, Policy::AllowScoped);
    assert_eq!(admission.root, temp.root_id);
    assert_eq!(admission.source.path, "base.md");
    assert_eq!(
        Some(admission.executable_digest.as_str()),
        shown["executable_digest"].as_str()
    );
    assert_eq!(show(&mut app).await["review_state"], "approved");

    // Approving the same version again starts generation 2.
    let issued = app
        .call("decision.challenge", json!({"decision": automatic}), None)
        .await;
    let assertion = support::answering(&issued.result.unwrap()["challenge"]);
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": automatic, "presence": assertion}),
            None,
        )
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    assert_eq!(admitted.result.unwrap()["generation"], 2);

    // Replaying the assertion appends nothing a second time.
    let replayed = app
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "allow_scoped", json!({"kind": "any_valid"})), "presence": assertion}),
            None,
        )
        .await;
    let (code, _, details) = error_of(&replayed);
    assert_eq!(
        (code, details["reason"].as_str()),
        ("presence_required", Some("used"))
    );
    assert_eq!(temp.open_store().records().unwrap().len(), 5);

    // The admission is what the gates read: the run goes through without a confirmation.
    let mut cli = Client::connect(&running.protocol_socket()).await;
    let authenticated = cli.authenticate(&temp.credential()).await;
    assert!(authenticated.ok, "{:?}", authenticated.error);
    let requested = cli
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "admitted"}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let run_id = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = cli.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    running.stop().await;
}

#[tokio::test]
async fn a_refused_peer_gets_one_frame_and_nothing_of_its_own_is_read() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let verifier = FakeVerifier::refusing();
    let running = overcoil_runtime::serve::start(temp.config_with(
        Arc::clone(&verifier),
        Arc::new(overcoil_runtime::clock::SystemClock),
    ))
    .await
    .unwrap();

    let mut peer = Client::connect(&running.approval_socket()).await;
    // Whatever the peer sends first, the rejection is the only frame it gets back.
    peer.request("session.hello", json!({"versions": [1], "client": {"kind": "app", "name": "app", "version": "0"}, "caller": {"run_context": null}}), None)
        .await;
    let response = peer.next_response().await;
    assert_eq!(response.id, None);
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, "approval_channel_rejected");
    assert_eq!(peer.next_object().await, None, "the connection closes");
    assert_eq!(verifier.verified.load(Ordering::SeqCst), 1);

    // The protocol endpoint is untouched by the refusal.
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.hello().await.ok);
    running.stop().await;
}

#[tokio::test]
async fn a_replaced_peer_is_refused_before_its_decision_and_the_session_closes() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let verifier = FakeVerifier::accepting();
    let running = overcoil_runtime::serve::start(temp.config_with(
        Arc::clone(&verifier),
        Arc::new(overcoil_runtime::clock::SystemClock),
    ))
    .await
    .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = show(&mut app).await;
    verifier.replaced.store(true, Ordering::SeqCst);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "confirm", Value::Null), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "approval_channel_rejected");
    assert_eq!(app.next_object().await, None, "the connection closes");
    assert_eq!(
        temp.open_store().records().unwrap().len(),
        3,
        "the root registration, the enrollment and its grant, and nothing from the decision"
    );
    running.stop().await;
}

#[tokio::test]
async fn the_protocol_endpoint_refuses_every_human_decision() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let credential = temp.credential();

    // Greeted, unauthenticated: still approval_channel_required, whatever the state.
    let mut greeted = Client::connect(&running.protocol_socket()).await;
    assert!(greeted.hello().await.ok);
    for op in APPROVAL_ONLY {
        let refused = greeted.call(op, json!({}), None).await;
        assert_eq!(error_of(&refused).0, "approval_channel_required", "{op}");
    }
    // Authenticated with the built-in principal's every capability: the same.
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&credential).await.ok);
    let shown = show(&mut cli).await;
    let refused = cli
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "confirm", Value::Null), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "approval_channel_required");
    assert_eq!(temp.open_store().records().unwrap().len(), 3);
    running.stop().await;
}

#[tokio::test]
async fn decisions_of_the_wrong_shape_and_stale_decisions_are_refused() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    let destructive = String::from_utf8(bytes)
        .unwrap()
        .replace("risk: low", "risk: destructive")
        .replace(COMMAND_ID, "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0000")
        .replace("name: base-command", "name: destructive");
    temp.write_command("destructive", destructive.as_bytes());
    temp.write_command(
        "asks",
        &support::touch_id(support::variant("0001", "asks", "[\"/usr/bin/true\"]")),
    );
    let running = start_runtime(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = show(&mut app).await;

    // A decision is sent only after hello: as a first frame it is refused like any other.
    let mut early = Client::connect(&running.approval_socket()).await;
    let refused = early.call("decision.reject", json!({}), None).await;
    assert_eq!(error_of(&refused).0, "session_not_ready");
    assert_eq!(early.next_object().await, None);

    // Missing and unknown members.
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": {"command_id": COMMAND_ID}}),
            None,
        )
        .await;
    let (code, field, _) = error_of(&refused);
    assert_eq!(code, "invalid_params");
    assert!(field.is_some_and(|f| f.starts_with("/params")), "{field:?}");
    let mut extra = decision(&shown, "confirm", Value::Null);
    extra["extra"] = json!(1);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": extra, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "invalid_params");

    // A scope with the wrong policy, a missing scope, a target with the wrong policy, and a
    // target naming an undeclared parameter.
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "confirm", json!({"kind": "any_valid"})), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/scope"));
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "allow_scoped", Value::Null), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/scope"));
    let mut targeted = decision(&shown, "confirm", Value::Null);
    targeted["target"] = json!({"kind": "inputs", "params": ["word"]});
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": targeted, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/target"));
    let mut targeted = decision(&shown, "confirm_target", Value::Null);
    targeted["target"] = json!({"kind": "inputs", "params": ["nope"]});
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": targeted, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/target/params"));

    // Digests that are not the file's current ones.
    let mut stale = decision(&shown, "confirm", Value::Null);
    stale["executable_digest"] = json!("0".repeat(64));
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": stale, "presence": null}),
            None,
        )
        .await;
    let (code, _, details) = error_of(&refused);
    assert_eq!(code, "revision_conflict");
    assert_eq!(details["current_revision"], shown["full_file_revision"]);

    // A destructive file that leaves `run` out is `touch_id`, so `allow_scoped` isn't what it records.
    let destructive_shown = app
        .call(
            "command.show",
            json!({"command": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0000"}),
            None,
        )
        .await
        .result
        .unwrap();
    let mut below = decision(
        &destructive_shown,
        "allow_scoped",
        json!({"kind": "any_valid"}),
    );
    below["command_id"] = json!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0000");
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": below, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/policy"));

    // Anything but what the file's run setting records: `automatic` as `allow_scoped` with an
    // `any_valid` scope, `touch_id` as `confirm` with no scope or target.
    let exact = json!({"kind": "exact", "inputs": {"word": "hello"}});
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision(&shown, "allow_scoped", exact), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/scope"));
    let mut targeted = decision(&shown, "confirm_target", Value::Null);
    targeted["target"] = json!({"kind": "inputs", "params": ["word"]});
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": targeted, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/decision/policy"));
    let asks_id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0001";
    let asks_shown = app
        .call("command.show", json!({"command": asks_id}), None)
        .await
        .result
        .unwrap();
    for (policy, scope) in [
        ("allow_scoped", json!({"kind": "any_valid"})),
        ("confirm_target", Value::Null),
    ] {
        let mut asks = decision(&asks_shown, policy, scope);
        asks["command_id"] = json!(asks_id);
        let refused = app
            .call(
                "decision.admit",
                json!({"decision": asks, "presence": null}),
                None,
            )
            .await;
        assert_eq!(
            error_of(&refused).1,
            Some("/params/decision/policy"),
            "{policy}"
        );
    }

    // An unknown command.
    let mut unknown = decision(&shown, "confirm", Value::Null);
    unknown["command_id"] = json!("00000000-0000-4000-8000-000000000000");
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": unknown, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "command_not_found");

    // Nothing above appended a record beyond the three the start wrote.
    assert_eq!(temp.open_store().records().unwrap().len(), 3);

    // The approval session never authenticates by credential.
    let refused = app
        .call(
            "session.authenticate",
            json!({"principal_id": "prn_00000000000000000000000000", "proof": "x"}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "session_not_ready");
    running.stop().await;
}

#[tokio::test]
async fn presence_binds_one_decision_once_within_its_lifetime() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let shared_clock: Arc<dyn overcoil_runtime::clock::Clock> = clock.clone();
    let running =
        overcoil_runtime::serve::start(temp.config_with(FakeVerifier::accepting(), shared_clock))
            .await
            .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = show(&mut app).await;
    let scoped = decision(&shown, "allow_scoped", json!({"kind": "any_valid"}));

    // Without an assertion.
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": null}),
            None,
        )
        .await;
    let (code, _, details) = error_of(&refused);
    assert_eq!(
        (code, details["reason"].as_str()),
        ("presence_required", Some("missing"))
    );

    let issued = app
        .call("decision.challenge", json!({"decision": scoped}), None)
        .await
        .result
        .unwrap();
    let challenge = issued["challenge"].clone();
    assert_eq!(challenge["issued_at"], "2026-03-02T09:04:00Z");
    assert_eq!(challenge["expires_at"], "2026-03-02T09:06:00Z");
    let assertion = |challenge_value: &Value, fingerprint: &Value| {
        json!({
            "presence_assertion": 1,
            "challenge": challenge_value,
            "decision_fingerprint": fingerprint,
            "method": "password",
            "authenticated_at": "2026-03-02T09:04:30Z",
        })
    };
    let refusal = |response: &Response| {
        let (code, _, details) = error_of(response);
        assert_eq!(code, "presence_required");
        details["reason"].as_str().unwrap().to_owned()
    };

    // A challenge the runtime never issued.
    let never = assertion(
        &json!("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"),
        &challenge["decision_fingerprint"],
    );
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": never}),
            None,
        )
        .await;
    assert_eq!(refusal(&refused), "unknown_challenge");

    // An assertion for another decision: the fingerprint of a retention decision.
    let other = app
        .call(
            "decision.challenge",
            json!({"retention": {
                "artifact_budget_bytes": null, "artifact_max_age_ms": null, "command_id": null,
                "metadata_only": false, "run_max_age_ms": null, "run_max_count": 10,
                "run_max_output_bytes": null,
            }}),
            None,
        )
        .await
        .result
        .unwrap();
    let mismatched = assertion(
        &challenge["challenge"],
        &other["challenge"]["decision_fingerprint"],
    );
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": mismatched}),
            None,
        )
        .await;
    assert_eq!(refusal(&refused), "decision_mismatch");

    // The wrong shape is invalid_params, before any rule runs.
    let mut malformed = assertion(&challenge["challenge"], &challenge["decision_fingerprint"]);
    malformed["method"] = json!("shout");
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": malformed}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "invalid_params");

    // At the last second of its lifetime the challenge is live; one second later it is not.
    clock.0.store(NOW_MS + 120_000, Ordering::SeqCst);
    let good = assertion(&challenge["challenge"], &challenge["decision_fingerprint"]);
    let late = app
        .call("decision.challenge", json!({"decision": scoped}), None)
        .await
        .result
        .unwrap();
    clock.0.store(NOW_MS + 120_001, Ordering::SeqCst);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": good}),
            None,
        )
        .await;
    assert_eq!(refusal(&refused), "expired");
    let good = assertion(
        &late["challenge"]["challenge"],
        &late["challenge"]["decision_fingerprint"],
    );
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": good}),
            None,
        )
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    assert_eq!(
        admitted.result.unwrap()["recorded_at"],
        "2026-03-02T09:06:00.001Z"
    );

    // The challenge is consumed by the append: the same assertion is `used` now.
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": good}),
            None,
        )
        .await;
    assert_eq!(refusal(&refused), "used");
    let store = temp.open_store();
    assert_eq!(store.records().unwrap().len(), 4);
    let row = store
        .challenge(late["challenge"]["challenge"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(row.consumed);
    running.stop().await;
}

/// Every approval takes presence, whatever it grants: the first, which grants the secret the
/// file names, one that keeps the grants of the approval in force, and one after a revocation
/// are each refused without an assertion and for every bad one, and each appends its
/// generation with a good one.
#[tokio::test]
async fn every_admission_needs_presence_whatever_it_grants() {
    let temp = Temp::new();
    // The file names a secret, so every approval of it grants that secret.
    let named = String::from_utf8(base_command())
        .unwrap()
        .replace(
            "risk: low\n",
            "risk: low\nenv:\n  SERVICE_TOKEN: {secret: fake_service_token}\n",
        )
        .into_bytes();
    temp.write_command("base", &named);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let shared_clock: Arc<dyn overcoil_runtime::clock::Clock> = clock.clone();
    let running =
        overcoil_runtime::serve::start(temp.config_with(FakeVerifier::accepting(), shared_clock))
            .await
            .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = show(&mut app).await;
    let mut granting = decision(&shown, "allow_scoped", json!({"kind": "any_valid"}));
    granting["secret_grants"] =
        json!([{"slot": "fake_service_token", "variable": "SERVICE_TOKEN"}]);

    let issued = support::issue_challenge(&mut app, "decision", &granting).await;
    let consumed = support::answering(&issued);
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": granting, "presence": consumed}),
            None,
        )
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    assert_eq!(admitted.result.unwrap()["generation"], 1);

    // A first grant, the same grant kept by the next generation, and the same grant again once
    // a revocation withdrew the approval that named it.
    for (generation, revoke_first) in [(2, false), (3, false), (4, true)] {
        if revoke_first {
            let revoked = app
                .call(
                    "decision.revoke_admission",
                    json!({"command_id": COMMAND_ID}),
                    None,
                )
                .await;
            assert!(revoked.ok, "{:?}", revoked.error);
        }
        support::refuses_every_bad_assertion(
            &mut app,
            &temp,
            &clock,
            "decision.admit",
            "decision",
            &granting,
            &consumed,
        )
        .await;
        let admitted = app.admit(json!({"decision": granting})).await;
        assert!(admitted.ok, "{:?}", admitted.error);
        assert_eq!(admitted.result.unwrap()["generation"], generation);
    }
    running.stop().await;
}

#[tokio::test]
async fn a_rejection_stores_the_note_and_the_proposal_reads_as_rejected() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);

    let refused = app
        .call(
            "decision.reject",
            json!({"command_id": COMMAND_ID, "note": ""}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).1, Some("/params/note"));
    let refused = app
        .call(
            "decision.reject",
            json!({"command_id": COMMAND_ID, "note": "x".repeat(16_385)}),
            None,
        )
        .await;
    let (code, _, details) = error_of(&refused);
    assert_eq!(code, "too_large");
    assert_eq!(
        details,
        &json!({"limit": 16_384, "unit": "bytes"})
            .as_object()
            .cloned()
            .unwrap()
    );
    let refused = app
        .call(
            "decision.reject",
            json!({"command_id": "00000000-0000-4000-8000-000000000000", "note": "no"}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "command_not_found");

    let rejected = app
        .call(
            "decision.reject",
            json!({"command_id": COMMAND_ID, "note": "Print two words, not one."}),
            None,
        )
        .await;
    assert!(rejected.ok, "{:?}", rejected.error);
    let rejected = rejected.result.unwrap();
    assert_eq!(
        rejected["full_file_revision"],
        overcoil_format::full_file_revision(&bytes)
    );
    assert_eq!(show(&mut app).await["review_state"], "rejected");
    let listing = app
        .call("command.list", json!({"review_states": ["rejected"]}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"].as_array().unwrap().len(), 1);

    let store = temp.open_store();
    let notes = store.review_notes().unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].note, "Print two words, not one.");
    assert_eq!(
        store.records().unwrap().len(),
        3,
        "rejection appends no record"
    );
    running.stop().await;
}

#[tokio::test]
async fn an_admitted_command_scoped_exactly_still_reads_back_its_scope() {
    // The store API's admissions and the endpoint's agree on what a scope is.
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &bytes,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
    }
    let running = start_runtime(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = show(&mut app).await;
    assert_eq!(shown["review_state"], "approved");
    assert_eq!(shown["effective_policy"], "allow_scoped");
    // The next generation the endpoint would append is 2, and it records the file's run
    // setting, which an exact scope no longer is.
    let issued = app
        .call(
            "decision.challenge",
            json!({"decision": decision(&shown, "allow_scoped", json!({"kind": "any_valid"}))}),
            None,
        )
        .await;
    assert!(issued.ok, "{:?}", issued.error);
    assert_eq!(issued.result.unwrap()["payload"]["generation"], 2);
    running.stop().await;
}

/// `spec/policy/gates.md`: the app principal, verified by its code signature on the approval
/// endpoint and holding no enrollment record, passes the caller gate as if it were enrolled with
/// `runs.request`: its forecast passes the gate, and a run it requests is recorded against its own
/// `principals` row, waits for the confirmation its run setting asks for, and runs once confirmed.
/// Another principal whose enrollment no longer grants `runs.request` is still refused, and one
/// whose enrollment was revoked can no longer act at all.
#[tokio::test]
async fn the_app_passes_the_caller_gate_and_other_principals_still_need_the_capability() {
    let temp = Temp::new();
    temp.write_command("base", &support::touch_id(base_command()));
    let running = start_runtime(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let gate = |preview: &serde_json::Map<String, Value>, name: &str| {
        preview["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|gate| gate["gate"] == name)
            .unwrap()["status"]
            .clone()
    };
    let preview = app
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(gate(&preview, "caller"), "pass");
    assert_eq!(
        gate(&preview, "admission"),
        "fail",
        "every other gate applies"
    );

    let shown = show(&mut app).await;
    let admitted = app
        .admit(json!({"decision": decision(&shown, "confirm", Value::Null)}))
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let requested = app
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "from-app"}, "expected_schema_digest": null}),
            Some("app-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let requested = requested.result.unwrap();
    assert_eq!(
        requested["state"], "awaiting_confirmation",
        "the run setting still applies"
    );
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    let pending = app
        .call("run.pending", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        pending["runs"][0]["requested_by"],
        json!({"principal_id": "prn_00000000000000000000000000", "name": "app"})
    );
    assert!(app.confirm_pending(&run_id).await.ok);
    let run = app.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(run["request_id"], "app-1");
    let output = app
        .call("run.output", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(output["chunks"][0]["data"], "from-app");
    // The same request ID replays the run rather than making another.
    let replayed = app
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "from-app"}, "expected_schema_digest": null}),
            Some("app-1"),
        )
        .await;
    assert_eq!(replayed.result.unwrap()["run_id"], run_id.as_str());
    assert_eq!(replayed.deduplicated, Some(true));
    running.stop().await;
    let app_row = temp
        .open_store()
        .principal("prn_00000000000000000000000000")
        .unwrap()
        .expect("the runtime wrote the app principal's row");
    assert_eq!(app_row.kind, overcoil_protocol::ops::ClientKind::App);

    // The built-in principal's enrollment is replaced by one without runs.request.
    let credential = temp.credential();
    {
        let mut store = temp.open_store();
        let mut narrowed = store
            .records()
            .unwrap()
            .into_iter()
            .rev()
            .find_map(|record| match record.payload {
                Payload::ClientEnrollment(enrollment)
                    if enrollment.principal_id == credential.principal_id =>
                {
                    Some(enrollment)
                }
                _ => None,
            })
            .unwrap();
        narrowed
            .capabilities
            .retain(|capability| *capability != Capability::RunsRequest);
        store
            .append(Payload::ClientEnrollment(narrowed), NOW_MS)
            .unwrap();
    }
    let running = start_runtime(&temp).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&credential).await.ok);
    let refused = cli
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("cli-1"),
        )
        .await;
    assert_eq!(error_of(&refused).0, "capability_denied");
    running.stop().await;

    // Revoked: the principal can't even authenticate, so no run of its reaches a gate.
    {
        let mut store = temp.open_store();
        store
            .append(
                Payload::Revocation(Revocation {
                    capability: None,
                    command_id: None,
                    generation: None,
                    output_folder_id: None,
                    principal_id: Some(credential.principal_id.clone()),
                    root_id: None,
                    running_flows: None,
                    schedule_id: None,
                    subject: RevocationSubject::ClientEnrollment,
                }),
                NOW_MS,
            )
            .unwrap();
    }
    let running = start_runtime(&temp).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    let refused = cli.authenticate(&credential).await;
    assert_eq!(error_of(&refused).0, "client_revoked");
    running.stop().await;
    // Every start writes the app's row only when it is missing, so it is the same row.
    assert_eq!(
        temp.open_store()
            .principal("prn_00000000000000000000000000")
            .unwrap(),
        Some(app_row)
    );
}

/// A new approval records the file's run setting as `policies.json` records it, walking the
/// registry's `run_settings` for every `risk`: a file that writes each setting is approved with
/// its row's policy and scope whatever its `risk`, and refused at `policy` under every other
/// row's. A destructive file that leaves `run` out is `touch_id`, so it is approved as `confirm`
/// and refused as `allow_scoped`; one that writes `run: automatic` is approved as
/// `allow_scoped` and its run goes through with no confirmation.
#[tokio::test]
async fn an_approval_records_the_files_run_setting() {
    let registry = overcoil_fixtures::spec_json("policy/policies.json").unwrap();
    let rows = registry["run_settings"].as_array().unwrap().clone();
    assert!(!rows.is_empty());
    let temp = Temp::new();
    let risks = ["low", "confirm", "destructive"];
    let cases: Vec<(&str, &Value)> = risks
        .iter()
        .flat_map(|risk| rows.iter().map(move |row| (*risk, row)))
        .collect();
    let id = |index: usize| format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{:04}", 10 + index);
    for (index, (risk, row)) in cases.iter().enumerate() {
        let run = row["run"].as_str().unwrap();
        let text = String::from_utf8(support::variant(
            &format!("{:04}", 10 + index),
            &format!("runs-{risk}-{}", run.replace('_', "-")),
            "[\"/usr/bin/true\"]",
        ))
        .unwrap()
        .replace("risk: low\n", &format!("risk: {risk}\nrun: {run}\n"));
        temp.write_command(&format!("runs-{index}"), text.as_bytes());
    }
    let destructive = String::from_utf8(support::variant("0030", "erases", "[\"/usr/bin/true\"]"))
        .unwrap()
        .replace("risk: low\n", "risk: destructive\n");
    temp.write_command("erases", destructive.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);

    for (index, (risk, row)) in cases.iter().enumerate() {
        let command_id = id(index);
        let shown = app
            .call("command.show", json!({"command": command_id}), None)
            .await
            .result
            .unwrap();
        let decided = |policy: &Value, scope: &Value| {
            let scope = match scope {
                Value::String(kind) => json!({"kind": kind}),
                other => other.clone(),
            };
            let mut decided = decision(&shown, policy.as_str().unwrap(), scope);
            decided["command_id"] = json!(command_id);
            decided
        };
        for other in rows.iter().filter(|other| other["policy"] != row["policy"]) {
            let refused = app
                .call(
                    "decision.admit",
                    json!({"decision": decided(&other["policy"], &other["scope"]), "presence": null}),
                    None,
                )
                .await;
            assert_eq!(
                error_of(&refused).1,
                Some("/params/decision/policy"),
                "{risk} {row} as {other}"
            );
        }
        let admitted = app
            .admit(json!({"decision": decided(&row["policy"], &row["scope"])}))
            .await;
        assert!(admitted.ok, "{risk} {row}: {:?}", admitted.error);
        let records = temp.open_store().records().unwrap();
        let Some(Payload::Admission(admission)) = records.last().map(|r| &r.payload) else {
            panic!("{risk} {row}: an admission was appended");
        };
        assert_eq!(admission.policy.as_str(), row["policy"], "{risk} {row}");
        assert_eq!(
            serde_json::to_value(&admission.scope).unwrap(),
            match &row["scope"] {
                Value::String(kind) => json!({"kind": kind}),
                other => other.clone(),
            },
            "{risk} {row}"
        );
    }

    let erases = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0030";
    let shown = app
        .call("command.show", json!({"command": erases}), None)
        .await
        .result
        .unwrap();
    let mut scoped = decision(&shown, "allow_scoped", json!({"kind": "any_valid"}));
    scoped["command_id"] = json!(erases);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": null}),
            None,
        )
        .await;
    assert_eq!(
        error_of(&refused).1,
        Some("/params/decision/policy"),
        "a destructive file that leaves run out asks on every run"
    );
    let mut confirmed = decision(&shown, "confirm", Value::Null);
    confirmed["command_id"] = json!(erases);
    let admitted = app.admit(json!({"decision": confirmed})).await;
    assert!(admitted.ok, "{:?}", admitted.error);

    // The destructive command its file runs `automatic` goes through with no confirmation.
    let automatic = cases
        .iter()
        .position(|(risk, row)| *risk == "destructive" && row["run"] == "automatic")
        .unwrap();
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    let requested = cli
        .call(
            "run.request",
            json!({"command": id(automatic), "inputs": {}, "expected_schema_digest": null}),
            Some("destructive-automatic"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let run_id = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = cli.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2, a changed `run` setting can't reuse an old approval: the command approved
/// to run on its own, its file then changed to `run: touch_id`, is refused with `not_approved`
/// and runs nothing, the version approved before included, until the person approves the new
/// version with one tap; its run then waits for the person.
#[tokio::test]
async fn a_changed_run_setting_needs_a_new_approval_and_never_runs_the_old_version() {
    let temp = Temp::new();
    let approved = base_command();
    temp.write_command("base", &approved);
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &approved,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
    }
    let asking = support::touch_id(approved.clone());
    assert_ne!(
        overcoil_format::parse_document(&asking)
            .document
            .unwrap()
            .executable_digest(),
        overcoil_format::parse_document(&approved)
            .document
            .unwrap()
            .executable_digest(),
        "the run setting is in the executable digest"
    );
    temp.write_command("base", &asking);
    let running = start_runtime(&temp).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    let request = |id: &'static str| json!({"command": "base-command", "inputs": {"word": id}, "expected_schema_digest": null});
    let refused = cli.call("run.request", request("old"), Some("old")).await;
    let (code, _, details) = error_of(&refused);
    assert_eq!(
        (code, details["reason"].as_str()),
        ("not_approved", Some("changed_since_approval"))
    );
    let db = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
    let spawned: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE state NOT IN ('rejected', 'cancelled')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(spawned, 0, "nothing ran in the new version's place");

    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = show(&mut app).await;
    assert_eq!(shown["review_state"], "needs_review");
    let admitted = app
        .admit(json!({"decision": decision(&shown, "confirm", Value::Null)}))
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let requested = cli.call("run.request", request("new"), Some("new")).await;
    assert_eq!(
        requested.result.unwrap()["state"],
        "awaiting_confirmation",
        "the new version asks on every run"
    );
    running.stop().await;
}
