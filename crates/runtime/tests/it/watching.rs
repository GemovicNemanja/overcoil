//! The catalogue reconciled from file-system events, over the real socket, with the watcher a
//! fake the test drives (`ARCHITECTURE.md` §8.1): an external file's arrival, edit and removal served
//! without a restart and recorded as external revisions, an event reading only below the
//! directory it names while lost events scan everything whole, a root that
//! goes away and comes back watched again, a managed write's own event leaving its revision's
//! origin alone, a registered root watched beside the others and a removed one no longer
//! watched, a file new in a registered root listed to the app as waiting for approval, each
//! change of Full Disk Access watching the roots again, and the watch dropped when
//! the runtime stops, and a change no event reported found by the next check of the roots. The
//! quarantined module drives the same path through FSEvents.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::sync::Arc;

use overcoil_protocol::ops::FullDiskAccess;
use overcoil_runtime::serve::start;
use overcoil_runtime::watching::Change;
use serde_json::json;
use support::{Client, FakeAccess, FakeWatcher, Temp, answering, base_command, variant};

/// Helpers that unwrap and panic, which clippy allows in a test module and not at the top level
/// of an integration test file.
#[cfg(test)]
mod helpers {
    use std::time::{Duration, Instant};

    use serde_json::{Map, Value, json};

    use super::support::Client;

    /// Calls `op` until its result satisfies `wanted` and returns that result. A reconciliation
    /// follows its burst's quiet period; the bound is one no healthy run reaches.
    pub async fn until(
        client: &mut Client,
        op: &str,
        params: Value,
        wanted: impl Fn(&Map<String, Value>) -> bool,
    ) -> Map<String, Value> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let response = client.call(op, params.clone(), None).await;
            let result = response.result.unwrap_or_default();
            if wanted(&result) {
                return result;
            }
            assert!(
                Instant::now() < deadline,
                "{op} never satisfied: {result:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The listed entries' paths and states, in listing order.
    pub fn listed(listing: &Map<String, Value>) -> Vec<(String, String)> {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["source"]["path"].as_str().unwrap().to_owned(),
                    item["catalogue_state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    pub fn state_of(listing: &Map<String, Value>, path: &str) -> Option<String> {
        listed(listing)
            .into_iter()
            .find(|(listed, _)| listed == path)
            .map(|(_, state)| state)
    }

    pub fn ok(response: overcoil_protocol::envelope::Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn list() -> Value {
        json!({})
    }
}

use helpers::{list, listed, ok, state_of, until};

#[tokio::test]
async fn external_changes_are_served_without_a_restart() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    assert_eq!(
        watcher.watched(),
        [vec![temp.root.clone()]],
        "the root is watched from the start"
    );
    assert_eq!(watcher.live(), 1);
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    // A file another program writes is listed once its directory's change is reported.
    temp.write_command("second", &variant("0002", "second", "[\"/usr/bin/true\"]"));
    watcher.report(vec![Change::At(temp.root.clone())]);
    let listing = until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "second.md").is_some()
    })
    .await;
    assert_eq!(state_of(&listing, "second.md").as_deref(), Some("valid"));

    // An edit is served at its new revision and recorded as an external one.
    let shown = ok(client
        .call("command.show", json!({"command": "base-command"}), None)
        .await);
    let before = shown["full_file_revision"].clone();
    let edited = String::from_utf8(base_command())
        .unwrap()
        .replace(
            "Prints one word.",
            "Prints one word, edited in another editor.",
        )
        .into_bytes();
    temp.write_command("base", &edited);
    watcher.report(vec![Change::At(temp.root.clone())]);
    let shown = until(
        &mut client,
        "command.show",
        json!({"command": "base-command"}),
        |shown| shown["full_file_revision"] != before,
    )
    .await;
    assert_eq!(
        shown["full_file_revision"],
        overcoil_format::full_file_revision(&edited)
    );
    let revisions = ok(client
        .call("command.revisions", json!({"command": shown["id"]}), None)
        .await);
    let current = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["full_file_revision"] == shown["full_file_revision"])
        .unwrap();
    assert_eq!(current["origin"], "external_edit");

    // A file below a directory the walk skips is never listed, not even by a full scan.
    fs::create_dir_all(temp.root.join("node_modules")).unwrap();
    fs::write(
        temp.root.join("node_modules").join("dep.md"),
        variant("0004", "dep", "[\"/usr/bin/true\"]"),
    )
    .unwrap();
    // Lost events are a full scan: a file in a new nested folder is found without its
    // directory being named.
    fs::create_dir_all(temp.root.join("deep").join("er")).unwrap();
    temp.write_command(
        "deep/er/third",
        &variant("0003", "third", "[\"/usr/bin/true\"]"),
    );
    watcher.report(vec![Change::Lost]);
    let listing = until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "deep/er/third.md").is_some()
    })
    .await;
    assert_eq!(state_of(&listing, "node_modules/dep.md"), None);

    // A removal leaves the entry visible as missing.
    fs::remove_file(temp.root.join("second.md")).unwrap();
    watcher.report(vec![Change::At(temp.root.clone())]);
    until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "second.md").as_deref() == Some("missing")
    })
    .await;

    assert_eq!(watcher.watched().len(), 1, "no change asked to watch again");
    running.stop().await;
    assert_eq!(watcher.live(), 0, "stopping drops the watch");
}

/// An event reads again only below the directory it names: an edit in another directory waits
/// for the event that names it, and lost events read every root whole.
#[tokio::test]
async fn an_event_reads_only_below_what_it_names_and_lost_events_read_everything() {
    let temp = Temp::new();
    fs::create_dir_all(temp.root.join("a")).unwrap();
    fs::create_dir_all(temp.root.join("b")).unwrap();
    let first = temp.write_command("a/first", &variant("0002", "first", "[\"/usr/bin/true\"]"));
    let second = temp.write_command(
        "b/second",
        &variant("0003", "second", "[\"/usr/bin/true\"]"),
    );
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    let edit = |bytes: &[u8]| {
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .replace("Prints one word.", "Prints one word, edited elsewhere.")
            .into_bytes()
    };
    let first_edited = temp.write_command("a/first", &edit(&first));
    let second_edited = temp.write_command("b/second", &edit(&second));
    let revision_of = |bytes: &[u8]| json!(overcoil_format::full_file_revision(bytes));
    watcher.report(vec![Change::At(temp.root.join("b"))]);
    until(
        &mut client,
        "command.show",
        json!({"command": "second"}),
        |shown| shown["full_file_revision"] == revision_of(&second_edited),
    )
    .await;
    let shown = ok(client
        .call("command.show", json!({"command": "first"}), None)
        .await);
    assert_eq!(
        shown["full_file_revision"],
        revision_of(&first),
        "a/ was not named, so it was not read"
    );

    watcher.report(vec![Change::Lost]);
    until(
        &mut client,
        "command.show",
        json!({"command": "first"}),
        |shown| shown["full_file_revision"] == revision_of(&first_edited),
    )
    .await;
    running.stop().await;
}

#[tokio::test]
async fn a_root_that_goes_away_and_comes_back_is_watched_again() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    let aside = temp.root.with_file_name("aside");
    fs::rename(&temp.root, &aside).unwrap();
    watcher.report(vec![Change::Moved]);
    let roots = until(&mut client, "root.list", list(), |roots| {
        roots["items"][0]["state"] == "unavailable"
    })
    .await;
    assert_eq!(roots["items"][0]["path"], json!(temp.root));
    let listing = ok(client.call("command.list", list(), None).await);
    assert_eq!(
        listed(&listing),
        [("base.md".to_owned(), "unavailable".to_owned())]
    );
    assert_eq!(watcher.watched().len(), 2, "watched again");
    assert_eq!(watcher.live(), 1, "the earlier watch is dropped");

    fs::rename(&aside, &temp.root).unwrap();
    watcher.report(vec![Change::Moved]);
    until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "base.md").as_deref() == Some("valid")
    })
    .await;
    assert_eq!(watcher.watched().len(), 3);
    assert_eq!(watcher.watched()[2], std::slice::from_ref(&temp.root));
    assert_eq!(watcher.live(), 1);
    running.stop().await;
}

#[tokio::test]
async fn a_managed_write_keeps_its_origin_when_its_own_change_is_reported() {
    let temp = Temp::new();
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    let credential = temp.credential();
    assert!(client.authenticate(&credential).await.ok);

    let content = String::from_utf8(base_command())
        .unwrap()
        .replace("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "");
    let created = ok(client
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "written.md", "content": content}),
            Some("w-1"),
        )
        .await);
    let id = created["command"]["id"].clone();

    // The write's own change arrives with another program's.
    temp.write_command("marker", &variant("0005", "marker", "[\"/usr/bin/true\"]"));
    watcher.report(vec![
        Change::At(temp.root.clone()),
        Change::At(temp.root.join("written.md")),
    ]);
    until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "marker.md").is_some()
    })
    .await;
    let revisions = ok(client
        .call("command.revisions", json!({"command": id}), None)
        .await);
    let items = revisions["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["origin"], "managed_write");
    assert_eq!(items[0]["principal_id"], json!(credential.principal_id));
    running.stop().await;
}

#[tokio::test]
async fn a_registered_root_is_watched_beside_the_others() {
    let temp = Temp::new();
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);

    let folder = temp.root.with_file_name("more");
    let root = json!({"name": "more", "path": folder, "create": true});
    let issued = ok(app
        .call("decision.challenge", json!({"register_root": root}), None)
        .await);
    let registered = app
        .call(
            "decision.register_root",
            json!({"root_id": issued["payload"]["root_id"], "decision": root, "example": false,
                "presence": answering(&issued["challenge"])}),
            None,
        )
        .await;
    assert!(registered.ok, "{:?}", registered.error);
    let latest = watcher.watched().last().cloned().unwrap();
    assert_eq!(latest.len(), 2);
    assert!(latest.contains(&temp.root));
    assert!(latest.contains(&fs::canonicalize(&folder).unwrap()));
    assert_eq!(watcher.live(), 1);

    fs::write(
        folder.join("added.md"),
        variant("0006", "added", "[\"/usr/bin/true\"]"),
    )
    .unwrap();
    watcher.report(vec![Change::At(fs::canonicalize(&folder).unwrap())]);
    let listing = until(&mut app, "command.list", list(), |listing| {
        state_of(listing, "added.md").is_some()
    })
    .await;
    assert_eq!(state_of(&listing, "added.md").as_deref(), Some("valid"));
    // The app's own listing names the new file as waiting for the person's approval, which is
    // all the app reads to put it in Needs you: nothing announces it.
    let added = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["source"]["path"] == "added.md")
        .unwrap()
        .clone();
    assert_eq!(added["review_state"], "proposed");
    assert_eq!(added["needs_approval"], true);
    let revisions = ok(app
        .call("command.revisions", json!({"command": added["id"]}), None)
        .await);
    assert_eq!(revisions["items"][0]["origin"], "external_edit");

    // A removed root is no longer watched, and with none left nothing is.
    let roots = ok(app.call("root.list", list(), None).await);
    let id_of = |name: &str| {
        roots["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|root| root["name"] == name)
            .unwrap()["root_id"]
            .clone()
    };
    let started = watcher.watched().len();
    ok(app
        .call(
            "decision.remove_root",
            json!({"root_id": id_of("fixtures")}),
            None,
        )
        .await);
    assert_eq!(watcher.watched().len(), started + 1);
    assert_eq!(
        watcher.watched().last().unwrap(),
        &[fs::canonicalize(&folder).unwrap()]
    );
    assert_eq!(watcher.live(), 1);
    ok(app
        .call(
            "decision.remove_root",
            json!({"root_id": id_of("more")}),
            None,
        )
        .await);
    assert_eq!(watcher.watched().len(), started + 1, "no watch of nothing");
    assert_eq!(watcher.live(), 0, "the last watch is dropped");
    running.stop().await;
}

/// A change of Full Disk Access watches the roots again under the new grant. Which roots a
/// grant lets the runtime watch is `watched_paths`'s, unit-tested against a home folder of the
/// test's own: the runtime's home is the login user's, and no test registers a root there.
#[tokio::test]
async fn each_change_of_full_disk_access_watches_the_roots_again() {
    let temp = Temp::new();
    let watcher = FakeWatcher::new();
    let access = FakeAccess::answering(FullDiskAccess::Missing);
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    config.access = Arc::clone(&access) as _;
    let running = start(config).await.unwrap();
    assert_eq!(watcher.watched().len(), 1);

    access.switch(FullDiskAccess::Granted, true);
    watcher.until_watched(2).await;
    access.switch(FullDiskAccess::Missing, true);
    watcher.until_watched(3).await;
    assert_eq!(watcher.watched(), vec![vec![temp.root.clone()]; 3]);
    assert_eq!(watcher.live(), 1, "each earlier watch is dropped");

    // A check that finds the grant unchanged watches nothing again.
    access.switch(FullDiskAccess::Missing, true);
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);
    ok(client.call("command.list", list(), None).await);
    assert_eq!(watcher.watched().len(), 3);
    running.stop().await;
    assert_eq!(watcher.live(), 0);
}

/// A change no event reports, as when macOS loses one, is found by the next check of the roots:
/// an addition listed, an edit served at its new revision and recorded as external, and a
/// removal left missing, each after one check and none before it.
#[tokio::test]
async fn the_next_check_finds_what_no_event_reported() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    fs::create_dir_all(temp.root.join("nested")).unwrap();
    temp.write_command(
        "nested/added",
        &variant("0002", "added", "[\"/usr/bin/true\"]"),
    );
    let listing = ok(client.call("command.list", list(), None).await);
    assert_eq!(
        state_of(&listing, "nested/added.md"),
        None,
        "no event, no check"
    );
    watcher.check();
    let listing = until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "nested/added.md").is_some()
    })
    .await;
    assert_eq!(
        state_of(&listing, "nested/added.md").as_deref(),
        Some("valid")
    );

    let edited = String::from_utf8(base_command())
        .unwrap()
        .replace("Prints one word.", "Prints one word, edited unseen.")
        .into_bytes();
    temp.write_command("base", &edited);
    let revision = json!(overcoil_format::full_file_revision(&edited));
    let shown = ok(client
        .call("command.show", json!({"command": "base-command"}), None)
        .await);
    assert_ne!(shown["full_file_revision"], revision);
    watcher.check();
    let shown = until(
        &mut client,
        "command.show",
        json!({"command": "base-command"}),
        |shown| shown["full_file_revision"] == revision,
    )
    .await;
    let revisions = ok(client
        .call("command.revisions", json!({"command": shown["id"]}), None)
        .await);
    let current = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["full_file_revision"] == revision)
        .unwrap();
    assert_eq!(current["origin"], "external_edit");

    fs::remove_file(temp.root.join("nested/added.md")).unwrap();
    watcher.check();
    until(&mut client, "command.list", list(), |listing| {
        state_of(listing, "nested/added.md").as_deref() == Some("missing")
    })
    .await;
    assert_eq!(
        watcher.watched().len(),
        1,
        "a check that finds a file watches nothing again"
    );
    running.stop().await;
}

/// The same path through FSEvents: no change is reported by hand. Quarantined: under heavy
/// file-system load elsewhere on the Mac, FSEvents loses changes without flagging the loss, so
/// the runtime is never told the file arrived. Outside a `macos` module, neither
/// `make test-macos` nor CI runs it; run it alone with
/// `cargo test -p overcoil-runtime --test runtime -- --ignored quarantined::`.
#[cfg(target_os = "macos")]
mod quarantined {
    use super::*;

    #[tokio::test]
    #[ignore = "quarantined: FSEvents loses changes under heavy file-system load"]
    async fn an_external_file_is_served_through_fsevents_without_a_restart() {
        let temp = Temp::new();
        let mut config = temp.config();
        config.watcher = overcoil_runtime::platform::root_watcher();
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        let listing = ok(client.call("command.list", list(), None).await);
        assert_eq!(listed(&listing), []);

        temp.write_command("arrived", &base_command());
        let listing = until(&mut client, "command.list", list(), |listing| {
            state_of(listing, "arrived.md").is_some()
        })
        .await;
        assert_eq!(state_of(&listing, "arrived.md").as_deref(), Some("valid"));
        fs::remove_file(temp.root.join("arrived.md")).unwrap();
        until(&mut client, "command.list", list(), |listing| {
            state_of(listing, "arrived.md").as_deref() == Some("missing")
        })
        .await;
        running.stop().await;
    }
}
