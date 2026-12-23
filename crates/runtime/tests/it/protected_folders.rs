//! The folders the safety setting `protected_locations.extra` adds to the protected locations
//! (`spec/environment/baseline.md`, Protected locations; `spec/storage/settings-file.md`, safety
//! values): each is placed like a registry location by every check that prepares a run, from the
//! value the signed chain holds and never from the file.
//!
//! - With no record, placing is what it was before the key existed.
//! - A recorded folder makes a command whose file names it need approval, refuses a run without
//!   approval whose invocation names it, a step of a flow without approval among them, and
//!   refuses an approved run naming it at once without Full Disk Access.
//! - Adding a folder in the file applies on save; removing one waits for the person's Touch ID,
//!   and the file's line alone changes nothing until then. `run.preview` names the folder.
//! - A chain that can't be verified runs nothing, and leaves every location unknown rather than
//!   the registry's alone.
//!
//! A record appended through the store here stands for one the runtime appended on a read. The
//! platform is `support::FakeUnapproved`, so these run on Linux; the home folder and every folder
//! added are in the test's own temporary directory.

#![cfg(debug_assertions)]

use crate::approval_settings::helpers::{global, needs, record};
use crate::settings_safety::helpers as settings;
use crate::support;
use crate::without_approval::helpers::*;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use overcoil_engine::bind::{Bound, BoundInput, Value as InputValue};
use overcoil_engine::locations::{self, Protection, RegistryError};
use overcoil_protocol::ops::FullDiskAccess;
use overcoil_runtime::access::{PROTECTED_EXTRA, protection};
use overcoil_runtime::gates;
use overcoil_store::chain::Lockdown;
use serde_json::{Value, json};
use support::{Client, FakeUnapproved, Temp};

const CLIENTS: &str = "~/work/clients";

/// The base command working in `~/work/clients`.
#[cfg(test)]
fn in_clients() -> String {
    base().replace(
        "cwd: /tmp\n",
        "cwd: {workspace: home, path: work/clients}\n",
    )
}

/// The base command whose `word` is a `path` parameter a run binds.
#[cfg(test)]
fn taking_a_path() -> String {
    base().replace(
        "params:\n  - name: word\n    type: text\n    default: hello\n",
        "params:\n  - name: word\n    type: path\n    must_exist: true\n",
    )
}

#[cfg(test)]
fn bound_path(path: &Path) -> Bound {
    let mut bound = Bound::new();
    bound.insert(
        "word".to_owned(),
        BoundInput {
            value: InputValue::Text(path.to_string_lossy().into_owned()),
            sensitive: false,
            defaulted: false,
        },
    );
    bound
}

/// A world whose home folder holds `work/clients` and `tools/tool`.
#[cfg(test)]
fn clients_world() -> World {
    with_clients(world())
}

#[cfg(test)]
fn with_clients(world: World) -> World {
    fs::create_dir_all(world.home.join("work/clients/acme")).unwrap();
    executable(&world.home.join("tools/tool"), "#!/bin/sh\n");
    world
}

#[cfg(test)]
fn add_clients(world: &mut World) {
    record(
        &mut world.store,
        PROTECTED_EXTRA,
        global(),
        json!([CLIENTS, "~/tools"]),
        None,
    );
}

#[cfg(test)]
fn details(error: &overcoil_protocol::envelope::ProtocolError) -> (String, Value) {
    (error.code.clone(), Value::Object(error.details.clone()))
}

/// With no record the value in force is the default, no folder, and every check places a path
/// as the registry alone does: a command working in an unlisted folder needs no approval and runs
/// without it, without the grant too, and a registry location needs approval once asked for.
#[test]
fn with_no_record_placement_is_as_it_was() {
    let mut world = with_clients(asking());
    let records = world.store.records().unwrap();
    assert_eq!(
        world.protection(&records),
        Protection::builtin(&world.home),
        "the default adds no folder"
    );
    assert_eq!(world.needs(&in_clients()), Some(false));
    assert!(world.evaluate(&in_clients()).unwrap().without_approval);
    assert!(
        world
            .evaluate(&running(&world.home.join("tools/tool")))
            .unwrap()
            .without_approval
    );
    let inside = world.home.join("work/clients/acme");
    assert!(
        world
            .evaluate_with(&taking_a_path(), &bound_path(&inside), true, None)
            .unwrap()
            .without_approval
    );
    let documents = working_in_documents(&world);
    assert_eq!(world.needs(&documents), Some(true));
    world.admit(&in_clients());
    assert_eq!(world.evaluate(&in_clients()).unwrap().protected, None);
}

#[cfg(test)]
fn working_in_documents(world: &World) -> String {
    base().replace(
        "cwd: /tmp\n",
        &format!("cwd: {}\n", world.home.join("Documents/reports").display()),
    )
}

/// Once the person asked for approval back, a folder the chain adds makes a command whose file works in it, or names a program in it,
/// need approval from its file: `needs_approval` says so, and a run is refused with the reason
/// its admission state gives, naming the folder as written and what names it.
#[test]
fn a_file_that_names_an_added_folder_needs_approval() {
    let mut world = with_clients(asking());
    add_clients(&mut world);
    for (what, text, named) in [
        (
            "its cwd",
            in_clients(),
            json!({"location": CLIENTS, "named_by": "working_directory"}),
        ),
        (
            "its program",
            running(&world.home.join("tools/tool")),
            json!({"location": "~/tools", "named_by": "executable"}),
        ),
    ] {
        assert_eq!(world.needs(&text), Some(true), "{what}");
        let refused = world.evaluate(&text).unwrap_err();
        let mut expected = named.clone();
        expected["reason"] = json!("never_approved");
        assert_eq!(
            details(&refused),
            ("not_approved".to_owned(), expected),
            "{what}"
        );
        assert_eq!(
            world.evaluate_step(&text).unwrap_err().code,
            "not_approved",
            "{what}: a step of a flow without approval"
        );
    }
    // A sibling whose name only begins with the folder's is outside it.
    fs::create_dir_all(world.home.join("work/clients2")).unwrap();
    let sibling = base().replace(
        "cwd: /tmp\n",
        "cwd: {workspace: home, path: work/clients2}\n",
    );
    assert_eq!(world.needs(&sibling), Some(false));
}

/// A path a run binds in an added folder refuses the run of a command that needs no approval
/// with `protected_location`, whatever the grant, and the input is never looked at inside it.
#[test]
fn a_run_that_binds_a_path_in_an_added_folder_is_refused() {
    for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
        let mut world = clients_world();
        world.grant = grant;
        add_clients(&mut world);
        assert_eq!(world.needs(&taking_a_path()), Some(false), "{grant:?}");
        let refused = world
            .evaluate_with(
                &taking_a_path(),
                &bound_path(&world.home.join("work/CLIENTS/nothing-here")),
                true,
                None,
            )
            .unwrap_err();
        assert_eq!(
            details(&refused),
            (
                "not_approved".to_owned(),
                json!({"reason": "protected_location", "location": CLIENTS, "named_by": "input", "input": "word"})
            ),
            "{grant:?}"
        );
    }
}

/// An approved run naming an added folder runs under the grant, and without it fails at once
/// with `full_disk_access_missing` at the boundary check, naming the folder.
#[test]
fn an_approved_run_naming_an_added_folder_needs_the_grant() {
    for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
        let mut world = clients_world();
        world.grant = grant;
        add_clients(&mut world);
        world.admit(&in_clients());
        let prepared = world.evaluate(&in_clients()).unwrap();
        assert!(!prepared.without_approval);
        match grant {
            FullDiskAccess::Granted => assert_eq!(gates::full_disk_access(&prepared), Ok(())),
            _ => {
                let refused = gates::full_disk_access(&prepared).unwrap_err();
                assert_eq!(
                    details(&refused),
                    (
                        "full_disk_access_missing".to_owned(),
                        json!({"location": CLIENTS, "named_by": "working_directory"})
                    )
                );
                assert!(refused.message.contains(CLIENTS));
            }
        }
    }
}

/// A chain that can't be verified runs nothing, whatever it recorded, and its protected locations
/// are unknown, not the registry's alone: every command reads as needing approval.
#[test]
fn a_chain_that_cant_be_verified_leaves_every_location_unknown() {
    let mut world = clients_world();
    add_clients(&mut world);
    let db = world.temp.support.join("store").join("overcoil.db");
    let changed = rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "UPDATE policy_records SET record_json = json_set(record_json, '$.payload.read', 2)
             WHERE kind = 'setting_change'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    world.store = world.temp.open_store();
    let lockdown: Option<Lockdown> = world.store.integrity().lockdown();
    assert!(lockdown.is_some(), "the edited record breaks the chain");
    let records = world.store.records().unwrap();
    let unknown = protection(&records, world.store.integrity(), &world.home);
    assert!(matches!(
        locations::place(&world.home.join("elsewhere"), &unknown),
        Err(RegistryError::AddedUnknown(_))
    ));
    assert_eq!(
        world.evaluate(&in_clients()).unwrap_err().code,
        "integrity_lockdown"
    );
    assert_eq!(
        world.evaluate(&base()).unwrap_err().code,
        "integrity_lockdown"
    );
    assert_eq!(world.needs(&in_clients()), Some(true));
    assert_eq!(
        world.needs(&base()),
        Some(true),
        "nothing counts as outside"
    );
}

/// The file asks and the chain decides, end to end: adding a folder applies on save, and the
/// command working in it needs approval, is refused, and its preview names the folder; removing
/// it waits on a page and changes nothing until the person approves it with presence; an entry
/// that isn't an absolute path proposes nothing.
#[tokio::test]
async fn adding_a_folder_applies_on_save_and_removing_one_waits_for_touch_id() {
    let temp = Temp::new();
    let person = temp.person();
    fs::create_dir_all(person.home.join("work/clients")).unwrap();
    temp.write_command("base", in_clients().as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        ask_for_access(&mut store);
    }
    let mut config = temp.config();
    config.unapproved =
        Some(FakeUnapproved::new() as Arc<dyn overcoil_runtime::unapproved::Platform>);
    config.login_user = Some(person);
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let mut app = settings::connect_app(&running).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    settings::started(&temp, &mut app).await;
    assert_eq!(needs(&mut cli, "base-command").await, json!(false));

    let pages = settings::save(
        &temp,
        &mut app,
        "protected_locations:\n  extra: [work/clients]\n",
    )
    .await;
    assert!(pages.is_empty(), "a relative entry proposes nothing");
    assert_eq!(needs(&mut cli, "base-command").await, json!(false));

    let pages = settings::save(
        &temp,
        &mut app,
        "protected_locations:\n  extra: [\"~/work/clients\"]\n",
    )
    .await;
    assert!(pages.is_empty(), "adding applies on save: {pages:?}");
    assert_eq!(needs(&mut cli, "base-command").await, json!(true));
    let refused = cli
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "hi"}, "expected_schema_digest": null}),
            Some("after-adding"),
        )
        .await
        .error
        .expect("refused");
    assert_eq!(
        (refused.code.as_str(), refused.details.get("location")),
        ("not_approved", Some(&json!(CLIENTS)))
    );
    // The test runtime can't check Full Disk Access, so the preview reads nothing inside it.
    let preview = cli
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {"word": "hi"}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let unresolved = preview["unresolved"].as_array().unwrap();
    assert_eq!(unresolved[0]["fact"], "cwd", "{unresolved:?}");
    assert!(
        unresolved[0]["reason"].as_str().unwrap().contains(CLIENTS),
        "{unresolved:?}"
    );

    let pages = settings::save(&temp, &mut app, "protected_locations:\n  extra: []\n").await;
    assert_eq!(pages.len(), 1, "removing waits: {pages:?}");
    assert_eq!(
        needs(&mut cli, "base-command").await,
        json!(true),
        "the line alone changes nothing"
    );
    let approved = settings::approve(&mut app, &pages[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(needs(&mut cli, "base-command").await, json!(false));
    running.stop().await;
}
