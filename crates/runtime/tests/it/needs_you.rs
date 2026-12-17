//! What joins Needs you besides runs and flows is notified over a served runtime
//! (`spec/design/core-screens.md`, Notifications), through the notifier the test substitutes, so
//! nothing is shown: a command waiting for approval, a client's request and a client asking to
//! connect each post one notice under their own item, and each notice is withdrawn once its item
//! is answered, declined or expires.

#![cfg(debug_assertions)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use overcoil_runtime::notifications::{
    APPROVAL_TITLE, ENROLLMENT_TITLE, REQUEST_TITLE, approval_item,
};
use overcoil_runtime::serve::start;
use serde_json::json;

use crate::enrollment::helpers::{Greeted, key};
use crate::requests::helpers::{
    WEEK_MS, admit_show_env, app_client, ask, local, ok, show_env_id, tools, world,
};
use crate::support::{FakeClock, FakeVerifier, NOW_MS, RecordingNotifier};

/// Waits, within a bound no healthy run reaches, until `item`'s notice has been withdrawn.
async fn withdrawn(notifier: &RecordingNotifier, item: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !notifier
        .withdrawn()
        .iter()
        .any(|withdrawn| withdrawn == item)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "{item} was never withdrawn: {:?}",
            notifier.withdrawn()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// How many notices were posted under `item`.
fn posted(notifier: &RecordingNotifier, item: &str) -> usize {
    notifier
        .posted()
        .iter()
        .filter(|notice| notice.item == item)
        .count()
}

/// A command waiting for approval is notified once under its own item, and its notice is
/// withdrawn once the person approves the version; a change to the file notifies again, saying
/// it changed.
#[tokio::test]
async fn a_command_waiting_for_approval_is_notified_until_it_is_approved() {
    let temp = world();
    let notifier = Arc::new(RecordingNotifier::default());
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let command_id = show_env_id(&mut client).await;
    let item = approval_item(command_id.as_str().unwrap());

    // The start found it waiting, and nothing else in the world waits.
    notifier.posted_under(&item).await;
    let notice = notifier
        .posted()
        .into_iter()
        .find(|notice| notice.item == item)
        .unwrap();
    assert_eq!(notice.title, APPROVAL_TITLE);
    assert!(
        notice
            .body
            .ends_with("is new and waits for your approval in Overcoil.")
    );
    assert!(
        notifier
            .posted()
            .iter()
            .all(|notice| notice.item.starts_with("approval.")),
        "{:?}",
        notifier.posted()
    );
    assert_eq!(posted(&notifier, &item), 1);

    ok(client
        .call(
            "profile.save",
            json!({"name": "tools", "base_revision": null, "profile": tools("text")}),
            Some("save-1"),
        )
        .await);
    ok(admit_show_env(&mut app, json!([{"name": "tools", "revision": 1}])).await);
    withdrawn(&notifier, &item).await;
    assert_eq!(posted(&notifier, &item), 1, "nothing posted again");
    running.stop().await;
}

/// A client's request is notified once under its request ID and withdrawn once the person
/// declines it; another is withdrawn once it expires on the runtime's clock.
#[tokio::test]
async fn a_request_is_notified_until_it_is_declined_or_expires() {
    let temp = world();
    let notifier = Arc::new(RecordingNotifier::default());
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let reset = json!({"command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7800"});

    let declined = ok(ask(&mut client, "state_reset", reset.clone(), "n-1").await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    notifier.posted_under(&declined).await;
    let notice = notifier
        .posted()
        .into_iter()
        .find(|notice| notice.item == declined)
        .unwrap();
    assert_eq!(notice.title, REQUEST_TITLE);
    assert_eq!(notice.opens, declined);
    ok(app
        .call(
            "decision.decline_request",
            json!({"request_id": declined}),
            None,
        )
        .await);
    withdrawn(&notifier, &declined).await;

    let expiring = ok(ask(&mut client, "state_reset", reset, "n-2").await)["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    notifier.posted_under(&expiring).await;
    clock.0.fetch_add(WEEK_MS + 1, Ordering::SeqCst);
    withdrawn(&notifier, &expiring).await;
    assert_eq!(posted(&notifier, &declined), 1);
    assert_eq!(posted(&notifier, &expiring), 1);
    running.stop().await;
}

/// A client asking to connect is notified once under its enrollment ID, naming no client, and
/// withdrawn once the person rejects it.
#[tokio::test]
async fn a_client_asking_to_connect_is_notified_until_it_is_answered() {
    let temp = world();
    let notifier = Arc::new(RecordingNotifier::default());
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut app = app_client(&running).await;
    let mut asking = Greeted::open(&running).await;
    let begun = ok(asking.begin("codex", "mcp", &key(3)).await);
    let enrollment_id = begun["enrollment_id"].as_str().unwrap().to_owned();
    notifier.posted_under(&enrollment_id).await;
    let notice = notifier
        .posted()
        .into_iter()
        .find(|notice| notice.item == enrollment_id)
        .unwrap();
    assert_eq!(notice.title, ENROLLMENT_TITLE);
    assert!(
        !format!("{notice:?}").contains("Claude Code"),
        "the client's own name is its claim, never the notice's"
    );
    ok(app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": enrollment_id}),
            None,
        )
        .await);
    withdrawn(&notifier, &enrollment_id).await;
    assert_eq!(posted(&notifier, &enrollment_id), 1);
    running.stop().await;
}
