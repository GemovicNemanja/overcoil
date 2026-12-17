//! The settings file's safety keys that decide human presence and per-run confirmations
//! (`spec/policy/presence.md`, what the settings file changes; `spec/policy/decisions.md`, when a
//! confirmation ends without an answer): the gates read each value in force from the signed chain.
//! A stricter line tightens at the read, a looser one changes nothing until the person approves
//! its page with presence, and a chain that can't be verified decides nothing. Every file is in
//! the test's own directory, never the person's.

#![cfg(debug_assertions)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::support;

use overcoil_protocol::envelope::Response;
use overcoil_runtime::presence_settings::ScreenLock;
use overcoil_runtime::serve::{Running, start};
use serde_json::{Value, json};
use support::{
    Client, FakeVerifier, HeldClock, NOW_MS, Temp, answering, base_command, start_runtime, touch_id,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    /// A screen the test locks.
    #[derive(Default)]
    pub struct FakeScreen(pub AtomicBool);

    impl ScreenLock for FakeScreen {
        fn locked(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }

    pub async fn connect_app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    async fn read_number(app: &mut Client) -> u64 {
        let status = app.call("runtime.status", json!({}), None).await;
        status.result.expect("runtime.status answers")["settings"]["read"]["number"]
            .as_u64()
            .unwrap_or(0)
    }

    /// Saves `text` as the settings file, waits until the runtime has read and judged it, and
    /// answers the pages `settings.pending` lists.
    pub async fn save(temp: &Temp, app: &mut Client, text: &str) -> Vec<Value> {
        let before = read_number(app).await;
        temp.saved_settings(app, text, |status| {
            status["settings"]["read"]["number"].as_u64().unwrap_or(0) > before
        })
        .await;
        let pending = app.call("settings.pending", json!({}), None).await;
        pending.result.unwrap()["pages"].as_array().unwrap().clone()
    }

    /// Approves a settings page as the app does after the person's Touch ID.
    pub async fn approve(app: &mut Client, page: &Value) {
        let issued = app
            .call(
                "decision.challenge",
                json!({"settings": {"page_id": page["page_id"]}}),
                None,
            )
            .await;
        let presence = answering(&issued.result.expect("a challenge")["challenge"]);
        let approved = app
            .call(
                "decision.settings",
                json!({"page_id": page["page_id"], "answer": "approve", "presence": presence}),
                None,
            )
            .await;
        assert!(approved.ok, "{:?}", approved.error);
    }

    /// `runtime.status`'s `settings.presence`.
    pub async fn presence(app: &mut Client) -> Value {
        let status = app.call("runtime.status", json!({}), None).await;
        status.result.unwrap()["settings"]["presence"].clone()
    }

    pub fn asks(presence: &Value, decision: &str) -> bool {
        presence["asks_for"]
            .as_array()
            .unwrap()
            .contains(&json!(decision))
    }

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

    pub fn missing() -> (String, Option<String>) {
        ("presence_required".to_owned(), Some("missing".to_owned()))
    }

    /// The challenge `member` names `decision` with, answered as Touch ID or the password does.
    pub async fn assertion(app: &mut Client, member: &str, decision: Value, method: &str) -> Value {
        let issued = app
            .call("decision.challenge", json!({ member: decision }), None)
            .await;
        let challenge = issued.result.expect("a challenge")["challenge"].clone();
        let mut presence = answering(&challenge);
        presence["method"] = json!(method);
        presence
    }

    pub async fn admission(app: &mut Client) -> Value {
        let shown = app
            .call("command.show", json!({"command": COMMAND_ID}), None)
            .await
            .result
            .unwrap();
        json!({
            "command_id": COMMAND_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": [],
            "secret_grants": [],
        })
    }

    /// A runtime serving the base command from a registered root.
    pub async fn serving(temp: &Temp, bytes: &[u8]) -> Running {
        temp.write_command("base", bytes);
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        drop(store);
        start_runtime(temp).await
    }
}

use helpers::*;

/// A looser `presence.approve_version` line changes nothing while its page waits: a version still
/// takes Touch ID. Once the person approves the page, it doesn't, and `runtime.status` tells the
/// app so.
#[tokio::test]
async fn approving_without_touch_id_waits_for_the_persons_touch_id() {
    let temp = Temp::new();
    let running = serving(&temp, &touch_id(base_command())).await;
    let mut app = connect_app(&running).await;
    assert!(asks(&presence(&mut app).await, "approve_version"));

    let pages = save(&temp, &mut app, "presence:\n  approve_version: false\n").await;
    assert_eq!(pages.len(), 1, "a looser line waits on a page");
    assert_eq!(pages[0]["changes"][0]["reaches_new_commands"], true);
    let decision = admission(&mut app).await;
    let unasked = app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await;
    assert_eq!(
        refusal(&unasked),
        missing(),
        "the file alone changes nothing"
    );
    assert!(asks(&presence(&mut app).await, "approve_version"));

    approve(&mut app, &pages[0]).await;
    assert!(!asks(&presence(&mut app).await, "approve_version"));
    let admitted = app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
}

/// Stricter lines apply at the read with no page: a decision `presence.also_ask_for` names takes
/// Touch ID, the password no longer stands in for it, and a challenge lives as long as
/// `presence.challenge_seconds` says.
#[tokio::test]
async fn stricter_presence_lines_apply_on_save() {
    let temp = Temp::new();
    let running = serving(&temp, &touch_id(base_command())).await;
    let mut app = connect_app(&running).await;
    // Disabling takes no presence by default.
    let disabled = app
        .call(
            "decision.disable_command",
            json!({"command_id": COMMAND_ID, "disabled": true, "presence": null}),
            None,
        )
        .await;
    assert!(disabled.ok, "{:?}", disabled.error);
    let enabling = json!({"command_id": COMMAND_ID, "disabled": false});
    let presence_now = assertion(&mut app, "disable_command", enabling.clone(), "password").await;
    let enabled = app
        .call(
            "decision.disable_command",
            json!({"command_id": COMMAND_ID, "disabled": false, "presence": presence_now}),
            None,
        )
        .await;
    assert!(
        enabled.ok,
        "the password stands in by default: {:?}",
        enabled.error
    );

    let pages = save(
        &temp,
        &mut app,
        "presence:\n  also_ask_for: [disable]\n  allow_password: false\n  challenge_seconds: 60\n  dialog_seconds: 40\n",
    )
    .await;
    assert!(pages.is_empty(), "stricter lines make no page");
    let presence = presence(&mut app).await;
    assert!(asks(&presence, "disable"));
    assert_eq!(presence["allow_password"], false);

    let disabling = json!({"command_id": COMMAND_ID, "disabled": true});
    let unasked = app
        .call(
            "decision.disable_command",
            json!({"command_id": COMMAND_ID, "disabled": true, "presence": null}),
            None,
        )
        .await;
    assert_eq!(refusal(&unasked), missing());

    let issued = app
        .call(
            "decision.challenge",
            json!({"disable_command": disabling}),
            None,
        )
        .await;
    let challenge = issued.result.unwrap()["challenge"].clone();
    let lifetime = overcoil_protocol::time::parse_time(challenge["expires_at"].as_str().unwrap())
        .unwrap()
        - overcoil_protocol::time::parse_time(challenge["issued_at"].as_str().unwrap()).unwrap();
    assert_eq!(
        lifetime, 60_000,
        "a challenge lives presence.challenge_seconds"
    );

    let password = assertion(&mut app, "disable_command", disabling.clone(), "password").await;
    let refused = app
        .call(
            "decision.disable_command",
            json!({"command_id": COMMAND_ID, "disabled": true, "presence": password}),
            None,
        )
        .await;
    assert_eq!(
        refusal(&refused),
        (
            "presence_required".to_owned(),
            Some("password_not_allowed".to_owned())
        )
    );
    let finger = assertion(&mut app, "disable_command", disabling, "biometry").await;
    let disabled = app
        .call(
            "decision.disable_command",
            json!({"command_id": COMMAND_ID, "disabled": true, "presence": finger}),
            None,
        )
        .await;
    assert!(disabled.ok, "{:?}", disabled.error);
}

/// Each decision `presence.also_ask_for` may name binds what it names, and once listed takes an
/// assertion its own challenge binds: archiving, disconnecting a client, withdrawing a
/// grant and removing a folder; an offer's, a waiting step's and a flow's clean-up's challenges
/// bind what they name.
#[tokio::test]
async fn every_decision_also_ask_for_lists_takes_touch_id() {
    let temp = Temp::new();
    temp.write_command("base", &touch_id(base_command()));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        support::enroll_agent_host(&mut store, true);
    }
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let pages = save(
        &temp,
        &mut app,
        "presence:\n  also_ask_for: [archive, disconnect, withdraw_capability, remove_folder, skip_cleanup, take_offer, open_waiting_step, pause_schedules]\n",
    )
    .await;
    assert!(pages.is_empty());

    // Skipping clean-up looks for the run first, as every decision checks its references
    // before presence.
    let skipping = json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9"});
    let unknown = app
        .call("decision.skip_cleanup", skipping.clone(), None)
        .await;
    assert_eq!(refusal(&unknown).0, "run_not_found");

    let withdrawing =
        json!({"principal_id": support::AGENT_HOST, "capability": "runs.without_approval"});
    let unasked = app
        .call("decision.withdraw_capability", withdrawing.clone(), None)
        .await;
    assert_eq!(refusal(&unasked), missing());
    let presence = assertion(
        &mut app,
        "withdraw_capability",
        withdrawing.clone(),
        "biometry",
    )
    .await;
    let mut asked = withdrawing.clone();
    asked["presence"] = presence;
    let withdrawn = app.call("decision.withdraw_capability", asked, None).await;
    assert!(withdrawn.ok, "{:?}", withdrawn.error);

    // An assertion for one decision carries no other.
    let disconnecting = json!({"principal_id": support::AGENT_HOST});
    let other = assertion(&mut app, "withdraw_capability", withdrawing, "biometry").await;
    let mut mismatched = disconnecting.clone();
    mismatched["presence"] = other;
    let refused = app.call("decision.revoke_client", mismatched, None).await;
    assert_eq!(
        refusal(&refused),
        (
            "presence_required".to_owned(),
            Some("decision_mismatch".to_owned())
        )
    );
    let presence = assertion(&mut app, "revoke_client", disconnecting.clone(), "biometry").await;
    let mut asked = disconnecting;
    asked["presence"] = presence;
    let revoked = app.call("decision.revoke_client", asked, None).await;
    assert!(revoked.ok, "{:?}", revoked.error);

    let shown = app
        .call("command.show", json!({"command": COMMAND_ID}), None)
        .await
        .result
        .unwrap();
    let archiving =
        json!({"command_id": COMMAND_ID, "full_file_revision": shown["full_file_revision"]});
    let unasked = app
        .call("decision.archive_command", archiving.clone(), None)
        .await;
    assert_eq!(refusal(&unasked), missing());
    let presence = assertion(&mut app, "archive_command", archiving.clone(), "biometry").await;
    let mut asked = archiving;
    asked["presence"] = presence;
    let archived = app.call("decision.archive_command", asked, None).await;
    assert!(archived.ok, "{:?}", archived.error);

    let roots = app.call("root.list", json!({}), None).await;
    let root_id = roots.result.unwrap()["items"][0]["root_id"].clone();
    let removing = json!({"root_id": root_id});
    let unasked = app
        .call("decision.remove_root", removing.clone(), None)
        .await;
    assert_eq!(refusal(&unasked), missing());
    let presence = assertion(&mut app, "remove_root", removing.clone(), "biometry").await;
    let mut asked = removing;
    asked["presence"] = presence;
    let removed = app.call("decision.remove_root", asked, None).await;
    assert!(removed.ok, "{:?}", removed.error);

    // An offer's challenge names it by its ID alone, and a waiting step's by what it answers.
    for (member, named) in [
        (
            "take_offer",
            json!({"offer_id": "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
        ),
        ("skip_cleanup", skipping),
        (
            "answer_wait",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9", "step": "deploy", "item": null, "answer": "open"}),
        ),
    ] {
        let issued = app
            .call("decision.challenge", json!({ member: named.clone() }), None)
            .await;
        let fingerprint =
            issued.result.expect("a challenge")["challenge"]["decision_fingerprint"].clone();
        let canonical = overcoil_format::canonical_json(&json!({ member: named }));
        assert_eq!(
            fingerprint,
            json!(overcoil_runtime::digests::sha256_hex(&canonical)),
            "{member}"
        );
    }
    let offer = app
        .call(
            "decision.take_offer",
            json!({"offer_id": "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9", "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert_eq!(
        refusal(&offer).0,
        "not_found",
        "an offer that isn't open is looked for first"
    );
}

/// `confirmations.lifetime_seconds` bounds every new confirmation; a shorter value ends one
/// already waiting sooner, and a longer one waits for the person's page and applies only to
/// confirmations raised after it.
#[tokio::test]
async fn a_confirmations_lifetime_is_the_one_in_force() {
    let temp = Temp::new();
    temp.write_command("base", &touch_id(base_command()));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let clock = HeldClock::at(NOW_MS);
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = connect_app(&running).await;
    let decision = admission(&mut app).await;
    let admitted = app.admit(json!({"decision": decision})).await;
    assert!(admitted.ok, "{:?}", admitted.error);

    let request = |n: u32| json!({"command": "base-command", "inputs": {"word": format!("w{n}")}, "expected_schema_digest": null});
    let lifetime_of = |requested: &Response| {
        let result = requested
            .result
            .as_ref()
            .unwrap_or_else(|| panic!("{:?}", requested.error));
        let expires = result["confirmation_expires_at"]
            .as_str()
            .unwrap_or_else(|| panic!("{result:?}"));
        overcoil_protocol::time::parse_time(expires).unwrap()
            - overcoil_protocol::time::parse_time(result["requested_at"].as_str().unwrap()).unwrap()
    };
    let first = app.call("run.request", request(1), Some("r1")).await;
    assert!(first.ok, "{:?}", first.error);
    assert_eq!(lifetime_of(&first), 300_000, "the default");
    let first_id = first.result.as_ref().unwrap()["run_id"].clone();

    let pages = save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 120\n").await;
    assert!(pages.is_empty());
    clock.advance(121_000);
    let pending = app.call("run.pending", json!({}), None).await;
    let runs = pending.result.unwrap()["runs"].clone();
    assert!(
        runs.as_array()
            .unwrap()
            .iter()
            .all(|run| run["run_id"] != first_id),
        "a shorter lifetime ends a confirmation already waiting: {runs}"
    );
    let ended = app.wait_for_run(first_id.as_str().unwrap()).await;
    assert_eq!(ended["state"], "rejected");
    assert_eq!(ended["rejection"]["code"], "confirmation_expired");

    let second = app.call("run.request", request(2), Some("r2")).await;
    assert_eq!(lifetime_of(&second), 120_000);
    let second_id = second.result.as_ref().unwrap()["run_id"].clone();
    clock.advance(121_000);
    let ended = app.wait_for_run(second_id.as_str().unwrap()).await;
    assert_eq!(ended["rejection"]["code"], "confirmation_expired");

    let pages = save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 600\n").await;
    assert_eq!(pages.len(), 1, "a longer lifetime waits for the person");
    let third = app.call("run.request", request(3), Some("r3")).await;
    assert_eq!(
        lifetime_of(&third),
        120_000,
        "the file alone changes nothing"
    );
    let third_id = third.result.as_ref().unwrap()["run_id"].clone();
    approve(&mut app, &pages[0]).await;
    // A longer lifetime never extends a confirmation raised before it.
    clock.advance(121_000);
    let ended = app.wait_for_run(third_id.as_str().unwrap()).await;
    assert_eq!(ended["rejection"]["code"], "confirmation_expired");
    let fourth = app.call("run.request", request(4), Some("r4")).await;
    assert_eq!(lifetime_of(&fourth), 600_000);
}

/// With `confirmations.drop_on_screen_lock` off, a locked screen leaves a run waiting; once a
/// line turns it on, which applies at the read, locking the screen drops every run waiting.
#[tokio::test]
async fn a_locked_screen_drops_waiting_runs_only_when_asked() {
    let temp = Temp::new();
    temp.write_command("base", &touch_id(base_command()));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let screen = Arc::new(FakeScreen::default());
    let mut config = temp.config();
    config.screen_lock = screen.clone();
    let running = start(config).await.unwrap();
    let mut app = connect_app(&running).await;
    let decision = admission(&mut app).await;
    let admitted = app.admit(json!({"decision": decision})).await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let requested = app
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "w"}, "expected_schema_digest": null}),
            Some("r1"),
        )
        .await;
    let run_id = requested.result.unwrap()["run_id"].clone();
    let waiting = |pending: &Response| {
        pending.result.as_ref().unwrap()["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|run| run["run_id"] == run_id)
    };

    screen.0.store(true, Ordering::SeqCst);
    let pending = app.call("run.pending", json!({}), None).await;
    assert!(
        waiting(&pending),
        "by default a locked screen drops nothing"
    );

    let pages = save(
        &temp,
        &mut app,
        "confirmations:\n  drop_on_screen_lock: true\n",
    )
    .await;
    assert!(pages.is_empty(), "turning it on is stricter");
    let pending = app.call("run.pending", json!({}), None).await;
    assert!(!waiting(&pending), "the locked screen dropped the run");
    let ended = app.wait_for_run(run_id.as_str().unwrap()).await;
    assert_eq!(ended["state"], "rejected");
    assert_eq!(ended["rejection"]["code"], "confirmation_expired");
}

/// A value the person approved stops counting once the chain can't be verified: in lockdown
/// every decision but recovery is refused, and `runtime.status` reports the built-in values.
#[tokio::test]
async fn a_chain_that_cant_be_verified_takes_no_decision_without_touch_id() {
    let temp = Temp::new();
    let running = serving(&temp, &touch_id(base_command())).await;
    let mut app = connect_app(&running).await;
    let pages = save(&temp, &mut app, "presence:\n  approve_version: false\n").await;
    approve(&mut app, &pages[0]).await;
    assert!(!asks(&presence(&mut app).await, "approve_version"));
    let decision = admission(&mut app).await;
    drop(app);
    running.stop().await;

    let changed = rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
        .unwrap()
        .execute(
            "UPDATE policy_records SET record_json = json_set(record_json, '$.payload.name', 'edited')
             WHERE seq = 1",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await;
    assert_eq!(refusal(&refused).0, "integrity_lockdown");
    assert!(asks(&presence(&mut app).await, "approve_version"));
}

/// Each `presence` key the person approves false takes Touch ID off its own decisions and no
/// other: enabling, saving a secret and letting a client read scheduled runs go without it, and
/// granting runs without approval, which no key loosens, still takes it.
#[tokio::test]
async fn approved_presence_keys_turn_off_only_their_own_touch_id() {
    let temp = Temp::new();
    temp.write_command("base", &touch_id(base_command()));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        support::enroll_agent_host(&mut store, false);
    }
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let pages = save(
        &temp,
        &mut app,
        "presence:\n  secrets: false\n  enable_or_restore: false\n  observe_scheduled: false\n",
    )
    .await;
    assert_eq!(pages.len(), 1, "one read's looser lines are one page");
    assert_eq!(pages[0]["changes"].as_array().unwrap().len(), 3);
    let saved = app
        .call(
            "decision.secret_set",
            json!({"slot": "fake_service", "value": "fake-value", "presence": null}),
            None,
        )
        .await;
    assert_eq!(refusal(&saved), missing(), "the file alone changes nothing");

    approve(&mut app, &pages[0]).await;
    let presence = presence(&mut app).await;
    for (decision, asked) in [
        ("secrets", false),
        ("enable_or_restore", false),
        ("observe_scheduled", false),
        ("approve_version", true),
        ("connect_client", true),
        ("add_folder", true),
        ("profile_in_use", true),
        ("button_on", true),
    ] {
        assert_eq!(asks(&presence, decision), asked, "{decision}");
    }
    let saved = app
        .call(
            "decision.secret_set",
            json!({"slot": "fake_service", "value": "fake-value", "presence": null}),
            None,
        )
        .await;
    assert!(saved.ok, "{:?}", saved.error);
    for disabled in [true, false] {
        let changed = app
            .call(
                "decision.disable_command",
                json!({"command_id": COMMAND_ID, "disabled": disabled, "presence": null}),
                None,
            )
            .await;
        assert!(changed.ok, "disabled {disabled}: {:?}", changed.error);
    }
    let observing =
        json!({"principal_id": support::AGENT_HOST, "capability": "runs.observe_scheduled"});
    let granted = app
        .call(
            "decision.grant_capability",
            json!({"decision": observing, "presence": null}),
            None,
        )
        .await;
    assert!(granted.ok, "{:?}", granted.error);
    let allowing =
        json!({"principal_id": support::AGENT_HOST, "capability": "runs.without_approval"});
    let refused = app
        .call(
            "decision.grant_capability",
            json!({"decision": allowing, "presence": null}),
            None,
        )
        .await;
    assert_eq!(refusal(&refused), missing());
}
