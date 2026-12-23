//! The approval keys of the settings file at the gates (`spec/policy/approval.md`, the approval
//! settings; `spec/storage/settings-file.md`, safety values): what needs approval, a declined
//! version and a button added to an approved command, each read from the signed chain's
//! `setting_change` records and never from the file.
//!
//! - With no record, low-risk work asks for nothing and high-risk work always does.
//! - A stricter recorded value tightens the gate at once, at the top level, for a folder or for a
//!   client.
//! - A looser value applies only once it is recorded, which only the person's approval with
//!   presence does; a looser value recorded for a folder or a client never applies, and a
//!   command's looser value holds only for the admission generation it was approved against.
//! - A looser line in the file alone changes nothing; a stricter one applies on save.
//! - A chain that can't be verified runs nothing, whatever it recorded.
//!
//! A record appended through the store here stands for one the runtime appended: a stricter one
//! on a read, a looser one on the person's approval of its page, which `settings_safety` and the
//! end-to-end test below drive. The platform is `support::FakeUnapproved`, so these run on Linux;
//! every path is in the test's own temporary directory.

#![cfg(debug_assertions)]

use crate::settings_safety::helpers as settings;
use crate::support;
use crate::without_approval::helpers::*;

use std::sync::Arc;

use overcoil_protocol::decisions::SettingScope;
use overcoil_protocol::ops::ClientKind;
use overcoil_protocol::settings::catalogue;
use overcoil_store::chain::Lockdown;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, SettingChange};
use serde_json::{Value, json};
use support::{Client, FakeUnapproved, NOW_MS, Temp, variant};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const ALWAYS: &str = "approval.needed_when.always";
    pub const RISK_CONFIRM: &str = "approval.needed_when.risk_confirm";
    pub const ACCESS: &str = "approval.needed_when.access";
    pub const SECRET: &str = "approval.needed_when.secret";
    pub const BUTTON: &str = "approval.needed_when.button";
    pub const DECLINE: &str = "approval.decline_blocks_runs_without_approval";
    pub const BUTTON_ADD: &str = "approval.button_add_needs_approval";

    /// A world of its own for the gates.
    pub fn fresh() -> World {
        world()
    }

    /// Appends a `setting_change` for `key` at `scope` taking `value`, from its default, as the
    /// runtime records one; `generation` binds a command's looser value to an admission.
    pub fn record(
        store: &mut Store,
        key: &str,
        scope: SettingScope,
        value: Value,
        generation: Option<Option<u64>>,
    ) {
        let previous = catalogue()
            .key(key)
            .or_else(|| catalogue().earlier(key))
            .unwrap()
            .default
            .clone();
        store
            .append(
                Payload::SettingChange(SettingChange {
                    generation,
                    key: key.to_owned(),
                    page_id: None,
                    previous,
                    read: 1,
                    scope,
                    value,
                }),
                NOW_MS,
            )
            .unwrap();
    }

    pub fn global() -> SettingScope {
        SettingScope::Global
    }

    pub fn folder(name: &str) -> SettingScope {
        SettingScope::Folder {
            name: name.to_owned(),
        }
    }

    pub fn client(name: &str) -> SettingScope {
        SettingScope::Client {
            name: name.to_owned(),
        }
    }

    pub fn command(id: &str) -> SettingScope {
        SettingScope::Command {
            name: id.to_owned(),
        }
    }

    pub fn with_secret() -> String {
        base().replace(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
        )
    }

    pub fn on_raycast() -> String {
        base().replace("risk: low\n", "risk: low\nbuttons: [raycast]\n")
    }

    pub fn confirm_risk() -> String {
        base().replace("risk: low\n", "risk: confirm\n")
    }

    /// Whether the gates prepare `text` as a run without approval.
    pub fn runs_unapproved(world: &World, text: &str) -> bool {
        world
            .evaluate(text)
            .map(|prepared| prepared.without_approval)
            .unwrap_or(false)
    }

    /// Declines the current version of `text`, as a rejection note on its revision does.
    pub fn decline(world: &mut World, text: &str) {
        world.declined.insert((
            command_id(text),
            overcoil_format::full_file_revision(text.as_bytes()),
        ));
    }

    /// The admission generation the store holds for `text`'s command.
    pub fn generation(world: &World, text: &str) -> u64 {
        match world
            .store
            .current_admission(&command_id(text))
            .unwrap()
            .unwrap()
            .payload
        {
            Payload::Admission(admission) => admission.generation,
            other => panic!("not an admission: {other:?}"),
        }
    }

    /// `needs_approval` of the listed command named `name`.
    pub async fn needs(client: &mut Client, name: &str) -> Value {
        let listing = client
            .call("command.list", json!({}), None)
            .await
            .result
            .unwrap();
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("{name} is listed"))["needs_approval"]
            .clone()
    }
}

use helpers::*;

/// With no record, every key is at its default: low-risk work runs without approval whatever it
/// uses, high-risk work never does, and a decline still blocks.
#[test]
fn with_no_record_only_high_risk_work_needs_approval() {
    let mut world = fresh();
    for (what, text) in [
        ("nothing added", base()),
        ("the earlier word confirm", confirm_risk()),
        ("a secret", with_secret()),
        ("a button", on_raycast()),
    ] {
        assert!(runs_unapproved(&world, &text), "{what}");
        assert_eq!(world.needs(&text), Some(false), "{what}");
    }
    for word in ["high", "destructive"] {
        let high = base().replace("risk: low\n", &format!("risk: {word}\n"));
        assert_eq!(world.refusal(&high), never_approved(), "{word}");
        assert_eq!(world.needs(&high), Some(true), "{word}");
    }
    decline(&mut world, &base());
    assert_eq!(
        world.refusal(&base()),
        ("not_approved".to_owned(), json!("rejected"))
    );
}

/// `approval.needed_when.access` true, the person's one choice, makes low-risk work that uses a
/// saved secret, a profile or a protected location need approval, for everything or for one
/// folder, and leaves work that uses none of them alone.
#[test]
fn the_one_choice_brings_approval_back_for_access() {
    for scope in [global(), folder("fixtures"), client("local")] {
        let mut world = fresh();
        let documents = base().replace(
            "cwd: /tmp\n",
            "cwd: {workspace: home, path: Documents/reports}\n",
        );
        let profile = base().replace(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nprofiles:\n  - claude-code\n",
        );
        record(&mut world.store, ACCESS, scope.clone(), json!(true), None);
        for text in [with_secret(), profile, documents] {
            assert_eq!(world.refusal(&text), never_approved(), "{scope:?}: {text}");
        }
        assert!(runs_unapproved(&world, &base()), "{scope:?}");
        assert!(runs_unapproved(&world, &on_raycast()), "{scope:?}");
    }
}

/// `approval.needed_when.always` true makes every command need approval, at the top level, for a
/// folder or for the client that asks; an approved command still runs under its admission.
#[test]
fn every_command_needs_approval_once_the_chain_records_it() {
    let mut world = fresh();
    record(&mut world.store, ALWAYS, global(), json!(true), None);
    assert_eq!(world.refusal(&base()), never_approved());
    assert_eq!(world.needs(&base()), Some(true));
    assert_eq!(
        world.evaluate_step(&base()).unwrap_err().details["reason"],
        "never_approved",
        "a step of a flow without approval"
    );
    world.admit(&base());
    assert!(
        !world.evaluate(&base()).unwrap().without_approval,
        "its approval covers it"
    );

    let mut world = fresh();
    record(
        &mut world.store,
        ALWAYS,
        folder("elsewhere"),
        json!(true),
        None,
    );
    assert!(runs_unapproved(&world, &base()), "another folder's value");
    record(
        &mut world.store,
        ALWAYS,
        folder("fixtures"),
        json!(true),
        None,
    );
    assert_eq!(
        world.refusal(&base()),
        never_approved(),
        "its folder's value"
    );

    let mut world = fresh();
    record(&mut world.store, ALWAYS, client("local"), json!(true), None);
    assert_eq!(
        world.refusal(&base()),
        never_approved(),
        "the requesting client's value"
    );
    assert_eq!(
        world.needs(&base()),
        Some(false),
        "needs_approval reads the command for no client"
    );
}

/// `approval.needed_when.risk_confirm`, a key of an earlier release, recorded true still makes
/// `risk: confirm` need approval as `high` always does; `risk: low` is untouched.
#[test]
fn confirm_risk_needs_approval_once_the_chain_records_it() {
    let mut world = fresh();
    record(&mut world.store, RISK_CONFIRM, global(), json!(true), None);
    assert_eq!(world.refusal(&confirm_risk()), never_approved());
    assert_eq!(world.needs(&confirm_risk()), Some(true));
    assert!(runs_unapproved(&world, &base()));
}

/// With `approval.needed_when.secret` recorded true, false, once approved, lets a command that references a saved
/// secret run without approval with the secret slot it names; recorded for a folder or a client
/// only, the looser value never applies.
#[test]
fn a_looser_secret_rule_applies_only_at_the_top_level() {
    let mut world = fresh();
    record(&mut world.store, SECRET, global(), json!(true), None);
    record(
        &mut world.store,
        SECRET,
        folder("fixtures"),
        json!(false),
        None,
    );
    record(
        &mut world.store,
        SECRET,
        client("local"),
        json!(false),
        None,
    );
    assert_eq!(world.refusal(&with_secret()), never_approved());
    assert_eq!(world.needs(&with_secret()), Some(true));

    record(&mut world.store, SECRET, global(), json!(false), None);
    let prepared = world.evaluate(&with_secret()).unwrap();
    assert!(prepared.without_approval);
    assert_eq!(
        prepared.secret_slots,
        [("TOKEN".to_owned(), "token".to_owned())]
    );
    assert_eq!(world.needs(&with_secret()), Some(false));
    assert_eq!(
        world
            .evaluate_step(&with_secret())
            .map(|p| p.without_approval)
            .ok(),
        Some(true),
        "a step of a flow without approval"
    );

    // A folder's stricter value still tightens it again.
    record(
        &mut world.store,
        SECRET,
        folder("fixtures"),
        json!(true),
        None,
    );
    assert_eq!(world.refusal(&with_secret()), never_approved());
}

/// With `approval.needed_when.button` recorded true, false, once approved, lets a command on a button, in the export
/// manifest or requested from a button run without approval.
#[test]
fn a_looser_button_rule_lets_a_button_run_unapproved_commands() {
    let mut world = fresh();
    record(&mut world.store, BUTTON, global(), json!(true), None);
    record(
        &mut world.store,
        BUTTON,
        folder("fixtures"),
        json!(false),
        None,
    );
    assert_eq!(world.refusal(&on_raycast()), never_approved());

    record(&mut world.store, BUTTON, global(), json!(false), None);
    assert!(runs_unapproved(&world, &on_raycast()));
    assert_eq!(world.needs(&on_raycast()), Some(false));
    world.exported.insert(command_id(&base()));
    assert!(runs_unapproved(&world, &base()), "exported");
    enroll(&mut world.store, ClientKind::Raycast);
    assert!(
        runs_unapproved(&world, &on_raycast()),
        "requested by Raycast"
    );
}

/// `approval.decline_blocks_runs_without_approval` false, once approved, lets a declined version
/// run without approval; a command's looser value holds only while its admission generation is
/// the one it was approved against.
#[test]
fn a_decline_blocks_until_the_chain_records_otherwise() {
    let mut world = fresh();
    decline(&mut world, &base());
    let id = command_id(&base());
    record(
        &mut world.store,
        DECLINE,
        command(&id),
        json!(false),
        Some(Some(4)),
    );
    assert_eq!(
        world.refusal(&base()),
        ("not_approved".to_owned(), json!("rejected")),
        "bound to a generation the command doesn't have"
    );
    record(
        &mut world.store,
        DECLINE,
        command(&id),
        json!(false),
        Some(None),
    );
    assert!(runs_unapproved(&world, &base()), "bound to no admission");
    assert_eq!(world.needs(&base()), Some(false));

    let mut world = fresh();
    decline(&mut world, &base());
    record(&mut world.store, DECLINE, global(), json!(false), None);
    assert!(runs_unapproved(&world, &base()));
}

/// With `approval.needed_when.button` recorded true, `approval.button_add_needs_approval` false,
/// once approved, lets an approved command's file list
/// a button its admission doesn't record; a command's looser value bound to an earlier generation
/// doesn't hold.
#[test]
fn a_button_added_to_an_approved_command_needs_no_tap_once_the_chain_records_it() {
    let mut world = fresh();
    record(&mut world.store, BUTTON, global(), json!(true), None);
    world.admit(&base());
    let id = command_id(&base());
    assert_eq!(
        world.refusal(&on_raycast()),
        ("not_approved".to_owned(), json!("button_not_approved"))
    );
    let current = generation(&world, &base());
    record(
        &mut world.store,
        BUTTON_ADD,
        command(&id),
        json!(false),
        Some(Some(current + 1)),
    );
    assert_eq!(
        world.refusal(&on_raycast()),
        ("not_approved".to_owned(), json!("button_not_approved"))
    );
    record(
        &mut world.store,
        BUTTON_ADD,
        command(&id),
        json!(false),
        Some(Some(current)),
    );
    let prepared = world.evaluate(&on_raycast()).unwrap();
    assert!(!prepared.without_approval, "it runs under its admission");

    let mut world = fresh();
    world.admit(&base());
    record(&mut world.store, BUTTON_ADD, global(), json!(false), None);
    assert!(!world.evaluate(&on_raycast()).unwrap().without_approval);
}

/// A chain that can't be verified runs nothing, whatever looser value it recorded: the integrity
/// gate refuses first, and the store answers with no record, so every key reads its default.
#[test]
fn a_chain_that_cant_be_verified_runs_nothing() {
    let mut world = fresh();
    record(&mut world.store, SECRET, global(), json!(false), None);
    record(&mut world.store, DECLINE, global(), json!(false), None);
    assert!(runs_unapproved(&world, &with_secret()));
    let db = world.temp.support.join("store").join("overcoil.db");
    let changed = rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "UPDATE policy_records SET record_json = json_set(record_json, '$.payload.read', 2)
             WHERE kind = 'setting_change'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 2);
    world.store = world.temp.open_store();
    let lockdown: Option<Lockdown> = world.store.integrity().lockdown();
    assert!(lockdown.is_some(), "the edited record breaks the chain");
    assert_eq!(world.refusal(&with_secret()).0, "integrity_lockdown");
    assert_eq!(world.refusal(&base()).0, "integrity_lockdown");
    assert_eq!(world.needs(&with_secret()), Some(true));
}

/// The file asks and the chain decides, end to end: a looser line waits on a page and changes
/// nothing a command needs until the person approves it with presence; a stricter line applies
/// on save and refuses the runs it tightens.
#[tokio::test]
async fn a_line_takes_effect_at_the_gates_only_through_the_chain() {
    let temp = Temp::new();
    temp.write_command("base", &support::base_command());
    let secret_text = String::from_utf8(variant(
        "2c5e",
        "secret-command",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    ))
    .unwrap()
    .replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
    );
    temp.write_command("secret", secret_text.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let mut config = temp.config();
    config.unapproved =
        Some(FakeUnapproved::new() as Arc<dyn overcoil_runtime::unapproved::Platform>);
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let mut app = settings::connect_app(&running).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    settings::started(&temp, &mut app).await;
    assert_eq!(needs(&mut cli, "base-command").await, json!(false));
    assert_eq!(needs(&mut cli, "secret-command").await, json!(false));

    let pages = settings::save(
        &temp,
        &mut app,
        "approval:\n  needed_when:\n    secret: true\n",
    )
    .await;
    assert!(
        pages.is_empty(),
        "a stricter line applies on save: {pages:?}"
    );
    assert_eq!(needs(&mut cli, "secret-command").await, json!(true));
    let pages = settings::save(
        &temp,
        &mut app,
        "approval:\n  needed_when:\n    secret: false\n",
    )
    .await;
    assert_eq!(pages.len(), 1, "{pages:?}");
    assert_eq!(
        needs(&mut cli, "secret-command").await,
        json!(true),
        "a looser line alone changes nothing"
    );
    let approved = settings::approve(&mut app, &pages[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(needs(&mut cli, "secret-command").await, json!(false));

    let pages = settings::save(
        &temp,
        &mut app,
        "approval:\n  needed_when:\n    secret: false\n    always: true\n",
    )
    .await;
    assert!(
        pages.is_empty(),
        "a stricter line applies on save: {pages:?}"
    );
    assert_eq!(needs(&mut cli, "base-command").await, json!(true));
    let refused = cli
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "hi"}, "expected_schema_digest": null}),
            Some("after-always"),
        )
        .await;
    let error = refused.error.expect("refused");
    assert_eq!(
        (error.code.as_str(), error.details.get("reason")),
        ("not_approved", Some(&json!("never_approved")))
    );

    // Emptying the file undoes nothing.
    let pages = settings::save(&temp, &mut app, "").await;
    assert!(pages.is_empty());
    assert_eq!(needs(&mut cli, "base-command").await, json!(true));
    running.stop().await;
}

/// The settings upgrade over a real start (`spec/storage/settings-file.md`, eligibility upgrade):
/// a line the person wrote that equals an earlier default is on the chain, with nothing to
/// approve, before the first command is evaluated, so what it asks for still asks; with no such
/// line low-risk work asks for nothing.
#[tokio::test]
async fn a_stricter_line_the_person_wrote_holds_from_the_first_evaluation() {
    for (line, asks) in [
        ("approval:\n  needed_when:\n    secret: true\n", true),
        ("runs:\n  at_the_same_time: 2\n", false),
    ] {
        let temp = Temp::new();
        temp.write_command("base", with_secret().as_bytes());
        temp.write_settings(line);
        temp.register_root(&mut temp.open_store());
        let mut config = temp.config();
        config.unapproved =
            Some(FakeUnapproved::new() as Arc<dyn overcoil_runtime::unapproved::Platform>);
        let running = overcoil_runtime::serve::start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&temp.credential()).await;
        assert_eq!(
            needs(&mut client, "base-command").await,
            json!(asks),
            "{line}"
        );
        let mut app = settings::connect_app(&running).await;
        assert!(settings::pages(&mut app).await.is_empty(), "{line}");
        let recorded = settings::setting_changes(&temp);
        assert_eq!(recorded.len(), usize::from(asks), "{recorded:?}");
        running.stop().await;
        assert_eq!(std::fs::read_to_string(&temp.settings).unwrap(), line);
    }
}
