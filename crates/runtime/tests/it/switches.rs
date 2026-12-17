//! The Commands window's decisions over the real socket (`spec/policy/decisions.md`,
//! `decision.set_buttons` and a command's lifecycle; `spec/policy/presence.md`, in the Commands
//! window): a switch turned on over an approval that covers the file writes the line and
//! approves the written file with one Touch ID; one turned on otherwise writes the line with no
//! presence and leaves the version waiting for its tap; one turned off takes none and keeps the
//! approval; and enabling and restoring never commit without a valid presence assertion.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{
    Client, FakeClock, FakeVerifier, NOW_MS, Temp, answering, appended_and_consumed, base_command,
    start_runtime,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    /// A command that is no flow, so no switch re-acknowledges it.
    pub const OTHER_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0099";

    /// The base command, written and approved under `allow_scoped` for any valid input, as its
    /// `automatic` run setting records.
    pub fn approved(temp: &Temp, bytes: &[u8]) {
        temp.write_command("base", bytes);
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }

    pub async fn app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// The code and the details' `reason` of a refusal.
    pub fn refusal(response: &Response) -> (String, Option<String>) {
        let error = response.error.as_ref().expect("a refusal");
        (
            error.code.clone(),
            error
                .details
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    }

    pub async fn show(client: &mut Client) -> Map<String, Value> {
        ok(client
            .call("command.show", json!({"command": COMMAND_ID}), None)
            .await)
    }

    /// The file's current full-file revision, read from disk.
    pub fn revision(temp: &Temp) -> String {
        overcoil_format::full_file_revision(&fs::read(temp.root.join("base.md")).unwrap())
    }

    /// `decision.set_buttons` for the base command at the file's current revision.
    pub fn switch(temp: &Temp, buttons: Value) -> Value {
        json!({"command_id": COMMAND_ID, "buttons": buttons, "expected_revision": revision(temp)})
    }

    /// Sends `decision.set_buttons` with `presence`.
    pub async fn set(app: &mut Client, decision: &Value, presence: Value) -> Response {
        let mut params = decision.clone();
        params["presence"] = presence;
        app.call("decision.set_buttons", params, None).await
    }

    /// Requests a run of the base command and answers its final state.
    pub async fn run(
        client: &mut Client,
        request_id: &str,
    ) -> Result<String, (String, Option<String>)> {
        let requested = client
            .call(
                "run.request",
                json!({"command": COMMAND_ID, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        if !requested.ok {
            return Err(refusal(&requested));
        }
        let run_id = requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        Ok(client.wait_for_run(&run_id).await["state"]
            .as_str()
            .unwrap()
            .to_owned())
    }

    /// The `buttons` of the latest admission record of the base command, null when it has none.
    pub fn recorded_buttons(temp: &Temp) -> (u64, Value) {
        let db =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let record: String = db
            .query_row(
                "SELECT record_json FROM policy_records
                 WHERE kind = 'admission'
                   AND json_extract(record_json, '$.payload.command_id') = ?1
                 ORDER BY seq DESC LIMIT 1",
                [COMMAND_ID],
                |row| row.get(0),
            )
            .unwrap();
        let record: Value = serde_json::from_str(&record).unwrap();
        (
            record["payload"]["generation"].as_u64().unwrap(),
            record["payload"]
                .get("buttons")
                .cloned()
                .unwrap_or(Value::Null),
        )
    }
}

use helpers::*;

/// Turning a switch on for a command whose approval in force covers its file takes one Touch ID,
/// which approves the file as the switch writes it: the line added at the end of the
/// frontmatter, an admission at the next generation naming the written revision and its
/// buttons, and the command running at once.
#[tokio::test]
async fn a_switch_turned_on_over_an_approval_approves_its_own_write_with_one_touch_id() {
    let temp = Temp::new();
    let bytes = base_command();
    approved(&temp, &bytes);
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let decision = switch(&temp, json!(["raycast"]));

    // Without an assertion nothing is written or appended.
    let before = appended_and_consumed(&temp);
    let refused = set(&mut app, &decision, Value::Null).await;
    assert_eq!(
        refusal(&refused),
        ("presence_required".to_owned(), Some("missing".to_owned()))
    );
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), bytes);
    assert_eq!(appended_and_consumed(&temp), before);

    // The challenge binds the admission of the file as the switch will write it.
    let issued = ok(app
        .call("decision.challenge", json!({"set_buttons": decision}), None)
        .await);
    let written = String::from_utf8(bytes.clone()).unwrap().replacen(
        "    default: hello\n---\n",
        "    default: hello\nbuttons: [raycast]\n---\n",
        1,
    );
    let written_revision = overcoil_format::full_file_revision(written.as_bytes());
    assert_eq!(issued["payload"]["kind"], "admission");
    assert_eq!(issued["payload"]["generation"], 2);
    assert_eq!(issued["payload"]["buttons"], json!(["raycast"]));
    assert_eq!(
        issued["payload"]["full_file_revision"],
        written_revision.as_str()
    );
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), bytes);
    let presence = answering(&issued["challenge"]);
    let result = ok(set(&mut app, &decision, presence.clone()).await);
    assert_eq!(result["full_file_revision"], written_revision.as_str());
    assert_eq!(result["buttons"], json!(["raycast"]));
    assert!(result["seq"].is_u64(), "{result:?}");
    assert_eq!(
        String::from_utf8(fs::read(temp.root.join("base.md")).unwrap()).unwrap(),
        written,
        "the line is added at the end of the frontmatter and no other byte changes"
    );
    assert_eq!(recorded_buttons(&temp), (2, json!(["raycast"])));
    let shown = show(&mut app).await;
    assert_eq!(shown["review_state"], "approved");
    assert_eq!(shown["buttons"], json!(["raycast"]));
    assert_eq!(shown["current_revision"]["origin"], "managed_write");
    let mut cli = local(&temp, &running).await;
    assert_eq!(
        run(&mut cli, "after-switch").await,
        Ok("succeeded".to_owned())
    );

    // The assertion was used once; a replay of it decides nothing again.
    let again = set(
        &mut app,
        &switch(&temp, json!(["raycast", "stream_deck"])),
        presence,
    )
    .await;
    assert_eq!(refusal(&again).0, "presence_required");
    running.stop().await;
}

/// The owner's reading of decision 0027: a switch turned on for a command no approval in force
/// covers writes the line with no presence, and the version waits for its tap on the review
/// page. Nothing new runs in between, and a switch never approves an agent's edit unseen.
#[tokio::test]
async fn a_switch_turned_on_over_no_covering_approval_waits_for_the_versions_tap() {
    let temp = Temp::new();
    let approved_bytes = base_command();
    approved(&temp, &approved_bytes);
    // An agent's edit the person hasn't reviewed: the approval no longer covers the file.
    let edited = String::from_utf8(approved_bytes)
        .unwrap()
        .replace("timeout_seconds: 10", "timeout_seconds: 11");
    temp.write_command("base", edited.as_bytes());
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let mut cli = local(&temp, &running).await;
    let decision = switch(&temp, json!(["raycast"]));

    // There is no approval to bind, so the challenge is refused, and the switch takes none.
    let challenged = app
        .call("decision.challenge", json!({"set_buttons": decision}), None)
        .await;
    assert_eq!(refusal(&challenged).0, "invalid_params");
    let before = appended_and_consumed(&temp);
    let result = ok(set(&mut app, &decision, Value::Null).await);
    assert_eq!(result["seq"], Value::Null, "nothing is approved");
    assert_eq!(result["buttons"], json!(["raycast"]));
    assert_eq!(appended_and_consumed(&temp), before);
    assert!(
        String::from_utf8(fs::read(temp.root.join("base.md")).unwrap())
            .unwrap()
            .contains("\nbuttons: [raycast]\n---\n")
    );
    assert_eq!(recorded_buttons(&temp), (1, Value::Null));

    // In between, nothing runs: neither the edit nor the button the approval doesn't record.
    let shown = show(&mut app).await;
    assert_eq!(shown["review_state"], "needs_review");
    assert_eq!(
        run(&mut cli, "between").await,
        Err((
            "not_approved".to_owned(),
            Some("changed_since_approval".to_owned())
        ))
    );

    // The version's one tap on the review page approves the edit and the button together.
    let admitted = app
        .admit(json!({"decision": {
            "command_id": COMMAND_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "allow_scoped",
            "scope": {"kind": "any_valid"},
            "target": null,
            "profiles": [],
            "secret_grants": [],
        }}))
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    assert_eq!(recorded_buttons(&temp), (2, json!(["raycast"])));
    assert_eq!(run(&mut cli, "after-tap").await, Ok("succeeded".to_owned()));
    running.stop().await;
}

/// A command never approved: the switch writes the line with no presence, and its runs stay
/// refused until the version is approved.
#[tokio::test]
async fn a_switch_on_a_command_never_approved_writes_and_approves_nothing() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let mut cli = local(&temp, &running).await;
    let result = ok(set(
        &mut app,
        &switch(&temp, json!(["stream_deck"])),
        Value::Null,
    )
    .await);
    assert_eq!(result["seq"], Value::Null);
    assert_eq!(show(&mut app).await["buttons"], json!(["stream_deck"]));
    assert_eq!(
        run(&mut cli, "never").await,
        Err(("not_approved".to_owned(), Some("never_approved".to_owned())))
    );
    running.stop().await;
}

/// Turning a button off never takes presence and keeps the approval; a list equal to the
/// file's writes nothing.
#[tokio::test]
async fn turning_a_button_off_takes_no_presence_and_keeps_the_approval() {
    let temp = Temp::new();
    let text = String::from_utf8(base_command()).unwrap().replacen(
        "    default: hello\n---\n",
        "    default: hello\nbuttons: [raycast, stream_deck]\n---\n",
        1,
    );
    temp.write_command("base", text.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let shown = show(&mut app).await;
    ok(app
        .admit(json!({"decision": {
            "command_id": COMMAND_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "allow_scoped",
            "scope": {"kind": "any_valid"},
            "target": null,
            "profiles": [],
            "secret_grants": [],
        }}))
        .await);
    assert_eq!(
        recorded_buttons(&temp),
        (1, json!(["raycast", "stream_deck"]))
    );
    let mut cli = local(&temp, &running).await;
    let before = appended_and_consumed(&temp);

    // One off, then the other: no assertion, nothing appended, the approval in force covers
    // each file.
    for (step, buttons, line) in [
        (
            "one-off",
            json!(["raycast"]),
            Some("\nbuttons: [raycast]\n---\n"),
        ),
        ("both-off", json!([]), None),
    ] {
        let result = ok(set(&mut app, &switch(&temp, buttons.clone()), Value::Null).await);
        assert_eq!(result["seq"], Value::Null, "{step}");
        assert_eq!(result["buttons"], buttons, "{step}");
        let now = String::from_utf8(fs::read(temp.root.join("base.md")).unwrap()).unwrap();
        match line {
            Some(line) => assert!(now.contains(line), "{step}: {now}"),
            None => assert!(!now.contains("buttons:"), "{step}: {now}"),
        }
        assert_eq!(show(&mut app).await["review_state"], "approved", "{step}");
        assert_eq!(
            run(&mut cli, step).await,
            Ok("succeeded".to_owned()),
            "{step}"
        );
    }
    assert_eq!(appended_and_consumed(&temp), before);
    assert_eq!(
        String::from_utf8(fs::read(temp.root.join("base.md")).unwrap()).unwrap(),
        String::from_utf8(base_command()).unwrap(),
        "the member's line is removed and no other byte changes"
    );

    // A list equal to the file's writes nothing and answers the same.
    let revision = revision(&temp);
    let same = ok(set(&mut app, &switch(&temp, json!([])), Value::Null).await);
    assert_eq!(same["full_file_revision"], revision.as_str());
    assert_eq!(same["seq"], Value::Null);
    assert_eq!(helpers::revision(&temp), revision);
    running.stop().await;
}

/// The switch's refusals change nothing: a button named twice, a stale revision, a flow it can't
/// re-acknowledge, and the protocol endpoint, which has no path to the decision.
#[tokio::test]
async fn a_refused_switch_writes_nothing() {
    let temp = Temp::new();
    let bytes = base_command();
    temp.write_command(
        "other",
        &support::variant("0099", "other-command", "[\"/usr/bin/true\"]"),
    );
    approved(&temp, &bytes);
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let before = appended_and_consumed(&temp);
    let twice = set(
        &mut app,
        &switch(&temp, json!(["raycast", "raycast"])),
        Value::Null,
    )
    .await;
    assert_eq!(
        twice
            .error
            .as_ref()
            .map(|e| (e.code.as_str(), e.field.as_deref())),
        Some(("invalid_params", Some("/params/buttons")))
    );
    let mut stale = switch(&temp, json!(["raycast"]));
    stale["expected_revision"] = json!(overcoil_format::full_file_revision(b"older"));
    let stale = set(&mut app, &stale, Value::Null).await;
    assert_eq!(refusal(&stale).0, "revision_conflict");
    let mut not_a_flow = switch(&temp, json!(["raycast"]));
    not_a_flow["reacknowledge"] = json!([{"command_id": OTHER_ID}]);
    let challenged = app
        .call(
            "decision.challenge",
            json!({"set_buttons": not_a_flow}),
            None,
        )
        .await;
    assert_eq!(
        refusal(&challenged),
        (
            "reacknowledgment_refused".to_owned(),
            Some("not_a_dependent".to_owned())
        )
    );
    let mut cli = local(&temp, &running).await;
    let mut from_cli = switch(&temp, json!(["raycast"]));
    from_cli["presence"] = Value::Null;
    let refused = cli.call("decision.set_buttons", from_cli, None).await;
    assert_eq!(refusal(&refused).0, "approval_channel_required");
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), bytes);
    assert_eq!(appended_and_consumed(&temp), before);
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: enabling a disabled command and restoring an archived one never commit
/// without a valid presence assertion. Disabling and archiving take none.
#[tokio::test]
async fn enabling_and_restoring_never_commit_without_a_valid_presence_assertion() {
    let temp = Temp::new();
    let bytes = base_command();
    approved(&temp, &bytes);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = app(&running).await;
    let disable = |disabled: bool, presence: Value| json!({"command_id": COMMAND_ID, "disabled": disabled, "presence": presence});

    // Enabling with an assertion that binds it is made once, and its assertion is then used.
    ok(app
        .call("decision.disable_command", disable(true, Value::Null), None)
        .await);
    let enable = json!({"command_id": COMMAND_ID, "disabled": false});
    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"disable_command": enable}),
            None,
        )
        .await);
    assert_eq!(issued["payload"]["kind"], "command_disable");
    assert_eq!(issued["payload"]["disabled"], false);
    let used = answering(&issued["challenge"]);
    ok(app
        .call(
            "decision.disable_command",
            disable(false, used.clone()),
            None,
        )
        .await);
    ok(app
        .call("decision.disable_command", disable(true, Value::Null), None)
        .await);
    support::refuses_every_bad_assertion_in(
        &mut app,
        &temp,
        &clock,
        "decision.disable_command",
        "disable_command",
        &enable,
        &used,
        &|presence| disable(false, presence),
    )
    .await;
    assert_eq!(show(&mut app).await["disabled"], true, "still disabled");

    // Restoring: archive, restore with the assertion, archive again, then every bad one.
    let archive =
        |revision: &str| json!({"command_id": COMMAND_ID, "full_file_revision": revision});
    let revision = overcoil_format::full_file_revision(&bytes);
    ok(app
        .call("decision.archive_command", archive(&revision), None)
        .await);
    let restore = json!({"command_id": COMMAND_ID});
    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"restore_command": restore}),
            None,
        )
        .await);
    assert!(
        issued.get("payload").is_none(),
        "a restore appends no record"
    );
    let used = answering(&issued["challenge"]);
    let restored = ok(app
        .call(
            "decision.restore_command",
            json!({"command_id": COMMAND_ID, "presence": used}),
            None,
        )
        .await);
    assert_eq!(restored["full_file_revision"], revision.as_str());
    // A tombstone is keyed by when it was made, so the second archive comes later.
    clock
        .0
        .fetch_add(1_000, std::sync::atomic::Ordering::SeqCst);
    ok(app
        .call("decision.archive_command", archive(&revision), None)
        .await);
    support::refuses_every_bad_assertion_in(
        &mut app,
        &temp,
        &clock,
        "decision.restore_command",
        "restore_command",
        &restore,
        &used,
        &|presence| json!({"command_id": COMMAND_ID, "presence": presence}),
    )
    .await;
    assert!(!temp.root.join("base.md").exists(), "nothing was written");
    assert_eq!(show(&mut app).await["review_state"], "archived");
    running.stop().await;
}
