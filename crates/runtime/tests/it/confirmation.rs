//! The per-run confirmation as a human decision over the real sockets
//! (`spec/policy/decisions.md`): `run.pending` shows a waiting run's prepared invocation with no
//! sensitive value, `decision.confirm_run` confirms or declines it on the approval endpoint only,
//! a stale fingerprint or a failed target challenge ends the run, an unanswered confirmation
//! expires on the runtime's clock and frees the command, and a new admission invalidates the
//! confirmations it affects at once (a profile change doing the same is in
//! `tests/it/profile_decisions.rs`; the disable record, which no operation appends, is in
//! `tests/it/gates.rs`). A run that starts waiting posts one notice through the notifier the test
//! substitutes, so no notification is ever shown, and withdraws it once it stops waiting, however
//! the wait ended, a restart included; `app.open` at a waiting run asks the same
//! notifier to open the app at the run's item, which opens nothing. `run.preview` reports the
//! fingerprint a request with the same inputs waits with, which is what the app's run sheet
//! answers with.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_format::parse;
use overcoil_protocol::envelope::Response;
use overcoil_runtime::notifications::{WAITING_TITLE, item_url};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::open::Store;
use overcoil_store::policy::{Admission, Payload, Policy, Target};
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, OpeningNotifier, RecordingNotifier, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const SECRET: &str = "s3cr3t-token-value";

    /// A command whose argv carries a plain and a sensitive input.
    pub fn greet() -> Vec<u8> {
        br#"---
overcoil: 1
id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3001"
name: greet
title: Greet
risk: confirm
cwd: /tmp
timeout_seconds: 10
params:
  - name: word
    type: text
    default: hello
  - name: token
    type: text
    sensitive: true
---

# Greet

Prints a word and a token.

## Run

```argv
["/usr/bin/printf", "%s", {"param": "word"}, {"param": "token"}]
```
"#
        .to_vec()
    }

    /// A destructive command whose target is an input.
    pub fn deploy() -> Vec<u8> {
        br#"---
overcoil: 1
id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3002"
name: deploy
title: Deploy
risk: destructive
cwd: /tmp
timeout_seconds: 10
params:
  - name: target
    type: text
---

# Deploy

Prints the target.

## Run

```argv
["/usr/bin/printf", "%s", {"param": "target"}]
```
"#
        .to_vec()
    }

    /// A destructive command whose target is a configured label.
    pub fn rotate() -> Vec<u8> {
        br#"---
overcoil: 1
id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3003"
name: rotate
title: Rotate
risk: destructive
cwd: /tmp
timeout_seconds: 10
---

# Rotate

Prints one word.

## Run

```argv
["/usr/bin/printf", "rotated"]
```
"#
        .to_vec()
    }

    /// Admits a command file's current bytes through the store, with a policy and a target.
    pub fn admit(
        temp: &Temp,
        store: &mut Store,
        path: &str,
        bytes: &[u8],
        policy: Policy,
        target: Option<Target>,
    ) {
        let command = parse(bytes).command.expect("the command is valid");
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: command.frontmatter.id.clone(),
                    executable_digest: overcoil_format::executable_digest(&command),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation: 1,
                    policy,
                    profiles: Vec::new(),
                    root: temp.root_id.clone(),
                    schema_digest: overcoil_format::schema_digest(&command),
                    scope: None,
                    secret_grants: Vec::new(),
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: path.to_owned(),
                    },
                    target,
                    examples: None,
                    flow: None,
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// A root holding the three commands, each admitted.
    pub fn world() -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes, policy, target) in [
            ("greet", greet(), Policy::Confirm, None),
            (
                "deploy",
                deploy(),
                Policy::ConfirmTarget,
                Some(Target::Inputs {
                    params: vec!["target".to_owned()],
                }),
            ),
            (
                "rotate",
                rotate(),
                Policy::ConfirmTarget,
                Some(Target::Label {
                    text: "production".to_owned(),
                }),
            ),
        ] {
            temp.write_command(name, &bytes);
            admit(
                &temp,
                &mut store,
                &format!("{name}.md"),
                &bytes,
                policy,
                target,
            );
        }
        temp
    }

    pub async fn clients(temp: &Temp, running: &Running) -> (Client, Client) {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        (client, app)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn code(response: &Response) -> (&str, Option<&str>) {
        let error = response.error.as_ref().expect("an error response");
        (error.code.as_str(), error.field.as_deref())
    }

    /// Requests a run that waits for the person and returns its ID.
    pub async fn request(client: &mut Client, command: &str, inputs: Value, id: &str) -> String {
        let requested = ok(client
            .call(
                "run.request",
                json!({"command": command, "inputs": inputs, "expected_schema_digest": null}),
                Some(id),
            )
            .await);
        assert_eq!(requested["state"], "awaiting_confirmation");
        requested["run_id"].as_str().unwrap().to_owned()
    }

    /// The runs `run.pending` lists.
    pub async fn pending(app: &mut Client) -> Vec<Value> {
        ok(app.call("run.pending", json!({}), None).await)["runs"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub async fn fingerprint_of(app: &mut Client, run_id: &str) -> Value {
        pending(app)
            .await
            .into_iter()
            .find(|run| run["run_id"] == run_id)
            .expect("the run is pending")["invocation_fingerprint"]
            .clone()
    }

    pub async fn answer(
        app: &mut Client,
        run_id: &str,
        answer: &str,
        fingerprint: Value,
        target: Value,
    ) -> Response {
        app.call(
            "decision.confirm_run",
            json!({
                "run_id": run_id,
                "answer": answer,
                "invocation_fingerprint": fingerprint,
                "target": target,
                "presence": null
            }),
            None,
        )
        .await
    }

    /// Confirms a waiting run as the app does after the person's Touch ID: the `confirm_run`
    /// challenge for the run and the fingerprint, then the answer with its assertion.
    pub async fn confirm(app: &mut Client, run_id: &str, fingerprint: Value) -> Response {
        let presence = app.run_presence(run_id, &fingerprint).await;
        app.call(
            "decision.confirm_run",
            json!({
                "run_id": run_id,
                "answer": "confirm",
                "invocation_fingerprint": fingerprint,
                "target": null,
                "presence": presence
            }),
            None,
        )
        .await
    }

    /// The run's state and its rejection's code.
    pub async fn status(client: &mut Client, run_id: &str) -> (String, Option<String>) {
        let run = ok(client
            .call("run.status", json!({"run_id": run_id}), None)
            .await)["run"]
            .clone();
        (
            run["state"].as_str().unwrap().to_owned(),
            run["rejection"]["code"].as_str().map(str::to_owned),
        )
    }
}

use helpers::*;

#[tokio::test]
async fn a_pending_run_shows_its_invocation_and_runs_once_the_app_confirms_it() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let run_id = request(
        &mut client,
        "greet",
        json!({"word": "hi", "token": SECRET}),
        "g-1",
    )
    .await;

    // Only the approval endpoint reads or answers it.
    for op in ["run.pending", "decision.confirm_run"] {
        let refused = client.call(op, json!({}), None).await;
        assert_eq!(code(&refused).0, "approval_channel_required", "{op}");
    }

    // The app, and only the app, sees the sensitive value it is asked to confirm.
    let runs = pending(&mut app).await;
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run["run_id"], run_id.as_str());
    assert_eq!(run["command"]["name"], "greet");
    assert_eq!(run["command"]["root"], "fixtures");
    assert_eq!(
        run["requested_by"],
        json!({"principal_id": temp.credential().principal_id, "name": "local"})
    );
    assert_eq!(run["policy"], "confirm");
    assert_eq!(run["target"], Value::Null);
    assert_eq!(run["inputs"]["word"], "hi");
    assert_eq!(run["inputs"]["token"], SECRET);
    let invocation = &run["invocation"];
    assert_eq!(invocation["runner"], "argv");
    assert_eq!(invocation["executable"], "/usr/bin/printf");
    assert_eq!(
        invocation["argv"],
        json!(["/usr/bin/printf", "%s", "hi", SECRET])
    );
    assert!(invocation["cwd"].as_str().unwrap().starts_with('/'));
    assert_eq!(invocation["timeout_seconds"], 10);
    let environment = invocation["environment"].as_array().unwrap();
    assert!(
        environment
            .iter()
            .all(|variable| variable.get("value").is_none())
    );
    assert!(
        environment
            .iter()
            .any(|variable| variable["source"] == "param")
    );
    let fingerprint = run["invocation_fingerprint"].clone();
    assert_eq!(fingerprint.as_str().unwrap().len(), 64);
    let requested = overcoil_protocol::time::parse_time(run["requested_at"].as_str().unwrap());
    let expires = overcoil_protocol::time::parse_time(run["expires_at"].as_str().unwrap());
    assert_eq!(
        expires.zip(requested).map(|(e, r)| e - r),
        Some(overcoil_runtime::CONFIRMATION_LIFETIME_MS)
    );

    // Answers of the wrong shape, or for no run, change nothing.
    for (refused, want) in [
        (
            answer(
                &mut app,
                &run_id,
                "confirm",
                fingerprint.clone(),
                json!({"kind": "label", "text": "x"}),
            )
            .await,
            ("invalid_params", Some("/params/target")),
        ),
        (
            answer(
                &mut app,
                &run_id,
                "decline",
                fingerprint.clone(),
                json!({"kind": "label", "text": "x"}),
            )
            .await,
            ("invalid_params", Some("/params/target")),
        ),
        (
            answer(
                &mut app,
                &run_id,
                "confirm",
                json!("not-a-fingerprint"),
                Value::Null,
            )
            .await,
            ("invalid_params", Some("/params/invocation_fingerprint")),
        ),
        (
            app.call(
                "decision.confirm_run",
                json!({
                    "run_id": run_id,
                    "answer": "confirm",
                    "invocation_fingerprint": fingerprint,
                    "target": null,
                    "presence": {"presence_assertion": 1}
                }),
                None,
            )
            .await,
            ("invalid_params", Some("/params/presence")),
        ),
        (
            answer(
                &mut app,
                "run_01j8x3n1b3c5d7e9f1g3h5j7m9",
                "confirm",
                fingerprint.clone(),
                Value::Null,
            )
            .await,
            ("run_not_found", None),
        ),
    ] {
        assert_eq!(code(&refused), want);
    }
    assert_eq!(pending(&mut app).await.len(), 1, "still waiting");

    // A carried-over `confirm` runs as `touch_id`: its confirmation without an assertion is
    // refused and stays pending.
    let unproven = answer(
        &mut app,
        &run_id,
        "confirm",
        fingerprint.clone(),
        Value::Null,
    )
    .await;
    assert_eq!(code(&unproven), ("presence_required", None));
    assert_eq!(
        unproven.error.as_ref().unwrap().details["reason"],
        "missing"
    );
    assert_eq!(pending(&mut app).await.len(), 1, "still waiting");

    let confirmed = ok(confirm(&mut app, &run_id, fingerprint.clone()).await);
    assert_eq!(confirmed["run_id"], run_id.as_str());
    assert_eq!(confirmed["answer"], "confirm");
    assert_eq!(confirmed["state"], "queued");
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    // The protocol endpoint never sees the value: the run record masks it.
    let status = client
        .call("run.status", json!({"run_id": run_id}), None)
        .await;
    let text = serde_json::to_string(&status).unwrap();
    assert!(!text.contains(SECRET), "{text}");
    assert_eq!(
        ok(status)["run"]["inputs"]["token"],
        json!({"masked": true, "param": "token"})
    );

    // One answer per run: a second one finds nothing waiting.
    let again = answer(&mut app, &run_id, "confirm", fingerprint, Value::Null).await;
    assert_eq!(code(&again).0, "confirmation_expired");
    assert!(pending(&mut app).await.is_empty());
    running.stop().await;
}

#[tokio::test]
async fn a_run_that_starts_waiting_posts_one_notice_naming_its_command() {
    let temp = world();
    let notifier = Arc::new(RecordingNotifier::default());
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let (mut client, _app) = clients(&temp, &running).await;
    let greet = request(
        &mut client,
        "greet",
        json!({"word": "hi", "token": SECRET}),
        "n-1",
    )
    .await;
    let posted = notifier.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].item, greet);
    assert_eq!(posted[0].title, WAITING_TITLE);
    assert_eq!(
        posted[0].body,
        "Greet is waiting for your confirmation in Overcoil."
    );
    assert_eq!(
        item_url(&posted[0].item),
        format!("overcoil://item/{greet}")
    );
    assert!(
        posted
            .iter()
            .all(|notice| !format!("{notice:?}").contains(SECRET)),
        "a notice never carries an input"
    );

    // A replayed request and a refused one start nothing waiting, so they post nothing.
    let replayed = ok(client
        .call(
            "run.request",
            json!({"command": "greet", "inputs": {"word": "hi", "token": SECRET}, "expected_schema_digest": null}),
            Some("n-1"),
        )
        .await);
    assert_eq!(replayed["run_id"], greet.as_str());
    let refused = client
        .call(
            "run.request",
            json!({"command": "deploy", "inputs": {}, "expected_schema_digest": null}),
            Some("n-2"),
        )
        .await;
    assert!(!refused.ok);
    assert_eq!(notifier.posted().len(), 1);

    // Each waiting run is its own item.
    let deploy = request(&mut client, "deploy", json!({"target": "prod"}), "n-3").await;
    let posted = notifier.posted();
    assert_eq!(posted.len(), 2);
    assert_eq!(posted[1].item, deploy);
    assert_eq!(
        posted[1].body,
        "Deploy is waiting for your confirmation in Overcoil."
    );
    running.stop().await;
}

/// A waiting run's notice is taken back once the run stops waiting, whatever ended the wait: a
/// client's cancellation, the person's decline, their confirmation, or the confirmation's expiry
/// (`ARCHITECTURE.md` §9.5). A notice withdrawn is never posted again for its run.
#[tokio::test]
async fn a_waiting_runs_notice_is_withdrawn_once_it_is_answered_cancelled_or_expired() {
    let temp = world();
    let notifier = Arc::new(RecordingNotifier::default());
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let inputs = || json!({"word": "hi", "token": SECRET});

    let cancelled = request(&mut client, "greet", inputs(), "w-1").await;
    assert!(notifier.withdrawn().is_empty(), "it waits");
    ok(client
        .call("run.cancel", json!({"run_id": cancelled}), None)
        .await);
    assert_eq!(notifier.withdrawn(), std::slice::from_ref(&cancelled));

    let declined = request(&mut client, "greet", inputs(), "w-2").await;
    ok(answer(
        &mut app,
        &declined,
        "decline",
        json!("0".repeat(64)),
        Value::Null,
    )
    .await);
    assert_eq!(notifier.withdrawn(), [cancelled.clone(), declined.clone()]);

    let confirmed = request(&mut client, "greet", inputs(), "w-3").await;
    let fingerprint = fingerprint_of(&mut app, &confirmed).await;
    ok(confirm(&mut app, &confirmed, fingerprint).await);
    assert_eq!(
        notifier.withdrawn(),
        [cancelled.clone(), declined.clone(), confirmed.clone()]
    );
    assert_eq!(client.wait_for_run(&confirmed).await["state"], "succeeded");

    let expired = request(&mut client, "greet", inputs(), "w-4").await;
    clock.0.fetch_add(
        overcoil_runtime::CONFIRMATION_LIFETIME_MS + 1,
        Ordering::SeqCst,
    );
    assert!(pending(&mut app).await.is_empty());
    let ended = [cancelled, declined, confirmed, expired];
    assert_eq!(notifier.withdrawn(), ended);

    // Each run posted once and was withdrawn once.
    let posted: Vec<String> = notifier
        .posted()
        .into_iter()
        .filter(|notice| notice.title == WAITING_TITLE)
        .map(|notice| notice.item)
        .collect();
    assert_eq!(posted, ended);
    running.stop().await;
}

/// A runtime that starts takes back what an earlier one left in Notification Center about
/// something that no longer waits: a run its restart ended, an item that cleared meanwhile. A
/// notice that reports what happened stays.
#[tokio::test]
async fn a_start_withdraws_the_waiting_notices_an_earlier_runtime_left() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let (mut client, _app) = clients(&temp, &running).await;
    let left = request(&mut client, "greet", json!({"token": SECRET}), "s-1").await;
    running.stop().await;

    let notifier = Arc::new(RecordingNotifier::default());
    let command = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    *notifier.delivered.lock().unwrap() = Some(vec![
        format!("finished.{command}"),
        format!("failures.{command}"),
        left.clone(),
        "lockdown".to_owned(),
        format!("flow.{left}"),
    ]);
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let (mut client, _app) = clients(&temp, &running).await;
    assert_eq!(
        status(&mut client, &left).await,
        (
            "rejected".to_owned(),
            Some("confirmation_expired".to_owned())
        ),
        "the restart ended the wait"
    );
    assert_eq!(
        notifier.withdrawn(),
        [format!("flow.{left}"), "lockdown".to_owned(), left]
    );
    running.stop().await;
}

/// `run.preview` reports the fingerprint `run.request` binds for the same inputs, so an answer
/// carrying the fingerprint of the preview the person saw confirms exactly the run they asked
/// for (`spec/policy/decisions.md`, a run the person asks for in the app). Other inputs, a
/// sensitive one included, are another fingerprint, and a preview the runtime can't prepare has
/// none.
#[tokio::test]
async fn a_preview_fingerprints_the_invocation_its_request_waits_with() {
    let temp = world();
    let unapproved = String::from_utf8(greet())
        .unwrap()
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3001",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3009",
        )
        .replace("name: greet", "name: unapproved");
    temp.write_command("unapproved", unapproved.as_bytes());
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let inputs = json!({"word": "hi", "token": SECRET});
    let preview = |command: &str, inputs: &Value| json!({"command": command, "inputs": inputs, "expected_schema_digest": null});

    let seen = ok(client
        .call("run.preview", preview("greet", &inputs), None)
        .await)["invocation_fingerprint"]
        .clone();
    assert_eq!(seen.as_str().unwrap().len(), 64, "{seen}");
    for other in [
        json!({"word": "ho", "token": SECRET}),
        json!({"word": "hi", "token": "another-token"}),
    ] {
        let fingerprint = ok(client
            .call("run.preview", preview("greet", &other), None)
            .await)["invocation_fingerprint"]
            .clone();
        assert_eq!(fingerprint.as_str().unwrap().len(), 64, "{other}");
        assert_ne!(fingerprint, seen, "{other}");
    }
    let unprepared = ok(client
        .call("run.preview", preview("unapproved", &inputs), None)
        .await);
    assert_eq!(
        unprepared["invocation_fingerprint"],
        Value::Null,
        "the admission gate refuses it, so nothing is prepared"
    );

    let run_id = request(&mut client, "greet", inputs, "p-1").await;
    assert_eq!(fingerprint_of(&mut app, &run_id).await, seen);
    let confirmed = ok(confirm(&mut app, &run_id, seen).await);
    assert_eq!(confirmed["state"], "queued");
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    running.stop().await;
}

#[tokio::test]
async fn a_target_is_named_never_typed_and_a_decline_or_a_stale_fingerprint_ends_the_run() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;

    // A carried-over `confirm_target` runs as `touch_id`: `run.pending` names its target, and
    // any target response is refused, the right value included.
    let first = request(&mut client, "deploy", json!({"target": "prod"}), "d-1").await;
    let listed = pending(&mut app).await;
    assert_eq!(listed[0]["policy"], "confirm_target");
    assert_eq!(
        listed[0]["target"],
        json!({"kind": "inputs", "params": ["target"]})
    );
    let fingerprint = listed[0]["invocation_fingerprint"].clone();
    for form in [
        json!({"kind": "inputs", "values": {"target": "prod"}}),
        json!({"kind": "inputs", "values": {"target": "Prod"}}),
        json!({"kind": "label", "text": "prod"}),
    ] {
        let refused = answer(
            &mut app,
            &first,
            "confirm",
            fingerprint.clone(),
            form.clone(),
        )
        .await;
        assert_eq!(
            code(&refused),
            ("invalid_params", Some("/params/target")),
            "{form}"
        );
    }
    // Nothing was declined: the run still waits, and Touch ID confirms it.
    assert_eq!(pending(&mut app).await.len(), 1);
    let unproven = answer(
        &mut app,
        &first,
        "confirm",
        fingerprint.clone(),
        Value::Null,
    )
    .await;
    assert_eq!(code(&unproven).0, "presence_required");
    let confirmed = ok(confirm(&mut app, &first, fingerprint).await);
    assert_eq!(confirmed["state"], "queued");
    assert_eq!(client.wait_for_run(&first).await["state"], "succeeded");

    // A label target, named and confirmed the same way.
    let labelled = request(&mut client, "rotate", json!({}), "r-1").await;
    let listed = pending(&mut app).await;
    assert_eq!(
        listed[0]["target"],
        json!({"kind": "label", "text": "production"})
    );
    let fingerprint = fingerprint_of(&mut app, &labelled).await;
    ok(confirm(&mut app, &labelled, fingerprint).await);
    assert_eq!(client.wait_for_run(&labelled).await["state"], "succeeded");

    // A decline needs no presence.
    let declined = request(&mut client, "greet", json!({"token": SECRET}), "g-1").await;
    let declined_answer = ok(answer(
        &mut app,
        &declined,
        "decline",
        json!("0".repeat(64)),
        Value::Null,
    )
    .await);
    assert_eq!(declined_answer["state"], "rejected");
    assert_eq!(
        status(&mut client, &declined).await,
        (
            "rejected".to_owned(),
            Some("confirmation_declined".to_owned())
        )
    );

    // A confirmation carrying a fingerprint the pending run doesn't have ends it, before its
    // presence is read.
    let stale = request(&mut client, "greet", json!({"token": SECRET}), "g-2").await;
    let refused = answer(
        &mut app,
        &stale,
        "confirm",
        json!("0".repeat(64)),
        Value::Null,
    )
    .await;
    assert_eq!(code(&refused).0, "confirmation_expired");
    assert_eq!(
        status(&mut client, &stale).await,
        (
            "rejected".to_owned(),
            Some("confirmation_expired".to_owned())
        )
    );
    assert!(pending(&mut app).await.is_empty());
    running.stop().await;

    let store = temp.open_store();
    for (run, state) in [
        (&first, "used"),
        (&labelled, "used"),
        (&declined, "declined"),
        (&stale, "invalidated"),
    ] {
        assert_eq!(
            store.confirmation(run).unwrap().unwrap().state,
            state,
            "{run}"
        );
    }
}

/// `ARCHITECTURE.md` §10.2: a `touch_id` run never dispatches without a valid presence assertion bound
/// to its invocation fingerprint. The assertion must come from a challenge issued for that run
/// and that invocation: one for another run with the same invocation, one for another decision,
/// a replayed one and one for an invocation that changed all leave the run waiting or end it,
/// and nothing is spawned until the right one arrives.
#[tokio::test]
async fn a_touch_id_run_dispatches_only_with_an_assertion_for_its_own_run_and_invocation() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let reason = |response: &Response| {
        assert_eq!(code(response).0, "presence_required", "{response:?}");
        response.error.as_ref().unwrap().details["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let inputs = json!({"word": "hi", "token": SECRET});

    let first = request(&mut client, "greet", inputs.clone(), "t-1").await;
    let fingerprint = fingerprint_of(&mut app, &first).await;
    // The challenge names the run and answers no payload; its decision fingerprint is the
    // invocation fingerprint.
    let issued = ok(app.run_challenge(&first, &fingerprint).await);
    assert_eq!(issued["challenge"]["decision_fingerprint"], fingerprint);
    assert!(issued.get("payload").is_none(), "{issued:?}");
    let unused = support::answering(&issued["challenge"]);
    // A challenge for a fingerprint the run doesn't have is refused, and ends the run as the
    // answer would.
    let wrong = app.run_challenge(&first, &json!("0".repeat(64))).await;
    assert_eq!(code(&wrong).0, "confirmation_expired");
    assert_eq!(
        status(&mut client, &first).await,
        (
            "rejected".to_owned(),
            Some("confirmation_expired".to_owned())
        )
    );

    // The same invocation requested again has the same fingerprint, but the first run's
    // assertion names the first run.
    let second = request(&mut client, "greet", inputs.clone(), "t-2").await;
    assert_eq!(fingerprint_of(&mut app, &second).await, fingerprint);
    let other_run = app
        .confirm_with(&second, &fingerprint, unused.clone())
        .await;
    assert_eq!(reason(&other_run), "decision_mismatch");
    // An assertion obtained for a decision that appends a record binds its payload, not this
    // run.
    let retention_challenge = ok(app
        .call(
            "decision.challenge",
            json!({"retention": {"command_id": null, "metadata_only": false, "run_max_count": 5, "run_max_age_ms": null, "run_max_output_bytes": null, "artifact_budget_bytes": null, "artifact_max_age_ms": null}}),
            None,
        )
        .await);
    let for_retention = support::answering(&retention_challenge["challenge"]);
    let other_decision = app.confirm_with(&second, &fingerprint, for_retention).await;
    assert_eq!(reason(&other_decision), "decision_mismatch");
    let missing = app.confirm_with(&second, &fingerprint, Value::Null).await;
    assert_eq!(reason(&missing), "missing");
    // Every refusal left it waiting, and nothing ran.
    assert_eq!(
        status(&mut client, &second).await,
        ("awaiting_confirmation".to_owned(), None)
    );

    // Its own assertion confirms it once; the challenge is consumed with the answer.
    let own = app.run_presence(&second, &fingerprint).await;
    ok(app.confirm_with(&second, &fingerprint, own.clone()).await);
    assert_eq!(client.wait_for_run(&second).await["state"], "succeeded");
    let consumed = temp
        .open_store()
        .challenge(own["challenge"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(consumed.consumed);
    assert_eq!(consumed.run_id.as_deref(), Some(second.as_str()));

    // A replay of a consumed assertion is `used`, on a run of the same invocation too.
    let third = request(&mut client, "greet", inputs, "t-3").await;
    let replayed = app.confirm_with(&third, &fingerprint, own).await;
    assert_eq!(reason(&replayed), "used");
    assert_eq!(
        status(&mut client, &third).await,
        ("awaiting_confirmation".to_owned(), None)
    );
    running.stop().await;
}

#[tokio::test]
async fn an_unanswered_confirmation_expires_on_the_runtimes_clock_and_frees_the_command() {
    let temp = world();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let first = request(&mut client, "greet", json!({"token": SECRET}), "g-1").await;
    let busy = client
        .call(
            "run.request",
            json!({"command": "greet", "inputs": {"token": SECRET}, "expected_schema_digest": null}),
            Some("g-2"),
        )
        .await;
    assert_eq!(code(&busy).0, "already_running");

    // Live through its expiry instant.
    clock.0.store(
        NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS,
        Ordering::SeqCst,
    );
    assert_eq!(pending(&mut app).await.len(), 1);
    // Expired one millisecond later: the run is rejected and the command is free.
    clock.0.fetch_add(1, Ordering::SeqCst);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(
        status(&mut client, &first).await,
        (
            "rejected".to_owned(),
            Some("confirmation_expired".to_owned())
        )
    );
    let second = request(&mut client, "greet", json!({"token": SECRET}), "g-3").await;

    // Nobody asks: the runtime's own tick ends it.
    clock.0.fetch_add(
        overcoil_runtime::CONFIRMATION_LIFETIME_MS + 1,
        Ordering::SeqCst,
    );
    let ended = client.wait_for_run(&second).await;
    assert_eq!(ended["state"], "rejected");
    assert_eq!(ended["rejection"]["code"], "confirmation_expired");
    running.stop().await;

    let store = temp.open_store();
    for run in [&first, &second] {
        assert_eq!(store.confirmation(run).unwrap().unwrap().state, "expired");
    }
}

/// A run's challenge lasts its 120 seconds, and expires with the confirmation it answers when
/// that comes first, so Touch ID is never asked for a run that can no longer start.
#[tokio::test]
async fn a_runs_challenge_never_outlives_its_confirmation() {
    let temp = world();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let first = request(&mut client, "greet", json!({"token": SECRET}), "c-1").await;
    let fingerprint = fingerprint_of(&mut app, &first).await;
    let fresh = ok(app.run_challenge(&first, &fingerprint).await);
    assert_eq!(
        fresh["challenge"]["expires_at"],
        overcoil_protocol::time::to_time(NOW_MS + 120_000)
    );
    // Thirty seconds before the confirmation expires, the challenge expires with it.
    let late = NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS - 30_000;
    clock.0.store(late, Ordering::SeqCst);
    let issued = ok(app.run_challenge(&first, &fingerprint).await);
    assert_eq!(
        issued["challenge"]["expires_at"],
        overcoil_protocol::time::to_time(NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS)
    );
    running.stop().await;
}

#[tokio::test]
async fn a_new_admission_invalidates_the_waiting_runs_it_affects_at_once() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let waiting = request(&mut client, "greet", json!({"token": SECRET}), "g-1").await;
    let other = request(&mut client, "deploy", json!({"target": "prod"}), "d-1").await;

    let shown = ok(app
        .call("command.show", json!({"command": "greet"}), None)
        .await);
    ok(app
        .admit(json!({"decision": {
            "command_id": shown["id"],
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": [],
            "secret_grants": []
        }}))
        .await);
    // No wait: the decision's own hold on the store ended it.
    assert_eq!(
        status(&mut client, &waiting).await,
        (
            "rejected".to_owned(),
            Some("confirmation_expired".to_owned())
        )
    );
    let still = pending(&mut app).await;
    assert_eq!(still.len(), 1, "another command's run is untouched");
    assert_eq!(still[0]["run_id"], other.as_str());
    running.stop().await;
    assert_eq!(
        temp.open_store()
            .confirmation(&waiting)
            .unwrap()
            .unwrap()
            .state,
        "invalidated"
    );
}

/// Every file under the directory, recursively.
fn files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// `spec/policy/decisions.md`: the sensitive value `run.pending` shows the app is stored nowhere,
/// and a `confirm_target` run whose target is that sensitive input is confirmed by re-entering
/// it. After the run is listed, confirmed and run (a command that prints nothing), no file under
/// the support directory holds the value: not the store, its write-ahead log, a run directory
/// or a credential. The protocol endpoint's record of the run doesn't carry it either. What the
/// runtime writes to standard error never names an input; the types that carry the value
/// withhold it from `Debug` (`overcoil_protocol::decisions`).
#[tokio::test]
async fn sensitive_values_reach_the_app_alone_and_are_stored_nowhere() {
    let temp = Temp::new();
    let bytes = String::from_utf8(deploy())
        .unwrap()
        .replace(
            "  - name: target\n    type: text\n",
            "  - name: target\n    type: text\n    sensitive: true\n",
        )
        .replace(
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"target\"}]",
            "[\"/usr/bin/true\", {\"param\": \"target\"}]",
        )
        .into_bytes();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("deploy", &bytes);
        admit(
            &temp,
            &mut store,
            "deploy.md",
            &bytes,
            Policy::ConfirmTarget,
            Some(Target::Inputs {
                params: vec!["target".to_owned()],
            }),
        );
    }
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let run_id = request(&mut client, "deploy", json!({"target": SECRET}), "s-1").await;
    let listed = pending(&mut app).await;
    assert_eq!(listed[0]["inputs"]["target"], SECRET);
    assert_eq!(
        listed[0]["invocation"]["argv"],
        json!(["/usr/bin/true", SECRET])
    );
    let fingerprint = listed[0]["invocation_fingerprint"].clone();
    let confirmed = ok(confirm(&mut app, &run_id, fingerprint).await);
    assert_eq!(confirmed["state"], "queued");
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert!(!serde_json::to_string(&run).unwrap().contains(SECRET));
    running.stop().await;

    for file in files_under(&temp.support) {
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !bytes
                .windows(SECRET.len())
                .any(|window| window == SECRET.as_bytes()),
            "{} holds the sensitive value",
            file.display()
        );
    }
}

/// `app.open` at a waiting run opens the app at the run's item, as a click on its notice does,
/// and changes nothing: the run still waits for the person. Repeating it opens the item again.
/// A run the caller can't see, a malformed target, a view the app's link can't name and a
/// system that didn't take the request open nothing the caller could rely on.
#[tokio::test]
async fn app_open_brings_the_app_forward_at_a_waiting_run_and_changes_nothing() {
    let temp = world();
    let notifier = OpeningNotifier::new();
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;
    let greet = request(
        &mut client,
        "greet",
        json!({"word": "hi", "token": SECRET}),
        "o-1",
    )
    .await;

    let open = json!({"view": "run", "target": {"run_id": greet}});
    let opened = ok(client.call("app.open", open.clone(), None).await);
    assert_eq!(
        opened,
        json!({"view": "run", "opened": true})
            .as_object()
            .cloned()
            .unwrap()
    );
    assert_eq!(notifier.opened(), std::slice::from_ref(&greet));
    assert_eq!(item_url(&greet), format!("overcoil://item/{greet}"));
    assert_eq!(
        status(&mut client, &greet).await,
        ("awaiting_confirmation".to_owned(), None)
    );
    assert_eq!(pending(&mut app).await.len(), 1);
    ok(client.call("app.open", open.clone(), None).await);
    assert_eq!(notifier.opened(), [greet.clone(), greet.clone()]);

    let unknown = client
        .call(
            "app.open",
            json!({"view": "run", "target": {"run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8"}}),
            None,
        )
        .await;
    assert_eq!(code(&unknown).0, "run_not_found");
    let extra = client
        .call(
            "app.open",
            json!({"view": "run", "target": {"run_id": greet, "approve": true}}),
            None,
        )
        .await;
    assert_eq!(
        code(&extra),
        ("invalid_params", Some("/params/target/approve"))
    );
    let review = client
        .call(
            "app.open",
            json!({"view": "review", "target": {"command": "greet"}}),
            None,
        )
        .await;
    assert_eq!(code(&review).0, "app_unavailable");
    assert_eq!(notifier.opened().len(), 2);

    notifier.takes.store(false, Ordering::SeqCst);
    let refused = client.call("app.open", open, None).await;
    assert_eq!(code(&refused).0, "app_unavailable");
    assert_eq!(
        status(&mut client, &greet).await,
        ("awaiting_confirmation".to_owned(), None)
    );
    running.stop().await;
}

/// A carried-over `allow_scoped` admission with an `exact` scope runs as `automatic` inside its
/// scope and as `touch_id` outside it (`spec/policy/policies.json`, `recorded`): the saved inputs
/// run with no prompt, and any others wait for a confirmation that takes presence.
#[tokio::test]
async fn an_exact_scope_carried_over_asks_for_touch_id_outside_it() {
    use overcoil_store::invocation::{BoundValue, Scope};
    let temp = Temp::new();
    let bytes = br#"---
overcoil: 1
id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3004"
name: echo
title: Echo
risk: low
cwd: /tmp
timeout_seconds: 10
params:
  - name: word
    type: text
---

# Echo

Prints a word.

## Run

```argv
["/usr/bin/printf", "%s", {"param": "word"}]
```
"#;
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("echo", bytes);
        let command = parse(bytes).command.expect("the command is valid");
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: command.frontmatter.id.clone(),
                    executable_digest: overcoil_format::executable_digest(&command),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation: 1,
                    policy: Policy::AllowScoped,
                    profiles: Vec::new(),
                    root: temp.root_id.clone(),
                    schema_digest: overcoil_format::schema_digest(&command),
                    scope: Some(Scope::Exact {
                        inputs: [("word".to_owned(), BoundValue::Text("saved".to_owned()))]
                            .into_iter()
                            .collect(),
                    }),
                    secret_grants: Vec::new(),
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: "echo.md".to_owned(),
                    },
                    target: None,
                    examples: None,
                    flow: None,
                }),
                NOW_MS,
            )
            .unwrap();
    }
    let running = start(temp.config()).await.unwrap();
    let (mut client, mut app) = clients(&temp, &running).await;

    let inside = ok(client
        .call(
            "run.request",
            json!({"command": "echo", "inputs": {"word": "saved"}, "expected_schema_digest": null}),
            Some("e-1"),
        )
        .await);
    assert_ne!(inside["state"], "awaiting_confirmation", "{inside:?}");
    let inside = inside["run_id"].as_str().unwrap().to_owned();
    assert_eq!(client.wait_for_run(&inside).await["state"], "succeeded");

    let outside = request(&mut client, "echo", json!({"word": "other"}), "e-2").await;
    let fingerprint = fingerprint_of(&mut app, &outside).await;
    let unproven = answer(
        &mut app,
        &outside,
        "confirm",
        fingerprint.clone(),
        Value::Null,
    )
    .await;
    assert_eq!(code(&unproven).0, "presence_required");
    ok(confirm(&mut app, &outside, fingerprint).await);
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    running.stop().await;
}
