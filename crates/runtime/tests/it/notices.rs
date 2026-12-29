//! The helper's notices over a served runtime (`spec/design/core-screens.md`, Notifications),
//! with a fake notifier behind the platform interface: `runtime.status` reports the settings,
//! read again unless the status asks for them as last read, and missing Full Disk Access is notified once and again only
//! after a grant cleared it. No notification is posted and no permission is asked; a real post
//! is the owner's release walk.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use overcoil_protocol::ops::FullDiskAccess;
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::start;
use serde_json::json;
use support::{Client, FakeAccess, FakeNotifier, Temp};

#[cfg(test)]
async fn status(client: &mut Client) -> serde_json::Value {
    let response = client.call("runtime.status", json!({}), None).await;
    assert!(response.ok, "{:?}", response.error);
    response.result.unwrap()["notifications"].clone()
}

#[tokio::test]
async fn the_status_reports_the_settings_read_again_for_each_status() {
    let temp = Temp::new();
    let notifier = FakeNotifier::with(NotificationState::NotAsked);
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);
    assert_eq!(status(&mut client).await, "not_asked");
    *notifier.state.lock().unwrap() = Some(NotificationState::Off);
    assert_eq!(status(&mut client).await, "off");
    *notifier.state.lock().unwrap() = Some(NotificationState::Authorized);
    assert_eq!(status(&mut client).await, "authorized");
    // Settings that can't be read in time keep the last state.
    *notifier.state.lock().unwrap() = None;
    assert_eq!(status(&mut client).await, "authorized");
    assert!(notifier.reads.load(Ordering::SeqCst) >= 4);
    running.stop().await;

    // The platform's silent notifier is no helper, and says so.
    let temp = Temp::new();
    let running = start(temp.config()).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);
    assert_eq!(status(&mut client).await, "unavailable");
    running.stop().await;
}

#[tokio::test]
async fn a_status_that_asks_for_the_last_read_reads_nothing() {
    let temp = Temp::new();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);
    let status_with = async |client: &mut Client, params: serde_json::Value| {
        let response = client.call("runtime.status", params, None).await;
        assert!(response.ok, "{:?}", response.error);
        let result = response.result.unwrap();
        (
            result["notifications"].clone(),
            result["attention_items"].clone(),
        )
    };
    let reads = || notifier.reads.load(Ordering::SeqCst);
    let last_read = json!({"notifications": "last_read"});

    // The start read them; asking for the last read reads nothing more.
    let started = reads();
    assert!(started >= 1);
    assert_eq!(
        status_with(&mut client, last_read.clone()).await,
        (json!("authorized"), json!(0))
    );
    // Turned off in System Settings: a status that reads nothing still reports the last read,
    // and its attention count follows what it reports.
    *notifier.state.lock().unwrap() = Some(NotificationState::Off);
    assert_eq!(
        status_with(&mut client, last_read.clone()).await,
        (json!("authorized"), json!(0))
    );
    assert_eq!(reads(), started);
    // A status that reads, by default or by name, sees the change, and the last read is it.
    assert_eq!(
        status_with(&mut client, json!({"notifications": "read"})).await,
        (json!("off"), json!(1))
    );
    assert_eq!(reads(), started + 1);
    assert_eq!(
        status_with(&mut client, last_read.clone()).await,
        (json!("off"), json!(1))
    );
    assert_eq!(reads(), started + 1);

    // Anything else is refused at the member.
    for params in [json!({"notifications": "never"}), json!({"again": true})] {
        let refused = client.call("runtime.status", params.clone(), None).await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "invalid_params", "{params}");
    }
    assert_eq!(reads(), started + 1);
    running.stop().await;
}

#[tokio::test]
async fn missing_full_disk_access_is_notified_once_until_a_grant_clears_and_withdraws_it() {
    let temp = Temp::new();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let access = FakeAccess::answering(FullDiskAccess::Missing);
    let mut config = temp.config();
    config.notifier = notifier.clone();
    config.access = Arc::clone(&access) as _;
    let running = start(config).await.unwrap();
    assert_eq!(notifier.items(), ["full-disk-access"], "the startup check");

    // Checked again, still missing: nothing more.
    access.switch(FullDiskAccess::Missing, true);
    assert_eq!(notifier.items(), ["full-disk-access"]);
    assert!(
        notifier.withdrawn().is_empty(),
        "it still waits for the grant"
    );
    // Granted: the notice asking for it is taken back. Revoked again: notified again.
    access.switch(FullDiskAccess::Granted, true);
    assert_eq!(notifier.withdrawn(), ["full-disk-access"]);
    access.switch(FullDiskAccess::Missing, true);
    assert_eq!(notifier.items(), ["full-disk-access", "full-disk-access"]);
    let notice = notifier.posted.lock().unwrap()[0].clone();
    assert_eq!(notice.title, "Full Disk Access is off");
    running.stop().await;

    // A runtime that can't check says nothing about it.
    let temp = Temp::new();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let mut config = temp.config();
    config.notifier = notifier.clone();
    let running = start(config).await.unwrap();
    assert!(notifier.items().is_empty());
    running.stop().await;
}
