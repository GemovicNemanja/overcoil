//! Values typed into the command line, over the real sockets (`spec/protocol/operations.md`,
//! `secret.add`; `spec/policy/decisions.md`, `decision.secret_add`): the request holds the slot
//! alone and the runtime's memory the value; the person saves it with one assertion bound to the
//! request and the slot; the value is dropped once the request is decided, declined, expired or
//! its runtime stops; and no response, request, history row or stored byte holds it.
//!
//! Every value is a fake one, and the keychain the in-memory one behind the store's interface.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::{Running, start};
use serde_json::{Map, Value, json};
use support::{
    Client, FakeClock, FakeVerifier, NOW_MS, Temp, answering, refuses_every_bad_assertion_in,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE: &str = "fake-typed-value-6e2b";
    pub const NEWER: &str = "fake-typed-newer-01fa";
    pub const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

    pub struct World {
        pub temp: Temp,
        pub running: Running,
        pub clock: Arc<FakeClock>,
        pub app: Client,
        pub local: Client,
    }

    pub async fn started(temp: Temp, clock: Arc<FakeClock>) -> World {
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
        }
    }

    pub async fn world() -> World {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        drop(store);
        started(temp, Arc::new(FakeClock(AtomicI64::new(NOW_MS)))).await
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refused(response: &Response) -> (String, Option<String>) {
        let error = response.error.as_ref().expect("a refusal");
        (error.code.clone(), error.field.clone())
    }

    pub async fn add(local: &mut Client, slot: &str, value: &str) -> Response {
        local
            .call("secret.add", json!({"slot": slot, "value": value}), None)
            .await
    }

    pub async fn challenge(app: &mut Client, request_id: &str, slot: &str) -> Response {
        app.call(
            "decision.challenge",
            json!({"secret_add": {"request_id": request_id, "decision": {"slot": slot}}}),
            None,
        )
        .await
    }

    pub async fn decide(
        app: &mut Client,
        request_id: &str,
        slot: &str,
        presence: Value,
    ) -> Response {
        app.call(
            "decision.secret_add",
            json!({"request_id": request_id, "decision": {"slot": slot}, "presence": presence}),
            None,
        )
        .await
    }

    /// The person's Save with Touch ID: the challenge, then the decision with its assertion.
    pub async fn save(app: &mut Client, request_id: &str, slot: &str) -> Response {
        let issued = challenge(app, request_id, slot).await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        decide(app, request_id, slot, answering(&result["challenge"])).await
    }

    pub async fn status(local: &mut Client, request_id: &str) -> Map<String, Value> {
        ok(local
            .call("request.status", json!({"request_id": request_id}), None)
            .await)
    }

    pub fn held(temp: &Temp, slot: &str) -> Option<String> {
        temp.keys
            .secret(slot)
            .map(|value| value.expose().to_owned())
    }

    /// Waits, within a bound no healthy runtime reaches, until the runtime holds `count` values.
    pub async fn holds(running: &Running, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while running.typed_values_held() != count {
            assert!(Instant::now() < deadline, "{}", running.typed_values_held());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Whether any file under `dir` holds `needle`.
    pub fn stored_under(dir: &std::path::Path, needle: &str) -> bool {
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

    pub fn holds_no_fake(text: &str) {
        for fake in [FAKE, NEWER] {
            assert!(!text.contains(fake), "a value reached {text}");
        }
    }
}

use helpers::*;

/// A typed value waits in memory with a request that holds only its slot, the person saves it
/// with Touch ID, and the value is then the keychain's alone: no answer, request, history row or
/// stored byte holds it. Asking again for the same slot while it waits holds the newer value.
#[tokio::test]
async fn a_typed_value_is_saved_and_held_nowhere_else() {
    let mut world = world().await;
    let mut seen = Vec::new();
    let first = add(&mut world.local, "fake_typed", FAKE).await;
    let request_id = first.result.as_ref().unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(first.result.as_ref().unwrap()["state"], "pending");
    seen.push(first);
    let again = add(&mut world.local, "fake_typed", NEWER).await;
    assert_eq!(
        again.result.as_ref().unwrap()["request_id"],
        json!(request_id)
    );
    seen.push(again);
    assert_eq!(world.running.typed_values_held(), 1);

    let waiting = status(&mut world.local, &request_id).await;
    assert_eq!(waiting["kind"], "secret_add");
    assert_eq!(waiting["decision"], json!({"slot": "fake_typed"}));
    let pending = world.app.call("request.pending", json!({}), None).await;
    assert_eq!(
        pending.result.as_ref().unwrap()["requests"][0]["decision"],
        json!({"slot": "fake_typed"})
    );
    seen.push(pending);

    let saved = save(&mut world.app, &request_id, "fake_typed").await;
    let result = saved.result.clone().unwrap();
    assert_eq!(result["saved"]["slot"], "fake_typed");
    assert_eq!(result["saved"]["replaced"], false);
    seen.push(saved);
    assert_eq!(held(&world.temp, "fake_typed").as_deref(), Some(NEWER));
    assert_eq!(world.running.typed_values_held(), 0);
    assert_eq!(
        status(&mut world.local, &request_id).await["state"],
        "decided"
    );
    for (op, params) in [
        ("request.status", json!({"request_id": request_id})),
        ("secret.list", json!({})),
        ("history.list", json!({})),
    ] {
        seen.push(world.local.call(op, params, None).await);
    }
    assert!(seen.last().unwrap().ok, "{:?}", seen.last().unwrap().error);
    let listed = world.local.call("secret.list", json!({}), None).await;
    assert_eq!(
        listed.result.as_ref().unwrap()["items"][0]["slot"],
        "fake_typed"
    );
    for response in &seen {
        holds_no_fake(&serde_json::to_string(response).unwrap());
    }
    for fake in [FAKE, NEWER] {
        assert!(
            !stored_under(&world.temp.support, fake),
            "the store holds {fake}"
        );
    }
}

/// What a typed value's request may hold is checked without echoing it, `request.create` can't
/// make one, and the request carries no envelope `request_id`, so nothing derived from the value
/// is kept to deduplicate it.
#[tokio::test]
async fn a_typed_value_is_checked_and_never_echoed() {
    let mut world = world().await;
    let large = "a".repeat(16_385);
    for (slot, value, code, field) in [
        ("Bad", FAKE, "invalid_params", "/params/slot"),
        ("fake_typed", "", "invalid_params", "/params/value"),
        (
            "fake_typed",
            "fake\0value",
            "invalid_params",
            "/params/value",
        ),
        ("fake_typed", large.as_str(), "too_large", "/params/value"),
    ] {
        let refusal = add(&mut world.local, slot, value).await;
        assert_eq!(
            refused(&refusal),
            (code.to_owned(), Some(field.to_owned())),
            "{slot}"
        );
        holds_no_fake(&serde_json::to_string(&refusal).unwrap());
    }
    let wrapped = world
        .local
        .call(
            "request.create",
            json!({"kind": "secret_add", "decision": {"slot": "fake_typed"}}),
            Some("typed-1"),
        )
        .await;
    assert_eq!(
        refused(&wrapped),
        ("invalid_params".to_owned(), Some("/params/kind".to_owned()))
    );
    let deduplicated = world
        .local
        .call(
            "secret.add",
            json!({"slot": "fake_typed", "value": FAKE}),
            Some("typed-2"),
        )
        .await;
    assert_eq!(refused(&deduplicated).0, "invalid_envelope");
    assert_eq!(world.running.typed_values_held(), 0);
}

/// Declining and expiry each drop the value, and an answer then saves nothing.
#[tokio::test]
async fn an_ended_request_drops_its_value() {
    let mut world = world().await;
    let declined = ok(add(&mut world.local, "fake_declined", FAKE).await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let issued = ok(challenge(&mut world.app, &declined, "fake_declined").await);
    ok(world
        .app
        .call(
            "decision.decline_request",
            json!({"request_id": declined}),
            None,
        )
        .await);
    assert_eq!(world.running.typed_values_held(), 0);
    let late = decide(
        &mut world.app,
        &declined,
        "fake_declined",
        answering(&issued["challenge"]),
    )
    .await;
    assert_eq!(refused(&late).0, "not_found");
    assert_eq!(held(&world.temp, "fake_declined"), None);

    let expiring = ok(add(&mut world.local, "fake_expiring", FAKE).await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    holds(&world.running, 1).await;
    world.clock.0.fetch_add(WEEK_MS + 1, Ordering::SeqCst);
    // The runtime's own clock tick drops it, with no request made.
    holds(&world.running, 0).await;
    assert_eq!(
        status(&mut world.local, &expiring).await["state"],
        "expired"
    );
    let refusal = save(&mut world.app, &expiring, "fake_expiring").await;
    assert_eq!(refused(&refusal).0, "not_found");
    assert_eq!(held(&world.temp, "fake_expiring"), None);
}

/// A runtime that starts holds no typed value, so it ends every request for one as expired.
#[tokio::test]
async fn a_restart_ends_every_typed_request() {
    let world = world().await;
    let World {
        temp,
        running,
        clock,
        mut local,
        app,
    } = world;
    let request_id = ok(add(&mut local, "fake_restart", FAKE).await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    drop((local, app));
    running.stop().await;
    let mut world = started(temp, clock).await;
    assert_eq!(world.running.typed_values_held(), 0);
    assert_eq!(
        status(&mut world.local, &request_id).await["state"],
        "expired"
    );
    let refusal = save(&mut world.app, &request_id, "fake_restart").await;
    assert_eq!(refused(&refusal).0, "not_found");
    assert_eq!(held(&world.temp, "fake_restart"), None);
}

/// Presence is required and binds the request and its slot.
#[tokio::test]
async fn presence_binds_the_request_and_its_slot() {
    let mut world = world().await;
    let first = ok(add(&mut world.local, "fake_first", FAKE).await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let issued = ok(challenge(&mut world.app, &first, "fake_first").await);
    let used = answering(&issued["challenge"]);
    ok(decide(&mut world.app, &first, "fake_first", used.clone()).await);

    let second = ok(add(&mut world.local, "fake_second", NEWER).await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let other = ok(add(&mut world.local, "fake_other", NEWER).await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let for_other = ok(challenge(&mut world.app, &other, "fake_other").await);
    let mismatched = decide(
        &mut world.app,
        &second,
        "fake_second",
        answering(&for_other["challenge"]),
    )
    .await;
    assert_eq!(
        mismatched.error.as_ref().unwrap().details["reason"],
        "decision_mismatch"
    );
    let wrong_slot = decide(&mut world.app, &second, "fake_other", used.clone()).await;
    assert_eq!(
        refused(&wrong_slot),
        (
            "invalid_params".to_owned(),
            Some("/params/request_id".to_owned())
        )
    );
    let named = json!({"request_id": second, "decision": {"slot": "fake_second"}});
    let params = |presence: Value| json!({"request_id": second, "decision": {"slot": "fake_second"}, "presence": presence});
    refuses_every_bad_assertion_in(
        &mut world.app,
        &world.temp,
        &world.clock,
        "decision.secret_add",
        "secret_add",
        &named,
        &used,
        &params,
    )
    .await;
    assert_eq!(held(&world.temp, "fake_second"), None);
    assert_eq!(status(&mut world.local, &second).await["state"], "pending");
}
