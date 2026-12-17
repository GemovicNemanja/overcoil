//! Opening a store against `spec/storage/fixtures/opening.json` and `spec/storage/refusals.json`.

use crate::support;

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

use overcoil_fixtures::{Manifest, check_cases, enum_matches, spec_json, variant_strings};
use overcoil_store::migrations::{Migration, Migrations, MigrationsError};
use overcoil_store::open::{OpenError, OpenOptions, Refusal, Store};
use overcoil_store::schema::STORE_SCHEMA_VERSION;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use support::{NOW_MS, OPTIONS, TempSupport};

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use super::*;

    /// A step beyond the shipped ones, for cases whose runtime is ahead of the store. A failing
    /// step creates the same table twice, so it errors after a statement has already run.
    pub fn trivial_step(version: u32, fails: bool) -> Migration {
        let create =
            format!("CREATE TABLE trivially_added_{version} (id INTEGER PRIMARY KEY) STRICT;");
        let sql = if fails {
            format!("{create} {create} PRAGMA user_version = {version};")
        } else {
            format!("{create} PRAGMA user_version = {version};")
        };
        Migration {
            version,
            sql: sql.into(),
        }
    }

    /// The shipped steps, then trivial ones up to `version`, the last of which fails when asked.
    pub fn migrations_to(version: u32, last_fails: bool) -> Migrations {
        let builtin = Migrations::builtin();
        let mut steps: Vec<Migration> = builtin
            .steps()
            .iter()
            .filter(|step| step.version <= version)
            .cloned()
            .collect();
        for extra in (builtin.version() + 1)..=version {
            steps.push(trivial_step(extra, last_fails && extra == version));
        }
        Migrations::new(steps).unwrap()
    }

    /// Builds the store a case describes, the way a runtime would have left it: in WAL mode, with a
    /// `schema_migrations` row per step, then edited as the case says.
    pub fn build_described_store(temp: &TempSupport, store: &Value) -> Result<(), String> {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(temp.store_dir())
            .map_err(|e| e.to_string())?;
        let symlink = store["symlink"].as_bool().ok_or("no symlink")?;
        let target = if symlink {
            temp.store_dir().join("real.db")
        } else {
            temp.db()
        };
        let apply_through =
            u32::try_from(store["apply_through"].as_u64().ok_or("no apply_through")?).unwrap();
        let conn = Connection::open(&target).map_err(|e| e.to_string())?;
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?;
        for step in migrations_to(apply_through, false).steps() {
            conn.execute_batch(&step.sql).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO schema_migrations (version, from_version, product_version, applied_at)
                 VALUES (?1, ?2, 'fixture', 0)",
                (step.version, step.version - 1),
            )
            .map_err(|e| e.to_string())?;
        }
        let application_id = store["application_id"]
            .as_i64()
            .ok_or("no application_id")?;
        let user_version = store["user_version"].as_i64().ok_or("no user_version")?;
        conn.execute_batch(&format!(
            "PRAGMA application_id = {application_id}; PRAGMA user_version = {user_version};"
        ))
        .map_err(|e| e.to_string())?;
        for table in store["drop_tables"].as_array().ok_or("no drop_tables")? {
            let table = table.as_str().ok_or("table is not a string")?;
            conn.execute_batch(&format!("DROP TABLE {table};"))
                .map_err(|e| e.to_string())?;
        }
        drop(conn);
        let mode = u32::from_str_radix(store["mode"].as_str().ok_or("no mode")?, 8)
            .map_err(|e| e.to_string())?;
        fs::set_permissions(&target, fs::Permissions::from_mode(mode))
            .map_err(|e| e.to_string())?;
        if symlink {
            std::os::unix::fs::symlink("real.db", temp.db()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Lays out the path a case starts from.
    pub fn build_store(temp: &TempSupport, input: &Value) -> Result<(), String> {
        let store = &input["store"];
        match store.as_str() {
            Some("absent") => Ok(()),
            Some("empty") | Some("bytes") => {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(temp.store_dir())
                    .map_err(|e| e.to_string())?;
                let content = if store == "bytes" {
                    input["content"].as_str().ok_or("no content")?
                } else {
                    ""
                };
                fs::write(temp.db(), content).map_err(|e| e.to_string())?;
                fs::set_permissions(temp.db(), fs::Permissions::from_mode(0o600))
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
            Some(other) => Err(format!("unknown store form {other}")),
            None => build_described_store(temp, store),
        }
    }

    /// The version of the database at a path, or none when nothing there is a database.
    pub fn user_version_at(path: &Path) -> Option<u32> {
        if !path.exists() {
            return None;
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        conn.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .ok()
    }

    pub fn open(temp: &TempSupport, migrations: &Migrations) -> Result<Store, OpenError> {
        Store::open(&temp.path, migrations, &OPTIONS, temp.keys())
    }
}

use helpers::*;

#[test]
fn refusals_match_the_registry() {
    let registry = spec_json("storage/refusals.json").unwrap();
    let reasons: Vec<Value> = registry["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|refusal| refusal["reason"].clone())
        .collect();
    enum_matches(
        &variant_strings(Refusal::ALL).unwrap(),
        &Value::Array(reasons),
    )
    .unwrap();
}

#[test]
fn every_opening_case_matches() {
    let manifest = Manifest::load("storage", "opening").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let temp = TempSupport::new(&case.name);
        build_store(&temp, input)?;
        let runtime = &input["runtime"];
        let schema_version = u32::try_from(
            runtime["schema_version"]
                .as_u64()
                .ok_or("no schema_version")?,
        )
        .map_err(|e| e.to_string())?;
        let migration_fails = runtime["migration_fails"]
            .as_bool()
            .ok_or("no migration_fails")?;
        let migrations = migrations_to(schema_version, migration_fails);
        let before = fs::read(temp.db()).ok();

        let result = open(&temp, &migrations);
        let (opened, reason) = match &result {
            Ok(_) => (true, None),
            Err(error) => match error.refusal() {
                Some(refusal) => (false, Some(refusal.as_str().to_owned())),
                None => return Err(format!("environment error: {error}")),
            },
        };
        drop(result);

        let after = fs::read(temp.db()).ok();
        let observed = serde_json::json!({
            "opened": opened,
            "reason": reason,
            "user_version_after": user_version_at(&temp.db()),
            "backup_made": !temp.backup_names().is_empty(),
            "unchanged": before == after,
        });
        if &observed == expected {
            Ok(())
        } else {
            Err(format!("expected {expected}, observed {observed}"))
        }
    })
    .unwrap();
}

#[test]
fn a_fresh_store_records_its_migration_and_reads_its_settings_back() {
    let temp = TempSupport::new("fresh");
    let store = open(&temp, &Migrations::builtin()).unwrap();
    assert_eq!(store.schema_version().unwrap(), STORE_SCHEMA_VERSION);
    store.check_settings().unwrap();
    drop(store);
    let raw = temp.raw();
    let rows: Vec<(u32, u32, String, i64)> = raw
        .prepare("SELECT version, from_version, product_version, applied_at FROM schema_migrations")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    // One row per step, each applied by the creation.
    let expected: Vec<(u32, u32, String, i64)> = (1..=STORE_SCHEMA_VERSION)
        .map(|version| (version, version - 1, "test".to_owned(), NOW_MS))
        .collect();
    assert_eq!(rows, expected);
    let application_id: i64 = raw
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        application_id,
        i64::from(overcoil_store::schema::APPLICATION_ID)
    );
    drop(raw);
    // A second open of the same store migrates nothing and changes nothing.
    let bytes = fs::read(temp.db()).unwrap();
    drop(open(&temp, &Migrations::builtin()).unwrap());
    assert_eq!(fs::read(temp.db()).unwrap(), bytes);
    assert!(temp.backup_names().is_empty());
}

#[test]
fn a_failed_creation_leaves_an_empty_database_that_is_treated_as_absent() {
    let temp = TempSupport::new("failed-creation");
    let failing = Migrations::new(vec![trivial_step(1, true)]).unwrap();
    let error = open(&temp, &failing).unwrap_err();
    assert!(
        matches!(
            error,
            OpenError::MigrationFailed {
                from: 0,
                step: 1,
                ..
            }
        ),
        "{error}"
    );
    // The rolled-back file is an empty database: no tables and version 0.
    let raw = temp.raw();
    let tables: i64 = raw
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0);
    drop(raw);
    assert_eq!(user_version_at(&temp.db()), Some(0));
    let store = open(&temp, &Migrations::builtin()).unwrap();
    assert_eq!(store.schema_version().unwrap(), STORE_SCHEMA_VERSION);
    assert!(temp.backup_names().is_empty());
}

#[test]
fn the_two_most_recent_backups_are_kept() {
    let temp = TempSupport::new("prune");
    drop(open(&temp, &Migrations::builtin()).unwrap());
    let shipped = STORE_SCHEMA_VERSION;
    for (version, now_ms) in [
        (shipped + 1, NOW_MS + 1),
        (shipped + 2, NOW_MS + 2),
        (shipped + 3, NOW_MS + 3),
    ] {
        let options = OpenOptions {
            product_version: "test",
            now_ms,
        };
        let store = Store::open(
            &temp.path,
            &migrations_to(version, false),
            &options,
            temp.keys(),
        )
        .unwrap();
        assert_eq!(store.schema_version().unwrap(), version);
    }
    assert_eq!(
        temp.backup_names(),
        vec![
            format!("overcoil-v{}-{}.db", shipped + 1, NOW_MS + 2),
            format!("overcoil-v{}-{}.db", shipped + 2, NOW_MS + 3),
        ]
    );
    for name in temp.backup_names() {
        let path = temp.backups().join(name);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(user_version_at(&path).is_some());
    }
    assert_eq!(
        fs::metadata(temp.db()).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_store_owned_by_the_runtime_at_a_wrong_mode_is_refused_not_repaired() {
    let temp = TempSupport::new("mode");
    drop(open(&temp, &Migrations::builtin()).unwrap());
    fs::set_permissions(temp.db(), fs::Permissions::from_mode(0o604)).unwrap();
    let error = open(&temp, &Migrations::builtin()).unwrap_err();
    assert_eq!(error.refusal(), Some(Refusal::Untrusted));
    assert_eq!(
        fs::metadata(temp.db()).unwrap().permissions().mode() & 0o777,
        0o604
    );
}

#[test]
fn a_newer_store_names_the_product_that_wrote_it() {
    let temp = TempSupport::new("newer");
    drop(open(&temp, &Migrations::builtin()).unwrap());
    let raw = temp.raw();
    let later = STORE_SCHEMA_VERSION + 1;
    raw.execute_batch(&format!(
        "PRAGMA user_version = {later};
         INSERT INTO schema_migrations VALUES ({later}, 1, 'later-overcoil', 0);",
    ))
    .unwrap();
    drop(raw);
    let error = open(&temp, &Migrations::builtin()).unwrap_err();
    match error {
        OpenError::VersionUnsupported {
            found,
            supported,
            written_by,
        } => {
            assert_eq!((found, supported), (later, STORE_SCHEMA_VERSION));
            assert_eq!(written_by.as_deref(), Some("later-overcoil"));
        }
        other => panic!("{other}"),
    }
}

#[test]
fn migration_sequences_are_contiguous_from_one() {
    assert_eq!(Migrations::new(vec![]).unwrap_err(), MigrationsError::Empty);
    assert_eq!(
        Migrations::new(vec![trivial_step(2, false)]).unwrap_err(),
        MigrationsError::VersionOutOfOrder {
            index: 0,
            version: 2
        }
    );
    let two = migrations_to(2, false);
    assert_eq!(two.version(), 2);
    assert_eq!(two.pending(0).len(), 2);
    assert_eq!(two.pending(1).len(), 1);
    assert!(two.pending(2).is_empty());
}
