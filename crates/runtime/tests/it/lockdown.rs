//! Integrity lockdown and recovery through the running runtime (`spec/policy/chain.md`,
//! `ARCHITECTURE.md` section 10.2): a policy record edited in the store's own rows, a chain rolled back
//! behind the keychain head and a deleted keychain key each put the runtime into lockdown, in
//! which `runtime.status` reports it with its cause, a preview forecasts the integrity gate
//! failing, every run is refused with `integrity_lockdown` or ended before its boundary, every
//! protocol operation but `runtime.status` is refused, and every human decision but recovery is
//! refused. A person's `decision.recover`, with presence, re-trusts the store or resets the chain,
//! and nothing runs until then. The keychain is the in-memory one `Temp` holds.
//! A run refused in lockdown posts no notification, which the recording notifier shows.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_protocol::envelope::Response;
use overcoil_store::invocation::Scope;
use overcoil_store::keys::KeyItem;
use overcoil_store::policy::{FinishNotification, Payload, Policy};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use overcoil_runtime::serve::start;
use support::{
    Client, FakeClock, FakeVerifier, FakeWatcher, NOW_MS, RecordingNotifier, Temp, base_command,
    start_runtime,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    /// A world whose chain registers the root and admits the base command under `policy`.
    pub fn admitted(policy: Policy, scope: Option<Scope>) -> Temp {
        let temp = Temp::new();
        let bytes = temp.write_command("base", &base_command());
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(&mut store, "base.md", &bytes, policy, scope);
        temp
    }

    /// The command's finish notification, as an earlier release recorded the person's choice.
    pub fn notify_when_finished(temp: &Temp) {
        temp.open_store()
            .append(
                Payload::FinishNotification(FinishNotification {
                    command_id: COMMAND_ID.to_owned(),
                    notify: true,
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// The app on the approval endpoint, after hello.
    pub async fn connect_app(running: &overcoil_runtime::serve::Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub async fn integrity(client: &mut Client) -> Value {
        client
            .call("runtime.status", json!({}), None)
            .await
            .result
            .unwrap()["integrity"]
            .clone()
    }

    pub async fn request(client: &mut Client, request_id: &str) -> Response {
        client
            .call(
                "run.request",
                json!({"command": "base-command", "inputs": {"word": "locked"}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await
    }

    pub fn code(response: &Response) -> &str {
        response
            .error
            .as_ref()
            .expect("an error response")
            .code
            .as_str()
    }

    /// The presence assertion the app sends after the person authenticates for a challenge.
    pub fn assertion(challenge: &Value) -> Value {
        json!({
            "presence_assertion": 1,
            "challenge": challenge["challenge"],
            "decision_fingerprint": challenge["decision_fingerprint"],
            "method": "biometry",
            "authenticated_at": challenge["issued_at"],
        })
    }

    /// A challenge for a recovery with `resolution`, as the app asks for one before the person
    /// authenticates: the payload it binds, and the assertion that answers it.
    pub async fn recovery_challenge(app: &mut Client, resolution: &str) -> (Value, Value) {
        let issued = app
            .call(
                "decision.challenge",
                json!({"recover": {"resolution": resolution}}),
                None,
            )
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let issued = issued.result.unwrap();
        (issued["payload"].clone(), assertion(&issued["challenge"]))
    }

    pub async fn recover(app: &mut Client, resolution: &str, presence: Value) -> Response {
        app.call(
            "decision.recover",
            json!({"decision": {"resolution": resolution}, "presence": presence}),
            None,
        )
        .await
    }

    pub fn chain_rows(temp: &Temp) -> Vec<(i64, Option<String>)> {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = conn
            .prepare("SELECT chain_id, replaced_cause FROM policy_chains ORDER BY chain_id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The enrollments the store holds, by ID and state.
    pub fn enrollment_rows(temp: &Temp) -> Vec<(String, String)> {
        let db = temp.support.join("store").join("overcoil.db");
        let conn = rusqlite::Connection::open(db).unwrap();
        let mut statement = conn
            .prepare("SELECT enrollment_id, state FROM enrollments ORDER BY enrollment_id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// Rewrites one policy record's row with a value replaced, as another program editing the
    /// database file would, while no runtime is running.
    pub fn edit_record(temp: &Temp, seq: i64, path: &str, value: &str) {
        let db = temp.support.join("store").join("overcoil.db");
        let conn = rusqlite::Connection::open(db).unwrap();
        let changed = conn
            .execute(
                "UPDATE policy_records SET record_json = json_set(record_json, ?2, ?3)
                 WHERE seq = ?1",
                (seq, path, value),
            )
            .unwrap();
        assert_eq!(changed, 1);
    }
}

use helpers::*;

#[tokio::test]
async fn an_edited_record_starts_the_runtime_in_lockdown_and_nothing_runs() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert_eq!(integrity(&mut app).await, "verified");
    let run_id = request(&mut app, "before").await.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(app.wait_for_run(&run_id).await["state"], "succeeded");
    running.stop().await;

    // The admission's row now names another command, edited behind the runtime's back.
    edit_record(
        &temp,
        2,
        "$.payload.command_id",
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e",
    );
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert_eq!(integrity(&mut app).await, "lockdown");
    assert!(
        running
            .integrity()
            .lockdown()
            .is_some_and(|l| l.cause.as_str() == "record_altered" && l.seq == Some(2)),
        "{:?}",
        running.integrity()
    );
    // A preview forecasts the integrity gate failing, since the store has observed the lockdown.
    let preview = app
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {"word": "locked"}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let integrity_gate = preview["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gate| gate["gate"] == "integrity")
        .unwrap()
        .clone();
    assert_eq!(integrity_gate["status"], "fail");
    assert_eq!(integrity_gate["code"], "integrity_lockdown");

    let refused = request(&mut app, "after").await;
    assert_eq!(code(&refused), "integrity_lockdown", "{refused:?}");
    let message = &refused.error.as_ref().unwrap().message;
    assert!(message.contains("record_altered at record 2"), "{message}");
    let run_id = refused.error.as_ref().unwrap().details["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = app.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "rejected");
    assert_eq!(run["rejection"]["code"], "integrity_lockdown");

    // The protocol endpoint serves `runtime.status` alone: the built-in principal learns about
    // the lockdown and its cause instead of its enrollment, which the chain cannot vouch for.
    let mut cli = Client::connect(&running.protocol_socket()).await;
    let authenticated = cli.authenticate(&temp.credential()).await;
    assert_eq!(code(&authenticated), "integrity_lockdown");
    assert_eq!(
        authenticated.error.as_ref().unwrap().details["cause"],
        "record_altered"
    );
    let status = cli.call("runtime.status", json!({}), None).await;
    assert!(status.ok, "{:?}", status.error);
    let status = status.result.unwrap();
    assert_eq!(status["integrity"], "lockdown");
    assert_eq!(status["lockdown"]["cause"], "record_altered");
    let listed = cli.call("command.list", json!({}), None).await;
    assert_eq!(code(&listed), "integrity_lockdown");

    // No human decision is made in lockdown.
    let shown = app
        .call("command.show", json!({"command": COMMAND_ID}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        shown["review_state"], "proposed",
        "a chain in lockdown approves nothing"
    );
    let decision = json!({
        "command_id": COMMAND_ID,
        "executable_digest": shown["executable_digest"],
        "schema_digest": shown["schema_digest"],
        "policy": "confirm",
        "scope": null,
        "target": null,
        "profiles": [],
        "secret_grants": [],
    });
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": decision.clone(), "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&admitted), "integrity_lockdown");
    let challenge = app
        .call("decision.challenge", json!({"decision": decision}), None)
        .await;
    assert_eq!(code(&challenge), "integrity_lockdown");
    let rejected = app
        .call(
            "decision.reject",
            json!({"command": COMMAND_ID, "note": "no"}),
            None,
        )
        .await;
    assert_eq!(code(&rejected), "integrity_lockdown");
    let settings = app
        .call(
            "decision.command_settings",
            json!({"command_id": COMMAND_ID, "allow_parallel_runs": true}),
            None,
        )
        .await;
    assert_eq!(code(&settings), "integrity_lockdown");
    let share = app
        .call(
            "decision.share_repair_package",
            json!({"repair_package_id": "rpk_00000000000000000000000000",
                   "principal_id": "prn_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
            None,
        )
        .await;
    assert_eq!(code(&share), "integrity_lockdown");
    let fix_file = app
        .call(
            "decision.write_repair_file",
            json!({"repair_package_id": "rpk_00000000000000000000000000"}),
            None,
        )
        .await;
    assert_eq!(code(&fix_file), "integrity_lockdown");
    // The app can't begin Raycast's enrollment either, and nothing waits afterwards.
    let enrollments = enrollment_rows(&temp);
    let begin = app
        .call(
            "client.enroll.begin",
            json!({"name": "raycast", "kind": "raycast", "display_name": "Raycast",
                   "client_version": "0.1.0", "claimed_info": {},
                   "key": "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE"}),
            None,
        )
        .await;
    assert_eq!(code(&begin), "integrity_lockdown");
    assert_eq!(enrollment_rows(&temp), enrollments);
    running.stop().await;
    let records = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM policy_records", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(records, 4, "nothing was appended in lockdown");
    let caps = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM settings WHERE running_limit IS NOT NULL",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(caps, 0, "no running cap was set in lockdown");
    let awake = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM settings WHERE keep_awake = 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(
        awake, 0,
        "keeping the Mac awake was not turned on in lockdown"
    );
}

#[tokio::test]
async fn a_store_behind_the_keychain_head_is_lockdown() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    let running = start_runtime(&temp).await;
    running.stop().await;
    // The head names a record the store does not hold, as a store restored from an earlier
    // copy leaves it.
    let head: Value = serde_json::from_slice(&temp.keys.get(KeyItem::Head).unwrap()).unwrap();
    let ahead = json!({"hash": "ab".repeat(32), "policy_record": 1, "seq": head["seq"].as_u64().unwrap() + 1});
    temp.keys.set(KeyItem::Head, ahead.to_string().as_bytes());
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert_eq!(integrity(&mut app).await, "lockdown");
    assert_eq!(
        running.integrity().lockdown().map(|l| l.cause.as_str()),
        Some("head_behind")
    );
    let refused = request(&mut app, "rolled-back").await;
    assert_eq!(code(&refused), "integrity_lockdown");
    running.stop().await;
}

#[tokio::test]
async fn a_key_deleted_while_serving_ends_waiting_runs_and_refuses_everything_after() {
    let temp = admitted(Policy::Confirm, None);
    let notifier = Arc::new(RecordingNotifier::default());
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut app = connect_app(&running).await;
    let waiting = request(&mut app, "waiting").await.result.unwrap();
    assert_eq!(waiting["state"], "awaiting_confirmation");
    let waiting = waiting["run_id"].as_str().unwrap().to_owned();
    assert_eq!(
        notifier.posted().len(),
        1,
        "the waiting run posts its notice"
    );

    temp.keys.remove(KeyItem::Key);
    // The next transaction that decides verifies the chain: the pending read ends the waiting
    // run before it lists anything, and nothing is left to confirm.
    let pending = app
        .call("run.pending", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(pending["runs"], json!([]));
    let run = app.wait_for_run(&waiting).await;
    assert_eq!(run["state"], "rejected");
    assert_eq!(run["rejection"]["code"], "confirmation_expired");
    assert_eq!(integrity(&mut app).await, "lockdown");
    assert_eq!(
        running.integrity().lockdown().map(|l| l.cause.as_str()),
        Some("key_missing")
    );
    let refused = request(&mut app, "after").await;
    assert_eq!(code(&refused), "integrity_lockdown");
    let confirmed = app
        .call(
            "decision.confirm_run",
            json!({"run_id": waiting, "answer": "confirm", "invocation_fingerprint": "0".repeat(64), "target": null, "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&confirmed), "integrity_lockdown");

    // No key was created over the chain, and a key coming back does not end the lockdown; only
    // a person's recovery would.
    assert_eq!(temp.keys.get(KeyItem::Key), None);
    temp.keys.set(KeyItem::Key, &[5; 32]);
    assert_eq!(
        code(&request(&mut app, "later").await),
        "integrity_lockdown"
    );
    // The waiting run's notice and the lockdown's, once however many transactions observed
    // it; a run refused in lockdown posts nothing of its own (`ARCHITECTURE.md` §9.5).
    let items: Vec<String> = notifier
        .posted()
        .into_iter()
        .map(|notice| notice.item)
        .collect();
    assert_eq!(items, [waiting.clone(), "lockdown".to_owned()]);
    // The run the lockdown ended no longer waits, so its notice is taken back; the lockdown's
    // stays until a recovery.
    assert_eq!(notifier.withdrawn(), std::slice::from_ref(&waiting));
    running.stop().await;
}

#[tokio::test]
async fn a_person_retrusts_a_rolled_back_store_and_approves_again_before_anything_runs() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    notify_when_finished(&temp);
    let running = start_runtime(&temp).await;
    running.stop().await;
    let key = temp.keys.get(KeyItem::Key).unwrap();
    // The keychain head is ahead of the store, as a store restored from an earlier copy, or a
    // crash between the head's write and the commit, leaves it.
    let head: Value = serde_json::from_slice(&temp.keys.get(KeyItem::Head).unwrap()).unwrap();
    let stored = head["seq"].as_u64().unwrap();
    let ahead = json!({"hash": "ab".repeat(32), "policy_record": 1, "seq": stored + 1});
    temp.keys.set(KeyItem::Head, ahead.to_string().as_bytes());

    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    assert_eq!(
        watcher.watched().len(),
        1,
        "the roots are watched in lockdown"
    );
    let mut app = connect_app(&running).await;
    let status = app
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["integrity"], "lockdown");
    assert_eq!(status["lockdown"]["cause"], "head_behind");
    assert!(status["lockdown"]["since"].is_string());

    // Nothing runs until the person recovers.
    let refused = request(&mut app, "before-recovery").await;
    assert_eq!(code(&refused), "integrity_lockdown");
    assert_eq!(
        refused.error.as_ref().unwrap().details["cause"],
        "head_behind"
    );

    // Recovery always needs presence, bound to the resolution the person chose.
    let missing = recover(&mut app, "retrust", Value::Null).await;
    assert_eq!(code(&missing), "presence_required");
    assert_eq!(missing.error.unwrap().details["reason"], "missing");
    let (reset_payload, reset_assertion) = recovery_challenge(&mut app, "reset").await;
    assert_eq!(reset_payload["kind"], "integrity_recovery");
    assert_eq!(reset_payload["resolution"], "reset");
    let mismatched = recover(&mut app, "retrust", reset_assertion).await;
    assert_eq!(code(&mismatched), "presence_required");
    assert_eq!(
        mismatched.error.unwrap().details["reason"],
        "decision_mismatch"
    );
    assert_eq!(chain_rows(&temp).len(), 1, "no refusal starts a chain");

    let (payload, presence) = recovery_challenge(&mut app, "retrust").await;
    assert_eq!(payload["cause"], "head_behind");
    assert_eq!(payload["replaced_seq"], stored);
    let recovered = recover(&mut app, "retrust", presence.clone()).await;
    assert!(recovered.ok, "{:?}", recovered.error);
    let recovered = recovered.result.unwrap();
    assert_eq!(recovered["resolution"], "retrust");
    // Everything but the one admission and the local client's grant is carried: the root, the
    // client's enrollment and the finish notification. A re-trust carries no grant.
    assert_eq!(recovered["carried"], stored - 2);
    assert_eq!(recovered["seq"], stored - 1);
    assert_eq!(temp.keys.get(KeyItem::Key).unwrap(), key, "the key is kept");
    // The new chain's roots are watched again once the recovery lets go of the writer.
    watcher.until_watched(2).await;
    assert_eq!(watcher.watched()[1], std::slice::from_ref(&temp.root));
    assert_eq!(watcher.live(), 1);
    assert_eq!(
        chain_rows(&temp),
        [(1, Some("head_behind".to_owned())), (2, None)]
    );

    // The lockdown is over, and the root is still served, but no approval survived: the command
    // is reviewed again and nothing runs until the person approves it.
    let status = app
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["integrity"], "verified");
    assert_eq!(status["lockdown"], Value::Null);
    let shown = app
        .call("command.show", json!({"command": COMMAND_ID}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["review_state"], "proposed");
    assert_eq!(
        shown["notify_when_finished"], true,
        "approves nothing, so kept"
    );
    assert_eq!(
        code(&request(&mut app, "after-recovery").await),
        "not_approved"
    );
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
    assert_eq!(admitted.result.unwrap()["generation"], 1);
    // The run setting it records is `automatic`, so the run asks for no confirmation.
    let run_id = request(&mut app, "approved-again").await.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(app.wait_for_run(&run_id).await["state"], "succeeded");
    // The protocol client's enrollment was re-trusted with the rest.
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    // With nothing left to recover from, the same assertion changes nothing.
    let again = recover(&mut app, "retrust", presence).await;
    assert_eq!(code(&again), "not_in_lockdown");
    running.stop().await;

    // A new start verifies the new chain from scratch.
    let running = start_runtime(&temp).await;
    assert!(running.integrity().lockdown().is_none());
    running.stop().await;
}

#[tokio::test]
async fn a_reset_carries_nothing_so_every_command_is_reviewed_again() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    notify_when_finished(&temp);
    let running = start_runtime(&temp).await;
    running.stop().await;
    let key = temp.keys.get(KeyItem::Key).unwrap();
    edit_record(
        &temp,
        2,
        "$.payload.command_id",
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e",
    );
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let (payload, presence) = recovery_challenge(&mut app, "reset").await;
    assert_eq!(payload["cause"], "record_altered");
    let recovered = recover(&mut app, "reset", presence).await;
    assert!(recovered.ok, "{:?}", recovered.error);
    let recovered = recovered.result.unwrap();
    assert_eq!(recovered["carried"], 0);
    assert_eq!(recovered["seq"], 1);
    assert_ne!(temp.keys.get(KeyItem::Key).unwrap(), key, "a new key");
    assert_eq!(integrity(&mut app).await, "verified");

    // Nothing carried over: no root is registered, so the command is not found, and the
    // protocol client is no longer enrolled.
    let roots = app.call("root.list", json!({}), None).await.result.unwrap();
    assert_eq!(roots["items"], json!([]));
    assert_eq!(
        code(&request(&mut app, "after-reset").await),
        "command_not_found"
    );
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert_eq!(
        code(&cli.authenticate(&temp.credential()).await),
        "client_not_enrolled"
    );
    running.stop().await;

    // Once the root is registered again, the command is there and needs review: no run until a
    // person approves it again.
    let running = start_runtime(&temp).await;
    assert!(running.integrity().lockdown().is_none());
    let mut app = connect_app(&running).await;
    let shown = app
        .call("command.show", json!({"command": COMMAND_ID}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["review_state"], "proposed");
    assert_eq!(
        shown["notify_when_finished"], false,
        "a reset drops the setting"
    );
    assert_eq!(code(&request(&mut app, "unapproved").await), "not_approved");
    running.stop().await;
    assert_eq!(chain_rows(&temp).len(), 2);
}

#[tokio::test]
async fn recovery_is_refused_outside_lockdown_and_off_the_approval_endpoint() {
    let temp = admitted(Policy::Confirm, None);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let challenge = app
        .call(
            "decision.challenge",
            json!({"recover": {"resolution": "reset"}}),
            None,
        )
        .await;
    assert_eq!(code(&challenge), "not_in_lockdown");
    let recovered = recover(&mut app, "reset", Value::Null).await;
    assert_eq!(code(&recovered), "not_in_lockdown");
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    let recovered = recover(&mut cli, "reset", Value::Null).await;
    assert_eq!(code(&recovered), "approval_channel_required");
    // In lockdown too, the protocol endpoint has no path to recovery.
    temp.keys.remove(KeyItem::Key);
    // The next transaction that decides verifies the chain and finds the key gone.
    assert_eq!(
        code(&request(&mut app, "keyless").await),
        "integrity_lockdown"
    );
    assert_eq!(integrity(&mut app).await, "lockdown");
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.hello().await.ok);
    let recovered = recover(&mut cli, "retrust", Value::Null).await;
    assert_eq!(code(&recovered), "approval_channel_required");
    running.stop().await;
    assert_eq!(chain_rows(&temp).len(), 1);
}

#[tokio::test]
async fn enrollment_is_refused_in_lockdown_with_its_cause() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    let key = [7u8; 32];
    let begin = json!({
        "name": "claude-code",
        "kind": "mcp",
        "display_name": "Claude Code",
        "client_version": "0.1.0",
        "claimed_info": {},
        "key": overcoil_runtime::base64::encode_url(&key),
    });

    // A request begun before the lockdown.
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.hello().await.ok);
    let begun = client
        .call("client.enroll.begin", begin.clone(), None)
        .await
        .result
        .unwrap();
    running.stop().await;
    let before = enrollment_rows(&temp);
    assert_eq!(before.len(), 1);

    edit_record(
        &temp,
        2,
        "$.payload.command_id",
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e",
    );
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    let hello = client.hello().await;
    assert!(hello.ok, "{:?}", hello.error);
    let hello = hello.result.unwrap();

    // Neither a new request nor the state of one begun earlier is served: like every other
    // protocol operation, both answer with the lockdown and its cause.
    let refused = client.call("client.enroll.begin", begin, None).await;
    assert_eq!(code(&refused), "integrity_lockdown", "{refused:?}");
    assert_eq!(
        refused.error.as_ref().unwrap().details["cause"],
        "record_altered"
    );

    let principal_id = begun["principal_id"].as_str().unwrap();
    let challenge =
        overcoil_runtime::base64::decode_url(hello["challenge"].as_str().unwrap()).unwrap();
    let proof = overcoil_runtime::auth::proof(
        &key,
        hello["session_id"].as_str().unwrap(),
        principal_id,
        &challenge,
    );
    let status = client
        .call(
            "client.enroll.status",
            json!({
                "enrollment_id": begun["enrollment_id"],
                "principal_id": principal_id,
                "proof": proof,
                "wait_ms": 0,
            }),
            None,
        )
        .await;
    assert_eq!(code(&status), "integrity_lockdown", "{status:?}");
    assert_eq!(
        status.error.as_ref().unwrap().details["cause"],
        "record_altered"
    );

    running.stop().await;
    assert_eq!(enrollment_rows(&temp), before);
}

/// A recovery refuses every bad assertion, a challenge an admission consumed before the lockdown
/// included, and starts no chain; once made, replaying its assertion finds no lockdown.
#[tokio::test]
async fn a_recovery_refuses_every_bad_assertion() {
    let temp = admitted(Policy::Confirm, None);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = connect_app(&running).await;
    let shown = app
        .call("command.show", json!({"command": COMMAND_ID}), None)
        .await
        .result
        .unwrap();
    let plain = json!({
        "command_id": COMMAND_ID,
        "executable_digest": shown["executable_digest"],
        "schema_digest": shown["schema_digest"],
        "policy": "allow_scoped",
        "scope": {"kind": "any_valid"},
        "target": null,
        "profiles": [],
        "secret_grants": [],
    });
    let used = support::answering(&support::issue_challenge(&mut app, "decision", &plain).await);
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": plain, "presence": used}),
            None,
        )
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    running.stop().await;

    let head: Value = serde_json::from_slice(&temp.keys.get(KeyItem::Head).unwrap()).unwrap();
    let ahead = json!({"hash": "ab".repeat(32), "policy_record": 1, "seq": head["seq"].as_u64().unwrap() + 1});
    temp.keys.set(KeyItem::Head, ahead.to_string().as_bytes());
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = connect_app(&running).await;
    assert_eq!(integrity(&mut app).await, "lockdown");

    let retrust = json!({"resolution": "retrust"});
    support::refuses_every_bad_assertion(
        &mut app,
        &temp,
        &clock,
        "decision.recover",
        "recover",
        &retrust,
        &used,
    )
    .await;
    assert_eq!(chain_rows(&temp).len(), 1, "no refusal starts a chain");
    let (_, presence) = recovery_challenge(&mut app, "retrust").await;
    let recovered = recover(&mut app, "retrust", presence.clone()).await;
    assert!(recovered.ok, "{:?}", recovered.error);
    let after = support::appended_and_consumed(&temp);
    let replayed = recover(&mut app, "retrust", presence).await;
    assert_eq!(code(&replayed), "not_in_lockdown");
    assert_eq!(support::appended_and_consumed(&temp), after);
    running.stop().await;
}

#[tokio::test]
async fn draining_is_served_in_lockdown_so_an_uninstall_can_proceed() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    edit_record(
        &temp,
        2,
        "$.payload.command_id",
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e",
    );
    let before = chain_rows(&temp);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert_eq!(integrity(&mut app).await, "lockdown");
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    assert_eq!(drained.result.unwrap()["running"], 0);
    running.stop().await;
    assert_eq!(chain_rows(&temp), before, "draining appends nothing");
}

/// A line of the settings file is outside the chain, so the app writes it in lockdown too, and
/// nothing is appended.
#[tokio::test]
async fn a_settings_line_is_written_in_lockdown() {
    let temp = admitted(Policy::AllowScoped, Some(Scope::AnyValid));
    edit_record(
        &temp,
        2,
        "$.payload.command_id",
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e",
    );
    let before = chain_rows(&temp);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert_eq!(integrity(&mut app).await, "lockdown");
    let set = app
        .call(
            "settings.set",
            json!({"member": "appearance", "value": "dark"}),
            None,
        )
        .await;
    assert!(set.ok, "{:?}", set.error);
    assert!(
        std::fs::read_to_string(&temp.settings)
            .unwrap()
            .contains("appearance: dark")
    );
    running.stop().await;
    assert_eq!(chain_rows(&temp), before, "writing a line appends nothing");
}
