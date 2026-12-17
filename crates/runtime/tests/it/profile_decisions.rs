//! Profile decisions over the real sockets: creating, editing and deleting a profile on the
//! approval endpoint, the checks each one makes before it appends anything, human presence when
//! an admitted command names the profile, the commands that then need acknowledgment, and a
//! deleted profile's name taking the revision after the deleted one.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::{Config, Running, start};
use overcoil_store::policy::Payload;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0101";

    /// A command that prints its environment and lists `profiles`, and asks before every run.
    pub fn profiled(id_suffix: &str, name: &str, profiles: &[&str]) -> Vec<u8> {
        let listed: String = profiles
            .iter()
            .map(|profile| format!("  - {profile}\n"))
            .collect();
        let text = String::from_utf8(variant(id_suffix, name, "[\"/usr/bin/env\"]")).unwrap();
        support::touch_id(
            text.replace(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\nprofiles:\n{listed}"),
            )
            .into_bytes(),
        )
    }

    pub fn config(temp: &Temp) -> Config {
        temp.config()
    }

    pub async fn app_client(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub fn tools(format: &str) -> Value {
        json!({
            "overcoil_profile": 1,
            "path_prepend": ["/opt/tools/bin"],
            "pass": [],
            "set": {"REPORT_FORMAT": format}
        })
    }

    pub fn save(name: &str, base_revision: Option<u64>, profile: Value) -> Value {
        json!({"name": name, "base_revision": base_revision, "profile": profile})
    }

    pub fn delete(name: &str, revision: u64) -> Value {
        json!({"name": name, "revision": revision})
    }

    pub fn error_of(response: &Response) -> (&str, Option<&str>, &Map<String, Value>) {
        let error = response.error.as_ref().expect("an error response");
        (error.code.as_str(), error.field.as_deref(), &error.details)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// Asks for the challenge that binds the decision, and returns the challenge and the
    /// assertion the app would send after authenticating the person.
    pub async fn assertion_for(app: &mut Client, member: &str, decision: &Value) -> (Value, Value) {
        let issued = ok(app
            .call("decision.challenge", json!({ member: decision }), None)
            .await);
        let challenge = issued["challenge"].clone();
        let assertion = json!({
            "presence_assertion": 1,
            "challenge": challenge["challenge"],
            "decision_fingerprint": challenge["decision_fingerprint"],
            "method": "biometry",
            "authenticated_at": challenge["issued_at"],
        });
        (Value::Object(issued), assertion)
    }

    /// The admission of the command's current content under `confirm` with the profiles.
    pub async fn admission(app: &mut Client, command: &str, profiles: Value) -> Value {
        let shown = ok(app
            .call("command.show", json!({"command": command}), None)
            .await);
        json!({
            "command_id": shown["id"],
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": profiles,
            "secret_grants": [],
        })
    }

    pub async fn admit(app: &mut Client, command: &str, profiles: Value) -> Response {
        let decision = admission(app, command, profiles).await;
        app.admit(json!({"decision": decision})).await
    }

    /// Requests a run and returns the refusal, or confirms it through the app and waits for it
    /// and returns its state.
    pub async fn run(
        client: &mut Client,
        app: &mut Client,
        command: &str,
        request_id: &str,
    ) -> String {
        let requested = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        match requested.error {
            Some(error) => format!("{}: {}", error.code, error.details["reason"]),
            None => {
                let run_id = requested.result.unwrap()["run_id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                assert!(app.confirm_pending(&run_id).await.ok);
                client.wait_for_run(&run_id).await["state"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
        }
    }

    /// The payloads of the current chain, in order.
    pub fn payloads(temp: &Temp) -> Vec<Payload> {
        temp.open_store()
            .records()
            .unwrap()
            .into_iter()
            .map(|record| record.payload)
            .collect()
    }
}

use helpers::*;

#[tokio::test]
async fn a_profile_is_created_edited_and_deleted_as_human_decisions() {
    let temp = Temp::new();
    temp.write_command("env", &profiled("0101", "show-env", &["tools"]));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(config(&temp)).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let start_records = payloads(&temp).len();

    // Creating a profile no admitted command names needs no presence.
    let created = ok(app
        .call(
            "decision.profile_save",
            json!({"decision": save("tools", None, tools("text")), "presence": null}),
            None,
        )
        .await);
    assert_eq!(created["name"], "tools");
    assert_eq!(created["revision"], 1);
    assert_eq!(created["needs_acknowledgment"], json!([]));
    assert_eq!(created["decision_fingerprint"].as_str().unwrap().len(), 64);
    let Some(Payload::ProfileDefinition(definition)) = payloads(&temp).last().cloned() else {
        panic!("a profile_definition");
    };
    assert_eq!(
        (definition.name.as_str(), definition.revision),
        ("tools", 1)
    );
    assert_eq!(created["seq"], json!(start_records + 1));
    let shown = ok(app
        .call("profile.show", json!({"name": "tools"}), None)
        .await);
    assert_eq!(shown["profile"], tools("text"));
    assert_eq!(shown["preset"], Value::Null);

    // Checks that refuse before anything is appended.
    let refusals = [
        (
            save("tools", None, tools("text")),
            "revision_conflict",
            Some("/params/decision"),
        ),
        (
            save("tools", Some(5), tools("text")),
            "revision_conflict",
            Some("/params/decision"),
        ),
        (
            save("absent", Some(1), tools("text")),
            "revision_conflict",
            Some("/params/decision"),
        ),
        (
            save("Tools", None, tools("text")),
            "invalid_params",
            Some("/params/decision/name"),
        ),
        (
            save(
                "other",
                None,
                json!({"overcoil_profile": 1, "path_prepend": ["bin"], "pass": [], "set": {}}),
            ),
            "invalid_params",
            Some("/params/decision/profile/path_prepend/0"),
        ),
        (
            save(
                "other",
                None,
                json!({"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {"HOME": "/tmp"}}),
            ),
            "invalid_params",
            Some("/params/decision/profile/set/HOME"),
        ),
        (
            save(
                "other",
                None,
                json!({"overcoil_profile": 1, "path_prepend": [], "pass": ["DYLD_INSERT_LIBRARIES"], "set": {}}),
            ),
            "invalid_params",
            Some("/params/decision/profile/pass/0"),
        ),
    ];
    for (decision, code, field) in refusals {
        let refused = app
            .call(
                "decision.profile_save",
                json!({"decision": decision, "presence": null}),
                None,
            )
            .await;
        assert_eq!(
            (error_of(&refused).0, error_of(&refused).1),
            (code, field),
            "{decision}"
        );
    }
    let stale = app
        .call(
            "decision.profile_save",
            json!({"decision": save("tools", Some(5), tools("text")), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&stale).2["current_revision"], "1");
    let absent = app
        .call(
            "decision.profile_save",
            json!({"decision": save("absent", Some(1), tools("text")), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&absent).2["current_revision"], Value::Null);
    let protected = app
        .call(
            "decision.profile_save",
            json!({"decision": save("other", None, json!({"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {"HOME": "/tmp"}})), "presence": null}),
            None,
        )
        .await;
    let message = &protected.error.as_ref().unwrap().message;
    assert!(message.contains("HOME"), "{message}");
    let refused = app
        .call(
            "decision.profile_save",
            json!({"decision": {"name": "tools", "profile": tools("text")}, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "invalid_params");
    let refused = app
        .call(
            "decision.challenge",
            json!({"profile_save": save("tools", Some(1), tools("x")), "profile_delete": delete("tools", 1)}),
            None,
        )
        .await;
    assert_eq!(
        error_of(&refused),
        ("invalid_params", Some("/params"), &Map::new())
    );
    assert_eq!(payloads(&temp).len(), start_records + 1);

    // The person approves the command with the profile at revision 1, and it runs.
    ok(admit(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 1}]),
    )
    .await);
    assert_eq!(
        run(&mut client, &mut app, "show-env", "r-1").await,
        "succeeded"
    );

    // Editing a profile an admitted command names needs presence.
    let edit = save("tools", Some(1), tools("markdown"));
    let refused = app
        .call(
            "decision.profile_save",
            json!({"decision": edit, "presence": null}),
            None,
        )
        .await;
    assert_eq!(
        (
            error_of(&refused).0,
            error_of(&refused).2["reason"].as_str()
        ),
        ("presence_required", Some("missing"))
    );
    let (issued, assertion) = assertion_for(&mut app, "profile_save", &edit).await;
    assert_eq!(issued["payload"]["kind"], "profile_definition");
    assert_eq!(issued["payload"]["revision"], 2);
    // An assertion for the edit can't carry another decision.
    let refused = app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("tools", 1), "presence": assertion}),
            None,
        )
        .await;
    assert_eq!(
        (
            error_of(&refused).0,
            error_of(&refused).2["reason"].as_str()
        ),
        ("presence_required", Some("decision_mismatch"))
    );
    let edited = ok(app
        .call(
            "decision.profile_save",
            json!({"decision": edit, "presence": assertion}),
            None,
        )
        .await);
    assert_eq!(edited["revision"], 2);
    assert_eq!(edited["needs_acknowledgment"], json!([COMMAND_ID]));
    assert_eq!(
        edited["decision_fingerprint"],
        issued["challenge"]["decision_fingerprint"]
    );
    let replayed = app
        .call(
            "decision.profile_save",
            json!({"decision": edit, "presence": assertion}),
            None,
        )
        .await;
    assert_eq!(error_of(&replayed).0, "revision_conflict");

    // The command waits for the person's acknowledgment, which is a new admission.
    assert_eq!(
        run(&mut client, &mut app, "show-env", "r-2").await,
        "not_approved: \"needs_acknowledgment\""
    );
    let stale = admit(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 1}]),
    )
    .await;
    assert_eq!(error_of(&stale).0, "revision_conflict");
    ok(admit(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 2}]),
    )
    .await);
    assert_eq!(
        run(&mut client, &mut app, "show-env", "r-3").await,
        "succeeded"
    );

    // Deleting it: the revision the person saw, and presence, as for an edit.
    let refused = app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("tools", 1), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "revision_conflict");
    assert_eq!(error_of(&refused).2["current_revision"], "2");
    let refused = app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("tools", 2), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).2["reason"], "missing");
    let before = payloads(&temp).len();
    let (issued, assertion) = assertion_for(&mut app, "profile_delete", &delete("tools", 2)).await;
    assert_eq!(
        issued["payload"],
        json!({"kind": "profile_deletion", "name": "tools", "revision": 2})
    );
    let deleted = ok(app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("tools", 2), "presence": assertion}),
            None,
        )
        .await);
    assert_eq!(deleted["revision"], 2);
    assert_eq!(deleted["needs_acknowledgment"], json!([COMMAND_ID]));
    assert_eq!(payloads(&temp).len(), before + 1);
    let listed = ok(app.call("profile.list", json!({}), None).await);
    assert!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["stored"] == false && item["name"] != "tools"),
        "{listed:?}"
    );
    let refused = app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("tools", 2), "presence": null}),
            None,
        )
        .await;
    assert_eq!(
        (
            error_of(&refused).0,
            error_of(&refused).2["resource"].as_str()
        ),
        ("not_found", Some("profile"))
    );
    assert_eq!(
        run(&mut client, &mut app, "show-env", "r-4").await,
        "not_approved: \"needs_acknowledgment\""
    );

    // Created again under the name, the profile takes the revision after the deleted one, and
    // still needs presence because the command's admission names it.
    let again = save("tools", None, tools("csv"));
    let refused = app
        .call(
            "decision.profile_save",
            json!({"decision": again, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).2["reason"], "missing");
    let (_, assertion) = assertion_for(&mut app, "profile_save", &again).await;
    let recreated = ok(app
        .call(
            "decision.profile_save",
            json!({"decision": again, "presence": assertion}),
            None,
        )
        .await);
    assert_eq!(recreated["revision"], 3);
    assert_eq!(
        run(&mut client, &mut app, "show-env", "r-5").await,
        "not_approved: \"needs_acknowledgment\""
    );
    ok(admit(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 3}]),
    )
    .await);
    assert_eq!(
        run(&mut client, &mut app, "show-env", "r-6").await,
        "succeeded"
    );

    // The protocol endpoint serves none of it, whatever the principal.
    for op in ["decision.profile_save", "decision.profile_delete"] {
        let refused = client
            .call(
                op,
                json!({"decision": delete("tools", 3), "presence": null}),
                None,
            )
            .await;
        assert_eq!(error_of(&refused).0, "approval_channel_required", "{op}");
    }
    running.stop().await;
}

#[tokio::test]
async fn a_deleted_preset_profile_is_offered_again_at_the_next_revision() {
    let temp = Temp::new();
    temp.write_command("env", &profiled("0101", "show-env", &["homebrew"]));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(config(&temp)).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;

    // A preset nobody granted isn't stored: there is nothing to edit or delete yet.
    let refused = app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("homebrew", 1), "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "not_found");
    ok(admit(
        &mut app,
        "show-env",
        json!([{"name": "homebrew", "revision": 1}]),
    )
    .await);

    let (_, assertion) = assertion_for(&mut app, "profile_delete", &delete("homebrew", 1)).await;
    ok(app
        .call(
            "decision.profile_delete",
            json!({"decision": delete("homebrew", 1), "presence": assertion}),
            None,
        )
        .await);

    // The preview offers the preset again, at the revision after the deleted one, and a new
    // admission stores it there with its origin. The forecast names the profile the admission
    // no longer covers.
    let previewed = ok(client
        .call(
            "run.preview",
            json!({"command": "show-env", "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await);
    assert_eq!(
        previewed["resolved"]["profiles"],
        json!([{"name": "homebrew", "revision": 2}])
    );
    let admission_gate = previewed["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gate| gate["gate"] == "admission")
        .unwrap()
        .clone();
    assert_eq!(
        (
            admission_gate["code"].clone(),
            admission_gate["details"].clone()
        ),
        (
            json!("not_approved"),
            json!({"reason": "needs_acknowledgment", "profile": "homebrew"})
        )
    );
    // `profile.show` offers it at that revision too, unstored and named by its preset.
    let offered = ok(app
        .call("profile.show", json!({"name": "homebrew"}), None)
        .await);
    assert_eq!(
        (
            offered["revision"].clone(),
            offered["stored"].clone(),
            offered["preset"].clone()
        ),
        (json!(2), json!(false), json!("homebrew"))
    );
    let stale = admit(
        &mut app,
        "show-env",
        json!([{"name": "homebrew", "revision": 1}]),
    )
    .await;
    assert_eq!(error_of(&stale).0, "revision_conflict");
    // The admission that stores the preset again needs presence, as every admission does.
    let decision = admission(
        &mut app,
        "show-env",
        json!([{"name": "homebrew", "revision": 2}]),
    )
    .await;
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await;
    assert_eq!(
        (
            error_of(&refused).0,
            error_of(&refused).2["reason"].as_str()
        ),
        ("presence_required", Some("missing"))
    );
    let (_, assertion) = assertion_for(&mut app, "decision", &decision).await;
    let admitted = ok(app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": assertion}),
            None,
        )
        .await);
    assert_eq!(admitted["generation"], 2);
    let shown = ok(app
        .call("profile.show", json!({"name": "homebrew"}), None)
        .await);
    assert_eq!(
        (shown["revision"].clone(), shown["preset"].clone()),
        (json!(2), json!("homebrew"))
    );
    assert_eq!(
        run(&mut client, &mut app, "show-env", "h-1").await,
        "succeeded"
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`: a profile saved or deleted invalidates at once the confirmations
/// of the runs that rely on it, and their runs are rejected with `confirmation_expired`.
#[tokio::test]
async fn a_profile_change_invalidates_the_waiting_runs_that_rely_on_it() {
    let temp = Temp::new();
    temp.write_command("env", &profiled("0101", "show-env", &["tools"]));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(config(&temp)).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    ok(app
        .call(
            "decision.profile_save",
            json!({"decision": save("tools", None, tools("text")), "presence": null}),
            None,
        )
        .await);
    ok(admit(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 1}]),
    )
    .await);
    let requested = ok(client
        .call(
            "run.request",
            json!({"command": "show-env", "inputs": {}, "expected_schema_digest": null}),
            Some("w-1"),
        )
        .await);
    assert_eq!(requested["state"], "awaiting_confirmation");
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    let pending = ok(app.call("run.pending", json!({}), None).await);
    assert_eq!(
        pending["runs"][0]["invocation"]["profiles"],
        json!([{"name": "tools", "revision": 1}])
    );

    let edit = save("tools", Some(1), tools("markdown"));
    let (_, assertion) = assertion_for(&mut app, "profile_save", &edit).await;
    ok(app
        .call(
            "decision.profile_save",
            json!({"decision": edit, "presence": assertion}),
            None,
        )
        .await);
    let run = ok(client
        .call("run.status", json!({"run_id": run_id}), None)
        .await)["run"]
        .clone();
    assert_eq!(run["state"], "rejected");
    assert_eq!(run["rejection"]["code"], "confirmation_expired");
    assert_eq!(
        ok(app.call("run.pending", json!({}), None).await)["runs"],
        json!([])
    );
    running.stop().await;
    assert_eq!(
        temp.open_store()
            .confirmation(&run_id)
            .unwrap()
            .unwrap()
            .state,
        "invalidated"
    );
}

/// Editing and deleting a profile an admitted command names each refuse every bad assertion,
/// appending nothing, and each is made once the assertion binds it.
#[tokio::test]
async fn a_profile_change_an_admitted_command_relies_on_refuses_every_bad_assertion() {
    let temp = Temp::new();
    temp.write_command("env", &profiled("0101", "show-env", &["tools"]));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = app_client(&running).await;

    // Creating the profile needs no presence; the assertion it carries anyway is consumed.
    let create = save("tools", None, tools("text"));
    let (_, used) = assertion_for(&mut app, "profile_save", &create).await;
    ok(app
        .call(
            "decision.profile_save",
            json!({"decision": create, "presence": used}),
            None,
        )
        .await);
    ok(admit(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 1}]),
    )
    .await);

    let edit = save("tools", Some(1), tools("markdown"));
    support::refuses_every_bad_assertion(
        &mut app,
        &temp,
        &clock,
        "decision.profile_save",
        "profile_save",
        &edit,
        &used,
    )
    .await;
    let (_, assertion) = assertion_for(&mut app, "profile_save", &edit).await;
    assert_eq!(
        ok(app
            .call(
                "decision.profile_save",
                json!({"decision": edit, "presence": assertion}),
                None,
            )
            .await)["revision"],
        2
    );

    // The command still names the profile, at revision 1: deleting it reaches that admission.
    let deletion = delete("tools", 2);
    support::refuses_every_bad_assertion(
        &mut app,
        &temp,
        &clock,
        "decision.profile_delete",
        "profile_delete",
        &deletion,
        &assertion,
    )
    .await;
    let (_, assertion) = assertion_for(&mut app, "profile_delete", &deletion).await;
    let deleted = ok(app
        .call(
            "decision.profile_delete",
            json!({"decision": deletion, "presence": assertion}),
            None,
        )
        .await);
    assert_eq!(deleted["needs_acknowledgment"], json!([COMMAND_ID]));
    running.stop().await;
}
