//! What an update leaves the runtime to face (`spec/storage/migrations.md`,
//! `spec/protocol/transport.md` version negotiation): a store written by a newer Overcoil is
//! refused and nothing is served; a migration step that fails leaves the store at its version
//! beside its backup, serves nothing, and succeeds once the cause is gone; a backup restored the
//! way the specification describes opens, is migrated forward and approves nothing by itself;
//! a client that shares no protocol version with the runtime is told which side to update; and
//! the runtime's executable reports the product version an update tells releases apart by. The
//! keychain is the in-memory one `Temp` holds, and every store is a disposable one.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use overcoil_runtime::serve::{StartError, start};
use overcoil_runtime::support::Paths;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::{OpenOptions, Store};
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{Client, NOW_MS, Temp, base_command, exact_word, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The shipped steps through `version`, as a runtime at that version applies them.
    pub fn through(version: u32) -> Migrations {
        Migrations::new(
            Migrations::builtin()
                .steps()
                .iter()
                .filter(|step| step.version <= version)
                .cloned()
                .collect(),
        )
        .unwrap()
    }

    /// The store a runtime at `version` would have left, holding the registered root and the
    /// base command admitted.
    pub fn store_at(temp: &Temp, version: u32) {
        let bytes = temp.write_command("base", &base_command());
        let mut store = Store::open(
            &temp.support,
            &through(version),
            &OpenOptions {
                product_version: "previous",
                now_ms: NOW_MS,
            },
            temp.keys.clone(),
        )
        .unwrap();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &bytes,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
    }

    pub fn db(temp: &Temp) -> PathBuf {
        temp.support.join("store").join("overcoil.db")
    }

    pub fn user_version(path: &Path) -> u32 {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap()
    }

    pub fn backups(temp: &Temp) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(temp.support.join("store").join("backups"))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Neither endpoint was bound.
    pub fn serves_nothing(temp: &Temp) -> bool {
        let paths = Paths::under(&temp.support);
        !paths.protocol_socket.exists() && !paths.approval_socket.exists()
    }

    pub fn refused_for(outcome: &Result<overcoil_runtime::serve::Running, StartError>) -> String {
        match outcome {
            Err(StartError::Failed { reason, detail }) => format!("{}: {detail}", reason.as_str()),
            Err(other) => panic!("refused otherwise: {other:?}"),
            Ok(_) => panic!("the runtime started"),
        }
    }

    pub async fn status(running: &overcoil_runtime::serve::Running) -> Value {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        Value::Object(
            app.call("runtime.status", json!({}), None)
                .await
                .result
                .unwrap(),
        )
    }

    pub fn hello(versions: Value) -> Value {
        json!({
            "versions": versions,
            "client": {"kind": "cli", "name": null, "version": "0"},
            "caller": {"run_context": null}
        })
    }
}

use helpers::*;

#[tokio::test]
async fn a_store_written_by_a_newer_overcoil_is_refused_and_nothing_is_served() {
    let temp = Temp::new();
    store_at(&temp, Migrations::builtin().version());
    let newer = Migrations::builtin().version() + 1;
    {
        let conn = rusqlite::Connection::open(db(&temp)).unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO schema_migrations (version, from_version, product_version, applied_at)
                 VALUES ({newer}, {newer} - 1, '9.9.9', {NOW_MS});
             PRAGMA user_version = {newer};"
        ))
        .unwrap();
    }
    let before = fs::read(db(&temp)).unwrap();

    let outcome = start(temp.config()).await;
    let refused = refused_for(&outcome);
    assert!(
        refused.starts_with("store_version_unsupported: "),
        "{refused}"
    );
    assert!(refused.contains("Overcoil 9.9.9"), "{refused}");
    assert!(serves_nothing(&temp));
    assert_eq!(fs::read(db(&temp)).unwrap(), before, "nothing is written");
    assert!(backups(&temp).is_empty(), "no downgrade is attempted");
}

#[tokio::test]
async fn a_failed_migration_keeps_the_store_and_its_backup_and_serves_nothing() {
    let temp = Temp::new();
    let current = Migrations::builtin().version();
    store_at(&temp, current - 1);
    // A column the last step adds already exists, so the step fails inside the transaction.
    let obstacle = "ALTER TABLE schedules ADD COLUMN eligible_digest TEXT";
    rusqlite::Connection::open(db(&temp))
        .unwrap()
        .execute_batch(obstacle)
        .unwrap();

    let outcome = start(temp.config()).await;
    let refused = refused_for(&outcome);
    assert!(
        refused.starts_with(&format!(
            "store_migration_failed: migration step {current} from version {}",
            current - 1
        )),
        "{refused}"
    );
    assert!(serves_nothing(&temp));
    assert_eq!(
        user_version(&db(&temp)),
        current - 1,
        "the step rolled back"
    );
    let kept = backups(&temp);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].starts_with(&format!("overcoil-v{}-", current - 1)));
    assert_eq!(
        user_version(&temp.support.join("store").join("backups").join(&kept[0])),
        current - 1
    );

    // A second start fails the same way and takes another backup, keeping the first.
    assert!(refused_for(&start(temp.config()).await).starts_with("store_migration_failed"));
    assert_eq!(backups(&temp).len(), 2);

    // Once the cause is gone, the same store migrates and serves, with its approval in force.
    rusqlite::Connection::open(db(&temp))
        .unwrap()
        .execute_batch("ALTER TABLE schedules DROP COLUMN eligible_digest")
        .unwrap();
    let running = start_runtime(&temp).await;
    assert_eq!(user_version(&db(&temp)), current);
    let status = status(&running).await;
    assert_eq!(status["integrity"], "verified");
    running.stop().await;
    assert_eq!(backups(&temp).len(), 2, "the two most recent backups stay");
}

#[tokio::test]
async fn a_restored_backup_is_migrated_forward_and_approves_nothing_by_itself() {
    let temp = Temp::new();
    let current = Migrations::builtin().version();
    store_at(&temp, current - 1);
    let running = start_runtime(&temp).await;
    assert_eq!(status(&running).await["integrity"], "verified");
    running.stop().await;
    let kept = backups(&temp);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let backup = temp.support.join("store").join("backups").join(&kept[0]);
    assert_eq!(user_version(&backup), current - 1);

    // A decision after the backup moves the keychain head past what the backup holds.
    {
        let bytes = temp.write_command("base", &base_command());
        let mut store = temp.open_store();
        temp.admit(
            &mut store,
            "base.md",
            &bytes,
            Policy::AllowScoped,
            Some(exact_word("again")),
        );
    }

    // The restore, with the runtime stopped: the backup replaces the database, and its `-wal`
    // and `-shm` siblings go.
    let live = db(&temp);
    fs::copy(&backup, &live).unwrap();
    for sibling in ["overcoil.db-wal", "overcoil.db-shm"] {
        let _ = fs::remove_file(temp.support.join("store").join(sibling));
    }

    let running = start_runtime(&temp).await;
    assert_eq!(user_version(&live), current, "migrated forward again");
    let status = status(&running).await;
    assert_eq!(status["integrity"], "lockdown");
    assert_eq!(status["lockdown"]["cause"], "head_behind");
    running.stop().await;
    assert_eq!(backups(&temp).len(), 2);
}

#[tokio::test]
async fn a_client_sharing_no_version_is_told_which_side_to_update() {
    let temp = Temp::new();
    store_at(&temp, Migrations::builtin().version());
    let running = start_runtime(&temp).await;

    // A newer client that still speaks version 1 is served at version 1.
    let mut client = Client::connect(&running.protocol_socket()).await;
    let selected = client
        .call("session.hello", hello(json!([1, 2])), None)
        .await;
    assert!(selected.ok, "{:?}", selected.error);
    assert_eq!(selected.result.unwrap()["selected_version"], 1);

    // A client that speaks only a later version is told to update the runtime, on both
    // endpoints, and the connection closes.
    for socket in [running.protocol_socket(), running.approval_socket()] {
        let mut client = Client::connect(&socket).await;
        let refused = client.call("session.hello", hello(json!([2])), None).await;
        let error = refused.error.expect("a refusal");
        assert_eq!(error.code, "incompatible_runtime");
        assert_eq!(
            error.next_step.expect("a next step").action,
            "update_runtime"
        );
        assert_eq!(error.details["client_versions"], json!([2]));
        assert_eq!(error.details["runtime_versions"], json!([1]));
        assert_eq!(error.details["runtime_version"], "test");
        assert!(
            client.next_object().await.is_none(),
            "the connection closed"
        );
    }
    running.stop().await;
}

#[test]
fn the_executable_reports_the_workspace_version_and_serves_nothing_for_it() {
    // The version is the workspace's, never a placeholder, so two releases differ by it.
    assert_ne!(overcoil_runtime::PRODUCT_VERSION, "0.0.0");
    assert_eq!(overcoil_runtime::PRODUCT_VERSION, env!("CARGO_PKG_VERSION"));
    let output = Command::new(env!("CARGO_BIN_EXE_overcoil-runtime"))
        .arg("--version")
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("overcoil-runtime {}\n", overcoil_runtime::PRODUCT_VERSION)
    );
    assert!(output.stderr.is_empty(), "nothing else is said");

    // With anything beside it, the option is not an argument the runtime takes.
    let output = Command::new(env!("CARGO_BIN_EXE_overcoil-runtime"))
        .args(["--version", "--support", "/nowhere"])
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        overcoil_runtime::error::exit_code("usage_error")
    );
    assert!(output.stdout.is_empty());
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("unknown argument --version"), "{said}");
    assert!(said.contains("overcoil-runtime --version"), "{said}");
}
