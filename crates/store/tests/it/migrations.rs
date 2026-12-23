//! The shipped migration steps against stores built by the steps before them and holding
//! representative rows (`spec/storage/migrations.md`): a step keeps every value, and changes
//! exactly what it states. Each test migrates to its own step only, so a later step doesn't make
//! it back up again.

use crate::support;

use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use rusqlite::Connection;
use support::{NOW_MS, OPTIONS, TempSupport};

const ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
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

    /// A connection that enforces foreign keys, as the runtime's writer does.
    pub fn writer(temp: &TempSupport) -> Connection {
        let conn = temp.raw();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn
    }

    /// Every row of a table as text, in primary key order, so two reads compare value for
    /// value.
    pub fn rows(conn: &Connection, table: &str) -> Vec<String> {
        let mut statement = conn
            .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
            .unwrap();
        let count = statement.column_count();
        statement
            .query_map([], |row| {
                let mut values = Vec::with_capacity(count);
                for index in 0..count {
                    let value: rusqlite::types::Value = row.get(index)?;
                    values.push(format!("{value:?}"));
                }
                Ok(values.join("|"))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every row of a table with its rowid, in rowid order, so two reads compare row for row and
    /// a rebuild that renumbered a row fails.
    pub fn rows_by_rowid(conn: &Connection, table: &str) -> Vec<String> {
        let mut statement = conn
            .prepare(&format!("SELECT rowid, * FROM {table} ORDER BY rowid"))
            .unwrap();
        let count = statement.column_count();
        statement
            .query_map([], |row| {
                let mut values = Vec::with_capacity(count);
                for index in 0..count {
                    let value: rusqlite::types::Value = row.get(index)?;
                    values.push(format!("{value:?}"));
                }
                Ok(values.join("|"))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    pub fn insert_revision(
        conn: &Connection,
        revision: &str,
        origin: &str,
        written_by: Option<&str>,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO command_revisions (command_id, full_file_revision, origin, written_by,
                first_observed_at, source_bytes, source, source_expired_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 3, x'616263', NULL)",
            rusqlite::params![ID, revision, origin, written_by, NOW_MS],
        )
    }
}

use helpers::*;

/// Version 1 to version 2: `command_revisions.origin` admits `adoption`, written by a principal,
/// and every revision and the tombstone that names one keep every value.
#[test]
fn the_adoption_origin_step_keeps_every_revision_and_tombstone() {
    let temp = TempSupport::new("step-2");
    drop(Store::open(&temp.path, &through(1), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = writer(&temp);
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, 'local', 'cli', 'Local', 'test', '{}', zeroblob(32), ?2)",
            rusqlite::params![PRINCIPAL, NOW_MS],
        )
        .unwrap();
        insert_revision(&conn, &"a".repeat(64), "external", None).unwrap();
        insert_revision(&conn, &"b".repeat(64), "managed", Some(PRINCIPAL)).unwrap();
        conn.execute(
            "INSERT INTO command_revisions (command_id, full_file_revision, origin, written_by,
                first_observed_at, source_bytes, source, source_expired_at)
             VALUES (?1, ?2, 'external', NULL, ?3, 7, NULL, ?3)",
            rusqlite::params![ID, "c".repeat(64), NOW_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tombstones (command_id, archived_at, root_id, path, full_file_revision,
                archived_by, restored_at)
             VALUES (?1, ?2, 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', ?3, ?4, NULL)",
            rusqlite::params![ID, NOW_MS, "b".repeat(64), PRINCIPAL],
        )
        .unwrap();
        // Version 1 has no adoption origin.
        assert!(insert_revision(&conn, &"d".repeat(64), "adoption", Some(PRINCIPAL)).is_err());
    }
    let (revisions, tombstones) = {
        let conn = temp.raw();
        (rows(&conn, "command_revisions"), rows(&conn, "tombstones"))
    };
    assert_eq!(revisions.len(), 3);
    assert_eq!(tombstones.len(), 1);

    let store = Store::open(&temp.path, &through(2), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 2);
    drop(store);
    assert_eq!(temp.backup_names(), [format!("overcoil-v1-{NOW_MS}.db")]);
    let conn = writer(&temp);
    assert_eq!(rows(&conn, "command_revisions"), revisions);
    assert_eq!(rows(&conn, "tombstones"), tombstones);
    let steps: Vec<(u32, u32)> = conn
        .prepare("SELECT version, from_version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(steps, [(1, 0), (2, 1)]);
    let violations: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
    let temporary: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_temp_master", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(temporary, 0);

    // The new origin, with its principal; the old rules otherwise.
    insert_revision(&conn, &"d".repeat(64), "adoption", Some(PRINCIPAL)).unwrap();
    assert!(insert_revision(&conn, &"e".repeat(64), "external", Some(PRINCIPAL)).is_err());
    assert!(insert_revision(&conn, &"e".repeat(64), "adopted", None).is_err());
    assert!(
        insert_revision(
            &conn,
            &"e".repeat(64),
            "adoption",
            Some("prn_00000000000000000000000000")
        )
        .is_err(),
        "the principal must exist"
    );
    // The tombstone still holds its revision: the revision cannot go while it is named.
    assert!(
        conn.execute(
            "DELETE FROM command_revisions WHERE full_file_revision = ?1",
            ["b".repeat(64)],
        )
        .is_err()
    );
    drop(conn);

    // The migrated store opens again as it is, and a fresh store admits the origin too.
    drop(Store::open(&temp.path, &through(2), &OPTIONS, temp.keys()).unwrap());
    assert_eq!(temp.backup_names().len(), 1);
    let fresh = TempSupport::new("step-2-fresh");
    drop(Store::open(&fresh.path, &Migrations::builtin(), &OPTIONS, fresh.keys()).unwrap());
    let fresh_conn = writer(&fresh);
    insert_revision(&fresh_conn, &"d".repeat(64), "adoption", None).unwrap();
}

/// Every table that references `principals`, with the rows a version 2 store may hold in it.
const REFERENCING: [&str; 8] = [
    "enrollments",
    "request_dedup",
    "command_revisions",
    "tombstones",
    "runs",
    "verifications",
    "repair_packages",
    "schedules",
];

/// Version 2 to version 3: `principals.kind` admits `app`. The table is rebuilt under its own
/// name while eight tables reference it, so every principal and every referencing row keep every
/// value, the foreign keys still hold afterwards and are still enforced, and no temporary table
/// is left.
#[test]
fn the_app_kind_step_keeps_every_principal_and_every_row_that_names_one() {
    let temp = TempSupport::new("step-3");
    drop(Store::open(&temp.path, &through(2), &OPTIONS, temp.keys()).unwrap());
    let other = "prn_01j8x3n1b3c5d7e9f1g3h5j7m0";
    let run = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    {
        let conn = writer(&temp);
        for (principal, name, kind) in [(PRINCIPAL, "local", "cli"), (other, "agent", "mcp")] {
            conn.execute(
                "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                    claimed_info_json, key, created_at)
                 VALUES (?1, ?2, ?3, 'Shown', 'test', '{\"name\":\"x\"}', randomblob(32), ?4)",
                rusqlite::params![principal, name, kind, NOW_MS],
            )
            .unwrap();
        }
        conn.execute_batch(&format!(
            "INSERT INTO enrollments (enrollment_id, principal_id, pairing_code, proposed_json,
                state, begun_at, expires_at, decided_at)
             VALUES ('enr_01j8x3n1b3c5d7e9f1g3h5j7k9', '{other}', '123-456', '{{}}', 'approved',
                {NOW_MS}, {NOW_MS} + 600000, {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, request_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, cancel_requested_at,
                cancel_principal_id, cancel_before_dispatch, last_output_seq)
             VALUES ('{run}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', '{other}', 'req-1', 'cancelled', {NOW_MS}, {NOW_MS},
                '{rev}', '{rev}', '{rev}', '{{}}', {NOW_MS}, '{PRINCIPAL}', 1, 0);
             INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, run_id)
             VALUES ('{other}', 'req-1', 'run.request', '{rev}', {NOW_MS}, '{run}');
             INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                state, started_at, full_file_revision, executable_digest, examples_revision)
             VALUES ('ver_01j8x3n1b3c5d7e9f1g3h5j7k9', '{ID}', '{other}', 'req-2',
                'in_progress', {NOW_MS}, '{rev}', '{rev}', '{rev}');
             INSERT INTO repair_packages (repair_package_id, run_id, command_id,
                full_file_revision, principal_id, request_id, created_at, shared_json,
                package_json)
             VALUES ('rep_01j8x3n1b3c5d7e9f1g3h5j7k9', '{run}', '{ID}', '{rev}', '{PRINCIPAL}',
                'req-3', {NOW_MS}, '{{}}', '{{}}');
             INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES ('sch_01j8x3n1b3c5d7e9f1g3h5j7k9', '{ID}', 1, '{{}}', 'proposed',
                '{other}', {NOW_MS}, {NOW_MS}, {NOW_MS}, {NOW_MS});",
            rev = "b".repeat(64),
        ))
        .unwrap();
        insert_revision(&conn, &"b".repeat(64), "managed", Some(PRINCIPAL)).unwrap();
        conn.execute(
            "INSERT INTO tombstones (command_id, archived_at, root_id, path, full_file_revision,
                archived_by, restored_at)
             VALUES (?1, ?2, 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', ?3, ?4, NULL)",
            rusqlite::params![ID, NOW_MS, "b".repeat(64), other],
        )
        .unwrap();
        // Version 2 has no app kind.
        assert!(
            conn.execute(
                "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                    claimed_info_json, key, created_at)
                 VALUES ('prn_00000000000000000000000000', 'app', 'app', 'Overcoil', 'test',
                    '{}', zeroblob(32), 0)",
                [],
            )
            .is_err()
        );
    }
    let before: Vec<Vec<String>> = {
        let conn = temp.raw();
        std::iter::once("principals")
            .chain(REFERENCING)
            .map(|table| rows(&conn, table))
            .collect()
    };
    assert!(
        before.iter().all(|table| !table.is_empty()),
        "every table holds a row"
    );

    let store = Store::open(&temp.path, &through(3), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 3);
    drop(store);
    assert_eq!(temp.backup_names(), [format!("overcoil-v2-{NOW_MS}.db")]);
    let conn = writer(&temp);
    let after: Vec<Vec<String>> = std::iter::once("principals")
        .chain(REFERENCING)
        .map(|table| rows(&conn, table))
        .collect();
    assert_eq!(after, before, "every row keeps every value");
    let violations: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
    let temporary: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_temp_master", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(temporary, 0);
    let steps: Vec<(u32, u32)> = conn
        .prepare("SELECT version, from_version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(steps, [(1, 0), (2, 1), (3, 2)]);

    // The app kind is admitted, an unknown one is not, and the references are still enforced.
    conn.execute(
        "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
            claimed_info_json, key, created_at)
         VALUES ('prn_00000000000000000000000000', 'app', 'app', 'Overcoil', 'test', '{}',
            zeroblob(32), 0)",
        [],
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('prn_01j8x3n1b3c5d7e9f1g3h5j7m1', 'other', 'shell', 'x', 'test', '{}',
                zeroblob(32), 0)",
            [],
        )
        .is_err()
    );
    assert!(
        conn.execute("DELETE FROM principals WHERE principal_id = ?1", [other],)
            .is_err(),
        "a principal a run names cannot go"
    );
    assert!(
        conn.execute(
            "UPDATE runs SET cancel_principal_id = 'prn_01j8x3n1b3c5d7e9f1g3h5j7m2'",
            [],
        )
        .is_err(),
        "a run cannot name a principal that doesn't exist"
    );
    drop(conn);

    // The migrated store opens again as it is.
    drop(Store::open(&temp.path, &through(3), &OPTIONS, temp.keys()).unwrap());
    assert_eq!(temp.backup_names().len(), 1);
}

/// Version 3 to version 4: `principals.name` is no longer unique, so a rejected, expired or
/// revoked principal's name can be enrolled again. The table is rebuilt under its own name as in
/// step 3, so every principal and every referencing row keep every value, the foreign keys still
/// hold and are still enforced, the name is indexed, and no temporary table is left.
#[test]
fn the_reusable_name_step_keeps_every_principal_and_every_row_that_names_one() {
    let temp = TempSupport::new("step-4");
    drop(Store::open(&temp.path, &through(3), &OPTIONS, temp.keys()).unwrap());
    let other = "prn_01j8x3n1b3c5d7e9f1g3h5j7m0";
    let run = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let insert_principal = |conn: &Connection, principal: &str, name: &str| {
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, ?2, 'cli', 'Shown', 'test', '{\"name\":\"x\"}', randomblob(32), ?3)",
            rusqlite::params![principal, name, NOW_MS],
        )
    };
    {
        let conn = writer(&temp);
        insert_principal(&conn, PRINCIPAL, "local").unwrap();
        insert_principal(&conn, other, "agent").unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO enrollments (enrollment_id, principal_id, pairing_code, proposed_json,
                state, begun_at, expires_at, decided_at)
             VALUES ('enr_01j8x3n1b3c5d7e9f1g3h5j7k9', '{other}', 'K7F3-QX9M', '{{}}',
                'expired', {NOW_MS}, {NOW_MS} + 600000, {NOW_MS} + 600000);
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, request_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, cancel_requested_at,
                cancel_principal_id, cancel_before_dispatch, last_output_seq)
             VALUES ('{run}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', '{other}', 'req-1', 'cancelled', {NOW_MS}, {NOW_MS},
                '{rev}', '{rev}', '{rev}', '{{}}', {NOW_MS}, '{PRINCIPAL}', 1, 0);
             INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, run_id)
             VALUES ('{other}', 'req-1', 'run.request', '{rev}', {NOW_MS}, '{run}');
             INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                state, started_at, full_file_revision, executable_digest, examples_revision)
             VALUES ('ver_01j8x3n1b3c5d7e9f1g3h5j7k9', '{ID}', '{other}', 'req-2',
                'in_progress', {NOW_MS}, '{rev}', '{rev}', '{rev}');
             INSERT INTO repair_packages (repair_package_id, run_id, command_id,
                full_file_revision, principal_id, request_id, created_at, shared_json,
                package_json)
             VALUES ('rep_01j8x3n1b3c5d7e9f1g3h5j7k9', '{run}', '{ID}', '{rev}', '{PRINCIPAL}',
                'req-3', {NOW_MS}, '{{}}', '{{}}');
             INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES ('sch_01j8x3n1b3c5d7e9f1g3h5j7k9', '{ID}', 1, '{{}}', 'proposed',
                '{other}', {NOW_MS}, {NOW_MS}, {NOW_MS}, {NOW_MS});",
            rev = "b".repeat(64),
        ))
        .unwrap();
        insert_revision(&conn, &"b".repeat(64), "managed", Some(PRINCIPAL)).unwrap();
        conn.execute(
            "INSERT INTO tombstones (command_id, archived_at, root_id, path, full_file_revision,
                archived_by, restored_at)
             VALUES (?1, ?2, 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', ?3, ?4, NULL)",
            rusqlite::params![ID, NOW_MS, "b".repeat(64), other],
        )
        .unwrap();
        // Version 3 keeps a name for good, even once its enrollment expired.
        assert!(insert_principal(&conn, "prn_01j8x3n1b3c5d7e9f1g3h5j7m1", "agent").is_err());
    }
    let before: Vec<Vec<String>> = {
        let conn = temp.raw();
        std::iter::once("principals")
            .chain(REFERENCING)
            .map(|table| rows(&conn, table))
            .collect()
    };
    assert!(
        before.iter().all(|table| !table.is_empty()),
        "every table holds a row"
    );

    let store = Store::open(&temp.path, &through(4), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 4);
    drop(store);
    assert_eq!(temp.backup_names(), [format!("overcoil-v3-{NOW_MS}.db")]);
    let conn = writer(&temp);
    let after: Vec<Vec<String>> = std::iter::once("principals")
        .chain(REFERENCING)
        .map(|table| rows(&conn, table))
        .collect();
    // Every row keeps every value; an enrollment gains the note column, empty.
    let mut expected = before.clone();
    let enrollments = 1 + REFERENCING
        .iter()
        .position(|table| *table == "enrollments")
        .unwrap();
    for row in &mut expected[enrollments] {
        row.push_str("|Null");
    }
    assert_eq!(after, expected, "every row keeps every value");
    let violations: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
    let temporary: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_temp_master", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(temporary, 0);
    let index: String = conn
        .query_row(
            "SELECT tbl_name FROM sqlite_master WHERE type = 'index' AND name = 'principals_by_name'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(index, "principals");
    let steps: Vec<(u32, u32)> = conn
        .prepare("SELECT version, from_version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(steps, [(1, 0), (2, 1), (3, 2), (4, 3)]);

    // A rejected request keeps a note; no other one does.
    conn.execute(
        "UPDATE enrollments SET state = 'rejected', note = 'Use the terminal client.'",
        [],
    )
    .unwrap();
    assert!(
        conn.execute("UPDATE enrollments SET state = 'expired'", [])
            .is_err(),
        "a note stays with a rejection"
    );

    // A name can be taken again under a new ID; the ID, the kinds and the references are still
    // enforced.
    insert_principal(&conn, "prn_01j8x3n1b3c5d7e9f1g3h5j7m1", "agent").unwrap();
    assert!(
        insert_principal(&conn, other, "renamed").is_err(),
        "an ID is never reused"
    );
    assert!(
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('prn_01j8x3n1b3c5d7e9f1g3h5j7m2', 'other', 'shell', 'x', 'test', '{}',
                zeroblob(32), 0)",
            [],
        )
        .is_err()
    );
    assert!(
        conn.execute("DELETE FROM principals WHERE principal_id = ?1", [other],)
            .is_err(),
        "a principal a run names cannot go"
    );
    drop(conn);

    drop(Store::open(&temp.path, &through(4), &OPTIONS, temp.keys()).unwrap());
    assert_eq!(temp.backup_names().len(), 1);
}

/// Version 4 to version 5: a blocked occurrence keeps its cause. Every occurrence keeps every
/// value, a blocked one takes a cause, and one with no reason still can't carry one.
#[test]
fn the_occurrence_cause_step_keeps_every_occurrence() {
    let temp = TempSupport::new("step-5");
    drop(Store::open(&temp.path, &through(4), &OPTIONS, temp.keys()).unwrap());
    let schedule = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let run = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES ('{schedule}', '{ID}', 1, '{{}}', 'enabled', NULL, {NOW_MS}, {NOW_MS},
                {NOW_MS}, {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                schedule_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, cancel_requested_at,
                cancel_before_dispatch, last_output_seq)
             VALUES ('{run}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'schedule', '{schedule}', 'cancelled', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', {NOW_MS}, 1, 0);
             INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES ('{schedule}', 1, {NOW_MS}, 'blocked', 'runtime_restarted', '{run}', {NOW_MS}),
                    ('{schedule}', 1, {NOW_MS} + 60000, 'queued', NULL, NULL, {NOW_MS});",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let before = rows(&temp.raw(), "occurrences");
    drop(Store::open(&temp.path, &through(5), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let after: Vec<String> = rows(&conn, "occurrences")
        .into_iter()
        .map(|row| row.trim_end_matches("|Null").to_owned())
        .collect();
    assert_eq!(
        after, before,
        "every occurrence keeps every value, with no cause"
    );
    conn.execute(
        "UPDATE occurrences SET cause = 'person' WHERE outcome = 'blocked'",
        [],
    )
    .unwrap();
    assert!(
        conn.execute(
            "UPDATE occurrences SET cause = 'person' WHERE outcome = 'queued'",
            [],
        )
        .is_err(),
        "an occurrence with no reason has no cause"
    );
    drop(conn);
    drop(Store::open(&temp.path, &through(5), &OPTIONS, temp.keys()).unwrap());
    assert_eq!(temp.backup_names().len(), 1);
}

/// Version 5 to version 6: a run records whether it started from empty routine state, and the
/// last measurement of each command's state directory has a table. Every run keeps every value
/// with no answer, the flag takes 0 or 1 and nothing else, and a measurement can't be negative.
#[test]
fn the_routine_state_step_keeps_every_run() {
    let temp = TempSupport::new("step-6");
    drop(Store::open(&temp.path, &through(5), &OPTIONS, temp.keys()).unwrap());
    let run = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('prn_01j8x3n1b3c5d7e9f1g3h5j7k9', 'local', 'cli', 'Local', 'test', '{{}}',
                zeroblob(32), {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq)
             VALUES ('{run}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', 'prn_01j8x3n1b3c5d7e9f1g3h5j7k9', 'succeeded', {NOW_MS}, {NOW_MS},
                '{rev}', '{rev}', '{rev}', '{{}}', 0);",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let before = rows(&temp.raw(), "runs");
    drop(Store::open(&temp.path, &through(6), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let after: Vec<String> = rows(&conn, "runs")
        .into_iter()
        .map(|row| row.strip_suffix("|Null").unwrap_or(&row).to_owned())
        .collect();
    assert_eq!(after, before, "every run keeps every value, with no answer");
    conn.execute("UPDATE runs SET state_started_empty = 1", [])
        .unwrap();
    assert!(
        conn.execute("UPDATE runs SET state_started_empty = 2", [])
            .is_err()
    );
    conn.execute(
        "INSERT INTO routine_state (command_id, size_bytes, files, over_limit, measured_at)
         VALUES (?1, 10, 1, 0, 0)",
        [ID],
    )
    .unwrap();
    assert!(
        conn.execute(
            "UPDATE routine_state SET files = -1 WHERE command_id = ?1",
            [ID]
        )
        .is_err()
    );
    drop(conn);
    drop(Store::open(&temp.path, &through(6), &OPTIONS, temp.keys()).unwrap());
    assert_eq!(temp.backup_names().len(), 1);
}

#[test]
fn the_proposal_verification_step_keeps_every_verification() {
    let temp = TempSupport::new("step-7");
    drop(Store::open(&temp.path, &through(6), &OPTIONS, temp.keys()).unwrap());
    let rev = "c".repeat(64);
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                state, started_at, completed_at, full_file_revision, executable_digest,
                examples_revision, record_json, rejection_json)
             VALUES ('ver_01j8x3n1b3c5d7e9f1g3h5j7k0', '{ID}', '{PRINCIPAL}', 'one',
                'in_progress', {NOW_MS}, NULL, '{rev}', '{rev}', '{rev}', NULL, NULL),
                ('ver_01j8x3n1b3c5d7e9f1g3h5j7k1', '{ID}', '{PRINCIPAL}', 'two', 'passed',
                {NOW_MS}, {NOW_MS}, '{rev}', '{rev}', '{rev}', '{{\"cases\": []}}', NULL),
                ('ver_01j8x3n1b3c5d7e9f1g3h5j7k2', '{ID}', '{PRINCIPAL}', 'three',
                'rejected', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}', '{rev}', NULL,
                '{{\"code\": \"not_approved\"}}');"
        ))
        .unwrap();
    }
    let before = rows(&temp.raw(), "verifications");
    drop(Store::open(&temp.path, &through(7), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let after = rows(&conn, "verifications");
    let expected: Vec<String> = before
        .iter()
        .map(|row| format!("{row}|Integer(0)"))
        .collect();
    assert_eq!(
        after, expected,
        "every verification keeps every value and is not a proposal verification"
    );
    conn.execute(
        "UPDATE verifications SET proposal = 1 WHERE request_id = 'one'",
        [],
    )
    .unwrap();
    assert!(
        conn.execute(
            "UPDATE verifications SET proposal = 2 WHERE request_id = 'one'",
            []
        )
        .is_err()
    );
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v6-{NOW_MS}.db")]);
}

#[test]
fn the_accepted_exit_codes_step_keeps_every_run() {
    let temp = TempSupport::new("step-8");
    drop(Store::open(&temp.path, &through(7), &OPTIONS, temp.keys()).unwrap());
    let run = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq,
                state_started_empty)
             VALUES ('{run}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', '{PRINCIPAL}', 'succeeded', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', 0, 1);",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let before = rows(&temp.raw(), "runs");
    drop(Store::open(&temp.path, &through(8), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let after: Vec<String> = rows(&conn, "runs")
        .into_iter()
        .map(|row| row.strip_suffix("|Null").unwrap_or(&row).to_owned())
        .collect();
    assert_eq!(
        after, before,
        "every run keeps every value, with no accepted exit codes recorded"
    );
    conn.execute("UPDATE runs SET accepted_exit_codes_json = '[0, 3]'", [])
        .unwrap();
    assert!(
        conn.execute("UPDATE runs SET accepted_exit_codes_json = 'not json'", [])
            .is_err()
    );
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v7-{NOW_MS}.db")]);
}

#[test]
fn the_answered_confirmation_step_keeps_every_confirmation() {
    let temp = TempSupport::new("step-9");
    drop(Store::open(&temp.path, &through(8), &OPTIONS, temp.keys()).unwrap());
    let rev = "b".repeat(64);
    let fingerprint = "f".repeat(64);
    {
        let conn = writer(&temp);
        let mut sql = format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});"
        );
        // Confirmations the person answered (declined, and confirmed then used) and one nobody
        // answered, each with its run.
        for (index, (run_state, rejection, confirmation_state)) in [
            (
                "rejected",
                "'{\"code\": \"confirmation_declined\"}'",
                "declined",
            ),
            ("succeeded", "NULL", "used"),
            ("awaiting_confirmation", "NULL", "pending"),
        ]
        .iter()
        .enumerate()
        {
            sql.push_str(&format!(
                "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                    principal_id, state, requested_at, full_file_revision, executable_digest,
                    schema_digest, inputs_json, last_output_seq, rejection_json)
                 VALUES ('run_01j8x3n1b3c5d7e9f1g3h5j7k{index}', '{ID}',
                    'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one', 'principal',
                    '{PRINCIPAL}', '{run_state}', {NOW_MS}, '{rev}', '{rev}', '{rev}', '{{}}', 0,
                    {rejection});
                 INSERT INTO confirmations (confirmation_id, run_id, fingerprint, policy,
                    target_json, created_at, expires_at, state)
                 VALUES ('cnf_{index}', 'run_01j8x3n1b3c5d7e9f1g3h5j7k{index}', '{fingerprint}',
                    'confirm', 'null', {NOW_MS}, {NOW_MS} + 300000, '{confirmation_state}');"
            ));
        }
        conn.execute_batch(&sql).unwrap();
    }
    let before = rows(&temp.raw(), "confirmations");
    assert_eq!(before.len(), 3);
    drop(Store::open(&temp.path, &through(9), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let after = rows(&conn, "confirmations");
    let expected: Vec<String> = before.iter().map(|row| format!("{row}|Null")).collect();
    assert_eq!(
        after, expected,
        "every confirmation keeps every value, with no answer time recorded before the step"
    );
    conn.execute(
        "UPDATE confirmations SET answered_at = ?1 WHERE confirmation_id = 'cnf_0'",
        [NOW_MS + 1_000],
    )
    .unwrap();
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v8-{NOW_MS}.db")]);
}

#[test]
fn the_running_limit_step_keeps_the_settings_row() {
    let temp = TempSupport::new("step-10");
    drop(Store::open(&temp.path, &through(9), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = writer(&temp);
        conn.execute(
            "INSERT INTO settings (id, run_max_age_ms, run_max_count, run_max_output_bytes,
                artifact_budget_bytes, artifact_max_age_ms, updated_at)
             VALUES (1, 86400000, 500, 1048576, 0, 3600000, ?1)",
            [NOW_MS],
        )
        .unwrap();
    }
    let before = rows(&temp.raw(), "settings");
    drop(Store::open(&temp.path, &through(10), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let expected: Vec<String> = before.iter().map(|row| format!("{row}|Null")).collect();
    assert_eq!(
        rows(&conn, "settings"),
        expected,
        "the row keeps every limit, with no running cap set"
    );
    for admitted in [1, 8] {
        conn.execute("UPDATE settings SET running_limit = ?1", [admitted])
            .unwrap();
    }
    for refused in [0, 9] {
        assert!(
            conn.execute("UPDATE settings SET running_limit = ?1", [refused])
                .is_err(),
            "{refused}"
        );
    }
    conn.execute("UPDATE settings SET running_limit = NULL", [])
        .unwrap();
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v9-{NOW_MS}.db")]);
}

/// Version 10 to version 11: `runs`, `dispatch_records` and `artifacts` are rebuilt, and every
/// row keeps every value and its rowid, the rows of every table that names a run included; a
/// dispatch record from before is its run's dispatch 1. Afterwards `requested_by` admits
/// `flow`, `result_file` admits `composed`, `removal_reason` admits `flow_ended`, and a run may
/// hold a later dispatch record when a scope let it through.
#[test]
fn the_flow_step_keeps_every_run_and_every_row_that_names_one() {
    let temp = TempSupport::new("step-11");
    drop(Store::open(&temp.path, &through(10), &OPTIONS, temp.keys()).unwrap());
    let rev = "b".repeat(64);
    let hash = "a".repeat(64);
    // Inserted out of key order, so the rowids are not the order of the keys.
    let runs = [
        "run_01j8x3n1b3c5d7e9f1g3h5j7m3",
        "run_01j8x3n1b3c5d7e9f1g3h5j7m1",
        "run_01j8x3n1b3c5d7e9f1g3h5j7m2",
    ];
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO policy_chains (chain_id, started_at) VALUES (1, {NOW_MS});
             INSERT INTO policy_records (chain_id, seq, record_hash, record_json)
             VALUES (1, 1, '{hash}', '{{\"payload\":{{\"kind\":\"admission\"}}}}');
             INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES ('sch_01j8x3n1b3c5d7e9f1g3h5j7k9', '{ID}', 1, '{{}}', 'enabled',
                '{PRINCIPAL}', {NOW_MS}, {NOW_MS}, {NOW_MS}, {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, request_id, state, requested_at, started_at, ended_at,
                full_file_revision, executable_digest, schema_digest, inputs_json, process_id,
                process_started_at, exit_code, result_file, result_status, last_output_seq,
                state_started_empty, accepted_exit_codes_json)
             VALUES ('{a}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', '{PRINCIPAL}', 'req-1', 'succeeded', {NOW_MS}, {NOW_MS}, {NOW_MS},
                '{rev}', '{rev}', '{rev}', '{{\"n\":1}}', 4242, {NOW_MS}, 0, 'valid',
                'complete', 1, 0, '[0]');
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                schedule_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, rejection_json, last_output_seq)
             VALUES ('{b}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'schedule', 'sch_01j8x3n1b3c5d7e9f1g3h5j7k9', 'rejected', {NOW_MS}, {NOW_MS},
                '{rev}', '{rev}', '{rev}', '{{}}', '{{\"code\":\"queue_full\"}}', 0);
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, request_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, cancel_requested_at,
                cancel_principal_id, cancel_before_dispatch, last_output_seq)
             VALUES ('{c}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', '{PRINCIPAL}', 'req-2', 'cancelled', {NOW_MS}, {NOW_MS}, '{rev}',
                '{rev}', '{rev}', '{{}}', {NOW_MS}, '{PRINCIPAL}', 1, 0);
             INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, run_id)
             VALUES ('{PRINCIPAL}', 'req-1', 'run.request', '{rev}', {NOW_MS}, '{a}');
             INSERT INTO confirmations (confirmation_id, run_id, fingerprint, policy,
                target_json, created_at, expires_at, state, answered_at)
             VALUES ('cfm_01j8x3n1b3c5d7e9f1g3h5j7k9', '{a}', '{hash}', 'confirm', 'null',
                {NOW_MS}, {NOW_MS} + 1, 'used', {NOW_MS});
             INSERT INTO dispatch_records (run_id, fingerprint, decided_at, basis_json,
                confirmation_id, scope_used, chain_id, chain_head_seq, chain_head_hash,
                invocation_json)
             VALUES ('{a}', '{hash}', {NOW_MS}, '{{}}', 'cfm_01j8x3n1b3c5d7e9f1g3h5j7k9', 0, 1,
                1, '{hash}', '{{}}');
             INSERT INTO output_chunks (run_id, seq, stream, kind, offset, length, data,
                redacted, captured_at)
             VALUES ('{a}', 1, 'stdout', 'data', 0, 2, x'6f6b', 0, {NOW_MS});
             INSERT INTO run_results (run_id, result_json, diagnostics_json, read_at)
             VALUES ('{a}', 'null', '[]', {NOW_MS});
             INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES ('sch_01j8x3n1b3c5d7e9f1g3h5j7k9', 1, {NOW_MS}, 'blocked', 'queue_full',
                '{b}', {NOW_MS});
             INSERT INTO repair_packages (repair_package_id, run_id, command_id,
                full_file_revision, principal_id, request_id, created_at, shared_json,
                package_json)
             VALUES ('rep_01j8x3n1b3c5d7e9f1g3h5j7k9', '{c}', '{ID}', '{rev}', '{PRINCIPAL}',
                'req-3', {NOW_MS}, '[]', '{{}}');",
            a = runs[0],
            b = runs[1],
            c = runs[2],
        ))
        .unwrap();
        for (path, reason) in [
            ("b.txt", Some("person")),
            ("a.txt", None),
            ("c.txt", Some("expired")),
            ("d.txt", Some("missing")),
            ("e.txt", Some("metadata_only")),
        ] {
            conn.execute(
                "INSERT INTO artifacts (run_id, path, size_bytes, media_type, admitted_at,
                    expires_at, removed_at, removal_reason)
                 VALUES (?1, ?2, 2, 'text/plain', ?3, ?3, ?4, ?5)",
                rusqlite::params![runs[0], path, NOW_MS, reason.map(|_| NOW_MS), reason],
            )
            .unwrap();
        }
        // Version 10 has none of the values flows add.
        for refused in [
            "UPDATE runs SET result_file = 'composed' WHERE rowid = 1",
            "UPDATE artifacts SET removal_reason = 'flow_ended' WHERE path = 'b.txt'",
            "UPDATE runs SET requested_by = 'flow', principal_id = NULL, request_id = NULL
             WHERE rowid = 3",
        ] {
            assert!(conn.execute(refused, []).is_err(), "{refused}");
        }
    }
    let kept = [
        "request_dedup",
        "confirmations",
        "output_chunks",
        "run_results",
        "occurrences",
        "repair_packages",
    ];
    let before_runs = rows_by_rowid(&temp.raw(), "runs");
    let before_dispatch = rows_by_rowid(&temp.raw(), "dispatch_records");
    let before_artifacts = rows_by_rowid(&temp.raw(), "artifacts");
    let before_kept: Vec<Vec<String>> = kept
        .iter()
        .map(|table| rows_by_rowid(&temp.raw(), table))
        .collect();
    drop(Store::open(&temp.path, &through(11), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    assert_eq!(
        rows_by_rowid(&conn, "runs"),
        before_runs,
        "every run, by rowid"
    );
    let numbered: Vec<String> = before_dispatch
        .iter()
        .map(|row| format!("{row}|Integer(1)"))
        .collect();
    assert_eq!(
        rows_by_rowid(&conn, "dispatch_records"),
        numbered,
        "every dispatch record, as its run's dispatch 1"
    );
    assert_eq!(rows_by_rowid(&conn, "artifacts"), before_artifacts);
    for (table, before) in kept.iter().zip(before_kept) {
        assert_eq!(rows_by_rowid(&conn, table), before, "{table}");
    }
    let orphans: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(orphans, 0, "every row that names a run still names one");

    conn.execute_batch(&format!(
        "UPDATE runs SET result_file = 'composed' WHERE rowid = 1;
         UPDATE artifacts SET removal_reason = 'flow_ended' WHERE path = 'b.txt';
         UPDATE runs SET requested_by = 'flow', principal_id = NULL, request_id = NULL
         WHERE rowid = 3;
         INSERT INTO dispatch_records (run_id, dispatch, fingerprint, decided_at, basis_json,
            confirmation_id, scope_used, chain_id, chain_head_seq, chain_head_hash,
            invocation_json)
         VALUES ('{a}', 2, '{hash}', {NOW_MS}, '{{}}', NULL, 1, 1, 1, '{hash}', '{{}}');",
        a = runs[0],
    ))
    .unwrap();
    assert!(
        conn.execute("UPDATE runs SET request_id = 'req-9' WHERE rowid = 3", [])
            .is_err(),
        "a step run has no request ID"
    );
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v10-{NOW_MS}.db")]);
}

/// Version 11 to version 12: every run keeps every value and gains `flow`, 1 exactly for a run
/// with a `flow_runs` row, the only flow's runs a store before it holds, and 0 for every other.
/// Afterwards `flow` admits only 0 and 1.
#[test]
fn the_flow_run_step_marks_each_run_past_a_flows_boundary() {
    let temp = TempSupport::new("step-12");
    drop(Store::open(&temp.path, &through(11), &OPTIONS, temp.keys()).unwrap());
    let flow = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let plain = "run_01j8x3n1b3c5d7e9f1g3h5j7m2";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, started_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq)
             VALUES ('{flow}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'flow.md', 'flow',
                'principal', '{PRINCIPAL}', 'running', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', 0);
             INSERT INTO flow_runs (run_id, deadline_boot, deadline_continuous_ms, deadline_at)
             VALUES ('{flow}', 'boot', 60000, {NOW_MS} + 60000);
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq)
             VALUES ('{plain}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'principal', '{PRINCIPAL}', 'succeeded', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', 0);",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let before = rows_by_rowid(&temp.raw(), "runs");
    drop(Store::open(&temp.path, &through(12), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let marked: Vec<String> = before
        .iter()
        .zip(["Integer(1)", "Integer(0)"])
        .map(|(row, flow)| format!("{row}|{flow}"))
        .collect();
    assert_eq!(rows_by_rowid(&conn, "runs"), marked);
    assert!(
        conn.execute("UPDATE runs SET flow = 2", []).is_err(),
        "flow is 0 or 1"
    );
    assert!(
        conn.execute("UPDATE runs SET flow = NULL", []).is_err(),
        "every run says whether it is a flow's"
    );
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v11-{NOW_MS}.db")]);
}

/// Version 12 to version 13: every flow's run keeps every value and gains
/// `lockdown_stopped_at`, null, since no runtime before it recorded a lockdown on one; the column
/// takes an instant afterwards.
#[test]
fn the_lockdown_step_keeps_each_flows_run_with_no_lockdown_recorded() {
    let temp = TempSupport::new("step-13");
    drop(Store::open(&temp.path, &through(12), &OPTIONS, temp.keys()).unwrap());
    let flow = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, started_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq, flow)
             VALUES ('{flow}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'flow.md', 'flow',
                'principal', '{PRINCIPAL}', 'running', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', 0, 1);
             INSERT INTO flow_runs (run_id, deadline_boot, deadline_continuous_ms, deadline_at,
                deadline_stopped_at)
             VALUES ('{flow}', 'boot', 60000, {NOW_MS} + 60000, {NOW_MS} + 30000);",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let before = rows_by_rowid(&temp.raw(), "flow_runs");
    drop(Store::open(&temp.path, &through(13), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let kept: Vec<String> = before.iter().map(|row| format!("{row}|Null")).collect();
    assert_eq!(rows_by_rowid(&conn, "flow_runs"), kept);
    conn.execute(
        "UPDATE flow_runs SET lockdown_stopped_at = ?1",
        [NOW_MS + 40_000],
    )
    .unwrap();
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v12-{NOW_MS}.db")]);
}

/// Version 13 to version 14: every run and every step run keeps every value and gains null in
/// what the step adds, since no runtime before it recorded whether outputs were accepted or what
/// a step run reported for its flow. Afterwards `outputs_accepted` admits only 0 and 1, and the
/// reported columns only JSON.
#[test]
fn the_outputs_step_keeps_every_run_with_nothing_recorded() {
    let temp = TempSupport::new("step-14");
    drop(Store::open(&temp.path, &through(13), &OPTIONS, temp.keys()).unwrap());
    let flow = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let step = "run_01j8x3n1b3c5d7e9f1g3h5j7m2";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, started_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq, flow)
             VALUES ('{flow}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'flow.md', 'flow',
                'principal', '{PRINCIPAL}', 'running', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', 0, 1);
             INSERT INTO flow_runs (run_id, deadline_boot, deadline_continuous_ms, deadline_at)
             VALUES ('{flow}', 'boot', 60000, {NOW_MS} + 60000);
             INSERT INTO flow_steps (flow_run_id, step, items_json, lane, settled, failed,
                began_at, settled_at)
             VALUES ('{flow}', 'read', '[]', 'settled', 'ran', 0, {NOW_MS}, {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                state, requested_at, ended_at, full_file_revision, executable_digest,
                schema_digest, inputs_json, last_output_seq, result_file, result_status)
             VALUES ('{step}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'flow', 'succeeded', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}', '{rev}', '{{}}', 0,
                'valid', 'complete');
             INSERT INTO flow_step_runs (run_id, flow_run_id, step, items_json, attempt, claim,
                detached)
             VALUES ('{step}', '{flow}', 'read', '[]', 1, 1, 0);",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let runs = rows_by_rowid(&temp.raw(), "runs");
    let step_runs = rows_by_rowid(&temp.raw(), "flow_step_runs");
    drop(Store::open(&temp.path, &through(14), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let with = |rows: &[String], added: &str| -> Vec<String> {
        rows.iter().map(|row| format!("{row}{added}")).collect()
    };
    assert_eq!(rows_by_rowid(&conn, "runs"), with(&runs, "|Null"));
    assert_eq!(
        rows_by_rowid(&conn, "flow_step_runs"),
        with(&step_runs, "|Null|Null")
    );
    assert!(
        conn.execute("UPDATE runs SET outputs_accepted = 2", [])
            .is_err(),
        "outputs_accepted is 0 or 1"
    );
    conn.execute(
        "UPDATE flow_step_runs SET outputs_json = '{\"n\": 1}', deliverables_json = '[]'",
        [],
    )
    .unwrap();
    assert!(
        conn.execute("UPDATE flow_step_runs SET outputs_json = 'not json'", [])
            .is_err(),
        "what a step run reported is JSON"
    );
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v13-{NOW_MS}.db")]);
}

/// Version 14 to version 15: every poll attempt record keeps every value and gains
/// `started_boot` and `started_continuous_ms`, null, since no runtime before it read an attempt's
/// start on the flow's clock. Afterwards the two are written together or not at all.
#[test]
fn the_attempt_start_step_keeps_every_attempt_with_no_reading() {
    let temp = TempSupport::new("step-15");
    drop(Store::open(&temp.path, &through(14), &OPTIONS, temp.keys()).unwrap());
    let flow = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let poll = "run_01j8x3n1b3c5d7e9f1g3h5j7m2";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('{PRINCIPAL}', 'local', 'cli', 'Local', 'test', '{{}}', zeroblob(32),
                {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                principal_id, state, requested_at, started_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, last_output_seq, flow)
             VALUES ('{flow}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'flow.md', 'flow',
                'principal', '{PRINCIPAL}', 'running', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', 0, 1);
             INSERT INTO flow_runs (run_id, deadline_boot, deadline_continuous_ms, deadline_at)
             VALUES ('{flow}', 'boot', 60000, {NOW_MS} + 60000);
             INSERT INTO flow_steps (flow_run_id, step, items_json, lane, parked_on, parked_at,
                until_boot, until_continuous_ms, until_at, began_at)
             VALUES ('{flow}', 'watch', '[]', 'parked', 'next_attempt', {NOW_MS}, 'boot',
                20000, {NOW_MS} + 10000, {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                state, requested_at, started_at, full_file_revision, executable_digest,
                schema_digest, inputs_json, last_output_seq)
             VALUES ('{poll}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'flow', 'running', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}', '{rev}', '{{}}', 0);
             INSERT INTO flow_step_runs (run_id, flow_run_id, step, items_json, attempt, claim,
                detached)
             VALUES ('{poll}', '{flow}', 'watch', '[]', 1, 1, 0);
             INSERT INTO poll_attempts (run_id, attempt, claim, dispatch, state, claimed_at,
                started_at, ended_at, until_held)
             VALUES ('{poll}', 1, 1, NULL, 'cancelled', {NOW_MS}, NULL, {NOW_MS}, NULL);",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let attempts = rows_by_rowid(&temp.raw(), "poll_attempts");
    drop(Store::open(&temp.path, &through(15), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let kept: Vec<String> = attempts
        .iter()
        .map(|row| format!("{row}|Null|Null"))
        .collect();
    assert_eq!(rows_by_rowid(&conn, "poll_attempts"), kept);
    assert!(
        conn.execute(
            "UPDATE poll_attempts SET started_boot = 'boot' WHERE run_id = ?1",
            [poll]
        )
        .is_err(),
        "the boot session is written with the continuous reading"
    );
    conn.execute(
        "UPDATE poll_attempts SET started_boot = 'boot', started_continuous_ms = 10000
         WHERE run_id = ?1",
        [poll],
    )
    .unwrap();
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v14-{NOW_MS}.db")]);
}

/// Version 15 to version 16: the `settings` row keeps every value and gains `keep_awake`, off,
/// since no person turned it on before it existed. Afterwards only on and off are admitted.
#[test]
fn the_keep_awake_step_keeps_the_settings_row_with_the_setting_off() {
    let temp = TempSupport::new("step-16");
    drop(Store::open(&temp.path, &through(15), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = writer(&temp);
        conn.execute(
            "INSERT INTO settings (id, run_max_age_ms, run_max_count, run_max_output_bytes,
                artifact_budget_bytes, artifact_max_age_ms, running_limit, updated_at)
             VALUES (1, 86400000, 500, 1048576, 0, 3600000, 6, ?1)",
            [NOW_MS],
        )
        .unwrap();
    }
    let before = rows(&temp.raw(), "settings");
    drop(Store::open(&temp.path, &through(16), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let expected: Vec<String> = before
        .iter()
        .map(|row| format!("{row}|Integer(0)"))
        .collect();
    assert_eq!(
        rows(&conn, "settings"),
        expected,
        "the row keeps every value, with the setting off"
    );
    conn.execute("UPDATE settings SET keep_awake = 1", [])
        .unwrap();
    for refused in ["2", "-1", "NULL"] {
        assert!(
            conn.execute(&format!("UPDATE settings SET keep_awake = {refused}"), [])
                .is_err(),
            "{refused}"
        );
    }
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v15-{NOW_MS}.db")]);
}

/// Version 16 to version 17: every presence challenge keeps its values and gains `consumed_at`
/// and `run_id`, both null, so a challenge a record consumed reads as it did. Afterwards a
/// challenge is consumed one way, by a record or with `consumed_at`, never both, and one that
/// names a run is never consumed by a record.
#[test]
fn the_challenge_consumption_step_keeps_every_challenge() {
    let temp = TempSupport::new("step-17");
    drop(Store::open(&temp.path, &through(16), &OPTIONS, temp.keys()).unwrap());
    {
        // One challenge a record consumed and one still waiting. Foreign keys are off for this
        // connection, so the record it names needn't exist.
        let conn = temp.raw();
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        conn.execute(
            "INSERT INTO presence_challenges (challenge, decision_fingerprint, issued_at,
                expires_at, consumed_by_chain_id, consumed_by_seq)
             VALUES ('fake-consumed', ?1, ?2, ?3, 1, 1), ('fake-waiting', ?1, ?2, ?3, NULL, NULL)",
            rusqlite::params!["0".repeat(64), NOW_MS, NOW_MS + 120_000],
        )
        .unwrap();
    }
    let before = rows(&temp.raw(), "presence_challenges");
    drop(Store::open(&temp.path, &through(17), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    let expected: Vec<String> = before
        .iter()
        .map(|row| format!("{row}|Null|Null"))
        .collect();
    assert_eq!(rows(&conn, "presence_challenges"), expected);
    for refused in [
        "UPDATE presence_challenges SET consumed_at = 1 WHERE challenge = 'fake-consumed'",
        "UPDATE presence_challenges SET run_id = 'run_fake' WHERE challenge = 'fake-consumed'",
    ] {
        let error = conn.execute(refused, []).unwrap_err().to_string();
        assert!(
            error.contains("CHECK constraint failed"),
            "{refused}: {error}"
        );
    }
    conn.execute(
        "UPDATE presence_challenges SET consumed_at = ?1, run_id = 'run_fake'
         WHERE challenge = 'fake-waiting'",
        [NOW_MS + 1],
    )
    .unwrap();
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v16-{NOW_MS}.db")]);
}

/// Version 18 to version 19: every schedule keeps its values and gains `position`, null, as a
/// schedule stored apart from its file has. Afterwards two schedules of one command that aren't
/// removed never share a position, a removed one gives its position up, and none is negative.
#[test]
fn the_schedule_position_step_keeps_every_schedule() {
    let temp = TempSupport::new("step-19");
    drop(Store::open(&temp.path, &through(18), &OPTIONS, temp.keys()).unwrap());
    let insert = |conn: &Connection, id: &str, state: &str, position: Option<i64>| {
        let columns = if position.is_some() { ", position" } else { "" };
        let value = if position.is_some() { ", ?4" } else { "" };
        let sql = format!(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                pause_reason, proposed_by, active_from_at, cursor_due_at, created_at,
                updated_at{columns})
             VALUES (?1, ?2, 1, '{{}}', ?3, NULL, NULL, 0, 0, 0, 0{value})"
        );
        match position {
            Some(position) => conn.execute(&sql, rusqlite::params![id, ID, state, position]),
            None => conn.execute(&sql, rusqlite::params![id, ID, state]),
        }
    };
    insert(&temp.raw(), "sch_before", "enabled", None).unwrap();
    let before = rows(&temp.raw(), "schedules");
    drop(Store::open(&temp.path, &through(19), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    let expected: Vec<String> = before.iter().map(|row| format!("{row}|Null")).collect();
    assert_eq!(rows(&conn, "schedules"), expected);
    insert(&conn, "sch_first", "enabled", Some(0)).unwrap();
    insert(&conn, "sch_removed", "removed", Some(1)).unwrap();
    insert(&conn, "sch_second", "paused", Some(1)).unwrap();
    for (id, state, position, failure) in [
        ("sch_again", "enabled", 0, "UNIQUE constraint failed"),
        ("sch_negative", "enabled", -1, "CHECK constraint failed"),
    ] {
        let error = insert(&conn, id, state, Some(position))
            .unwrap_err()
            .to_string();
        assert!(error.contains(failure), "{id}: {error}");
    }
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v18-{NOW_MS}.db")]);
}

/// Version 19 to version 20: one pending `schedule_moves` row for each command with a schedule
/// stored apart from its file that isn't removed, and none for a removed one, one its file holds
/// or a command with none. The constraints hold a settled row to its reason and instant, and a
/// row of `schedule_moves_left` to a schedule and a move. Every schedule keeps its values.
#[test]
fn the_schedule_move_step_names_each_command_with_a_schedule_apart_once() {
    let temp = TempSupport::new("step-20");
    drop(Store::open(&temp.path, &through(19), &OPTIONS, temp.keys()).unwrap());
    let other = "7f2e1d5c-3b4a-4e6f-9c8d-0b1a2f3e4d5c";
    let filed = "0d0e0a0d-0000-4000-8000-000000000000";
    let insert =
        |conn: &Connection, id: &str, command: &str, state: &str, position: Option<i64>| {
            conn.execute(
                "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at,
                position)
             VALUES (?1, ?2, 1, '{}', ?3, NULL, NULL, 0, 0, 0, 0, ?4)",
                rusqlite::params![id, command, state, position],
            )
            .unwrap();
        };
    let raw = temp.raw();
    insert(&raw, "sch_enabled", ID, "enabled", None);
    insert(&raw, "sch_paused", ID, "paused", None);
    insert(&raw, "sch_removed", other, "removed", None);
    insert(&raw, "sch_proposed", other, "proposed", None);
    insert(&raw, "sch_filed", filed, "enabled", Some(0));
    drop(raw);
    let before = rows(&temp.raw(), "schedules");
    drop(Store::open(&temp.path, &through(20), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    assert_eq!(rows(&conn, "schedules"), before);
    let mut pending = rows(&conn, "schedule_moves");
    pending.sort();
    assert_eq!(
        pending,
        [
            format!("Text(\"{ID}\")|Text(\"pending\")|Null|Null"),
            format!("Text(\"{other}\")|Text(\"pending\")|Null|Null"),
        ]
    );
    for (sql, failure) in [
        (
            "UPDATE schedule_moves SET state = 'written' WHERE command_id = ?1",
            "CHECK constraint failed",
        ),
        (
            "UPDATE schedule_moves SET state = 'not_written', settled_at = 1 WHERE command_id = ?1",
            "CHECK constraint failed",
        ),
        (
            "UPDATE schedule_moves SET state = 'not_written', reason = 'lost', settled_at = 1
             WHERE command_id = ?1",
            "CHECK constraint failed",
        ),
        (
            "UPDATE schedule_moves SET reason = 'missing' WHERE command_id = ?1",
            "CHECK constraint failed",
        ),
    ] {
        let error = conn.execute(sql, [ID]).unwrap_err().to_string();
        assert!(error.contains(failure), "{sql}: {error}");
    }
    conn.execute(
        "UPDATE schedule_moves SET state = 'not_written', reason = 'missing', settled_at = 1
         WHERE command_id = ?1",
        [ID],
    )
    .unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    conn.execute(
        "INSERT INTO schedule_moves_left (schedule_id, command_id) VALUES ('sch_enabled', ?1)",
        [ID],
    )
    .unwrap();
    for (schedule, command) in [("sch_gone", ID), ("sch_paused", filed)] {
        let error = conn
            .execute(
                "INSERT INTO schedule_moves_left (schedule_id, command_id) VALUES (?1, ?2)",
                [schedule, command],
            )
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("FOREIGN KEY constraint failed"),
            "{schedule}: {error}"
        );
    }
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v19-{NOW_MS}.db")]);
}

/// Version 20 to version 21: one pending `raycast_moves` row for each command the Raycast
/// manifest names, once however many shims it has; a row of another target names nothing.
/// Afterwards a settled row says how, a written one names its revision, and a pending one has no
/// time.
#[test]
fn the_raycast_move_step_names_each_exported_command_once() {
    let temp = TempSupport::new("step-21");
    drop(Store::open(&temp.path, &through(20), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = temp.raw();
        for (path, command, target) in [
            ("/x/overcoil-a-1.sh", "a", "raycast"),
            ("/y/overcoil-a-2.sh", "a", "raycast"),
            ("/x/overcoil-b-1.sh", "b", "raycast"),
            ("/x/other-c.sh", "c", "other"),
        ] {
            conn.execute(
                "INSERT INTO raycast_exports (path, command_id, target, schema_digest,
                    metadata_revision, generated_hash, generated_at)
                 VALUES (?1, ?2, ?3, 's', 'm', ?4, 0)",
                rusqlite::params![path, command, target, "0".repeat(64)],
            )
            .unwrap();
        }
    }
    let exports = rows(&temp.raw(), "raycast_exports");
    drop(Store::open(&temp.path, &through(21), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    assert_eq!(rows(&conn, "raycast_exports"), exports);
    assert_eq!(
        rows(&conn, "raycast_moves"),
        [
            "Text(\"a\")|Text(\"pending\")|Null|Null|Null",
            "Text(\"b\")|Text(\"pending\")|Null|Null|Null",
        ]
    );
    for refused in [
        "UPDATE raycast_moves SET state = 'written', settled_at = 1 WHERE command_id = 'a'",
        "UPDATE raycast_moves SET state = 'not_written', settled_at = 1 WHERE command_id = 'a'",
        "UPDATE raycast_moves SET state = 'listed' WHERE command_id = 'a'",
        "UPDATE raycast_moves SET reason = 'missing' WHERE command_id = 'a'",
        "UPDATE raycast_moves SET revision = 'short' WHERE command_id = 'a'",
    ] {
        let error = conn.execute(refused, []).unwrap_err().to_string();
        assert!(
            error.contains("CHECK constraint failed"),
            "{refused}: {error}"
        );
    }
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v20-{NOW_MS}.db")]);

    // A store with no export moves nothing.
    let fresh = TempSupport::new("step-21-fresh");
    drop(Store::open(&fresh.path, &through(21), &OPTIONS, fresh.keys()).unwrap());
    assert!(rows(&fresh.raw(), "raycast_moves").is_empty());
}

/// Version 21 to version 22: every `client_requests` row keeps its values, the kinds
/// `register_root` and `retention` are admitted, and an unknown kind is still refused.
#[test]
fn the_request_kinds_step_keeps_every_request_and_admits_two_more_kinds() {
    let temp = TempSupport::new("step-22");
    drop(Store::open(&temp.path, &through(21), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = temp.raw();
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, 'local', 'cli', 'Local', 'test', '{}', zeroblob(32), ?2)",
            rusqlite::params![PRINCIPAL, NOW_MS],
        )
        .unwrap();
        for (id, kind, state, ended, note) in [
            ("req_a", "state_reset", "pending", None, None),
            (
                "req_b",
                "artifact",
                "declined",
                Some(NOW_MS + 5),
                Some("not now"),
            ),
        ] {
            conn.execute(
                "INSERT INTO client_requests (request_id, principal_id, kind, decision_json,
                    state, created_at, expires_at, ended_at, note)
                 VALUES (?1, ?2, ?3, '{}', ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![id, PRINCIPAL, kind, state, NOW_MS, NOW_MS + 10, ended, note],
            )
            .unwrap();
        }
    }
    let requests = rows(&temp.raw(), "client_requests");
    drop(Store::open(&temp.path, &through(22), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    assert_eq!(rows(&conn, "client_requests"), requests);
    for (id, kind) in [("req_c", "register_root"), ("req_d", "retention")] {
        conn.execute(
            "INSERT INTO client_requests (request_id, principal_id, kind, decision_json, state,
                created_at, expires_at)
             VALUES (?1, ?2, ?3, '{}', 'pending', ?4, ?5)",
            rusqlite::params![id, PRINCIPAL, kind, NOW_MS, NOW_MS + 10],
        )
        .unwrap();
    }
    let error = conn
        .execute(
            "INSERT INTO client_requests (request_id, principal_id, kind, decision_json, state,
                created_at, expires_at)
             VALUES ('req_e', ?1, 'approve', '{}', 'pending', ?2, ?3)",
            rusqlite::params![PRINCIPAL, NOW_MS, NOW_MS + 10],
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("CHECK constraint failed"), "{error}");
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v21-{NOW_MS}.db")]);
}

/// Version 22 to version 23: every `principals` row keeps its values and the rows that name a
/// principal still find it, the kind `stream_deck` is admitted and an unknown kind is still
/// refused, and `key_records` holds one row per command ID.
#[test]
fn the_stream_deck_step_keeps_every_principal_and_adds_key_records() {
    let temp = TempSupport::new("step-23");
    drop(Store::open(&temp.path, &through(22), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = temp.raw();
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, 'raycast', 'raycast', 'Raycast', 'test', '{\"a\":1}', zeroblob(32), ?2)",
            rusqlite::params![PRINCIPAL, NOW_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO client_requests (request_id, principal_id, kind, decision_json, state,
                created_at, expires_at)
             VALUES ('req_a', ?1, 'state_reset', '{}', 'pending', ?2, ?3)",
            rusqlite::params![PRINCIPAL, NOW_MS, NOW_MS + 10],
        )
        .unwrap();
    }
    let principals = rows(&temp.raw(), "principals");
    let requests = rows(&temp.raw(), "client_requests");
    drop(Store::open(&temp.path, &through(23), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    assert_eq!(rows(&conn, "principals"), principals);
    assert_eq!(rows(&conn, "client_requests"), requests);
    let orphans: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(orphans, 0, "every row still names a principal");
    let indexed: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'principals_by_name'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 1);
    let insert = |id: &str, kind: &str| {
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, ?1, ?2, 'Client', 'test', '{}', zeroblob(32), ?3)",
            rusqlite::params![id, kind, NOW_MS],
        )
    };
    insert("prn_deck", "stream_deck").unwrap();
    let error = insert("prn_other", "keyboard").unwrap_err().to_string();
    assert!(error.contains("CHECK constraint failed"), "{error}");

    let record = |id: &str| {
        conn.execute(
            "INSERT INTO key_records (command_id, principal_id, recorded_at) VALUES (?1, 'prn_deck', ?2)",
            rusqlite::params![id, NOW_MS],
        )
    };
    record("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d").unwrap();
    let error = record("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d")
        .unwrap_err()
        .to_string();
    assert!(error.contains("UNIQUE constraint failed"), "{error}");
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v22-{NOW_MS}.db")]);
}

/// Version 23 to version 24: every `client_requests` row keeps its values, with no failures, the
/// kind `secret_import` is admitted and only a decided one keeps failures, and an unknown kind is
/// still refused.
#[test]
fn the_secret_import_step_keeps_every_request_and_admits_the_kind() {
    let temp = TempSupport::new("step-24");
    drop(Store::open(&temp.path, &through(23), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = temp.raw();
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, 'local', 'cli', 'Local', 'test', '{}', zeroblob(32), ?2)",
            rusqlite::params![PRINCIPAL, NOW_MS],
        )
        .unwrap();
        for (id, kind, state, ended, note) in [
            ("req_a", "retention", "pending", None, None),
            (
                "req_b",
                "register_root",
                "declined",
                Some(NOW_MS + 5),
                Some("not now"),
            ),
        ] {
            conn.execute(
                "INSERT INTO client_requests (request_id, principal_id, kind, decision_json,
                    state, created_at, expires_at, ended_at, note)
                 VALUES (?1, ?2, ?3, '{}', ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![id, PRINCIPAL, kind, state, NOW_MS, NOW_MS + 10, ended, note],
            )
            .unwrap();
        }
    }
    let requests = rows(&temp.raw(), "client_requests");
    drop(Store::open(&temp.path, &through(24), &OPTIONS, temp.keys()).unwrap());
    let conn = temp.raw();
    let kept: Vec<String> = requests.iter().map(|row| format!("{row}|Null")).collect();
    assert_eq!(rows(&conn, "client_requests"), kept);
    conn.execute(
        "INSERT INTO client_requests (request_id, principal_id, kind, decision_json, state,
            created_at, expires_at)
         VALUES ('req_c', ?1, 'secret_import', '{}', 'pending', ?2, ?3)",
        rusqlite::params![PRINCIPAL, NOW_MS, NOW_MS + 10],
    )
    .unwrap();
    // Only a decided import keeps its failures.
    let early = conn
        .execute(
            "UPDATE client_requests SET failures_json = '[]' WHERE request_id = 'req_c'",
            [],
        )
        .unwrap_err()
        .to_string();
    assert!(early.contains("CHECK constraint failed"), "{early}");
    conn.execute(
        "UPDATE client_requests SET state = 'decided', ended_at = ?1, failures_json = '[]'
         WHERE request_id = 'req_c'",
        [NOW_MS + 1],
    )
    .unwrap();
    let other = conn
        .execute(
            "UPDATE client_requests SET failures_json = '[]' WHERE request_id = 'req_b'",
            [],
        )
        .unwrap_err()
        .to_string();
    assert!(other.contains("CHECK constraint failed"), "{other}");
    let error = conn
        .execute(
            "INSERT INTO client_requests (request_id, principal_id, kind, decision_json, state,
                created_at, expires_at)
             VALUES ('req_d', ?1, 'secret_value', '{}', 'pending', ?2, ?3)",
            rusqlite::params![PRINCIPAL, NOW_MS, NOW_MS + 10],
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("CHECK constraint failed"), "{error}");
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v23-{NOW_MS}.db")]);
}

/// Version 24 to version 25: every run keeps every value and gains `title`, the title of a
/// catalogue entry that holds the run's command at the run's revision, and null where no entry
/// does: one at another revision, or none at all. The column admits a title afterwards and never
/// an empty one.
#[test]
fn the_run_title_step_takes_each_title_the_catalogue_holds_at_the_runs_revision() {
    let temp = TempSupport::new("step-25");
    drop(Store::open(&temp.path, &through(24), &OPTIONS, temp.keys()).unwrap());
    let root = "root_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let other_id = "5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d";
    let current = "c".repeat(64);
    let earlier = "e".repeat(64);
    let at_current = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let at_earlier = "run_01j8x3n1b3c5d7e9f1g3h5j7m2";
    let removed = "run_01j8x3n1b3c5d7e9f1g3h5j7m3";
    {
        let conn = writer(&temp);
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, 'local', 'cli', 'Local', 'test', '{}', zeroblob(32), ?2)",
            rusqlite::params![PRINCIPAL, NOW_MS],
        )
        .unwrap();
        // The catalogue holds the command at its current revision, and a file with no title,
        // whose identity no run shares.
        for (path, id, revision, title) in [
            ("report.md", ID, current.as_str(), Some("Weekly report")),
            ("broken.md", "", earlier.as_str(), None),
        ] {
            conn.execute(
                "INSERT INTO catalogue_entries (root_id, path, command_id, name, catalogue_state,
                    full_file_revision, title, tags_json, diagnostics_json, observed_at)
                 VALUES (?1, ?2, NULLIF(?3, ''), 'report', 'valid', ?4, ?5, '[]', '[]', ?6)",
                rusqlite::params![root, path, id, revision, title, NOW_MS],
            )
            .unwrap();
        }
        for (run_id, command_id, revision) in [
            (at_current, ID, current.as_str()),
            (at_earlier, ID, earlier.as_str()),
            (removed, other_id, current.as_str()),
        ] {
            conn.execute(
                "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                    principal_id, state, requested_at, ended_at, full_file_revision,
                    executable_digest, schema_digest, inputs_json, last_output_seq)
                 VALUES (?1, ?2, ?3, 'report.md', 'report', 'principal', ?4, 'succeeded', ?5,
                    ?5, ?6, ?6, ?6, '{}', 0)",
                rusqlite::params![run_id, command_id, root, PRINCIPAL, NOW_MS, revision],
            )
            .unwrap();
        }
    }
    let before = rows_by_rowid(&temp.raw(), "runs");
    drop(Store::open(&temp.path, &through(25), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let titled: Vec<String> = before
        .iter()
        .zip([r#"Text("Weekly report")"#, "Null", "Null"])
        .map(|(row, title)| format!("{row}|{title}"))
        .collect();
    assert_eq!(rows_by_rowid(&conn, "runs"), titled);
    conn.execute(
        "UPDATE runs SET title = 'Report' WHERE run_id = ?1",
        [at_earlier],
    )
    .unwrap();
    let empty = conn
        .execute("UPDATE runs SET title = '' WHERE run_id = ?1", [removed])
        .unwrap_err()
        .to_string();
    assert!(empty.contains("CHECK constraint failed"), "{empty}");
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v24-{NOW_MS}.db")]);
}

/// Version 25 to version 26: the problem log, empty, beside every run and occurrence, which keep
/// every value. A row points at a run for a run's problem and at an occurrence for an
/// occurrence's, holds an error object only for a refused decision, and is resolved once, by a
/// cause its kind admits.
#[test]
fn the_problem_log_step_adds_an_empty_log_and_keeps_every_run_and_occurrence() {
    let temp = TempSupport::new("step-26");
    drop(Store::open(&temp.path, &through(25), &OPTIONS, temp.keys()).unwrap());
    let schedule = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let run = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES ('{schedule}', '{ID}', 1, '{{}}', 'enabled', NULL, {NOW_MS}, {NOW_MS},
                {NOW_MS}, {NOW_MS});
             INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                schedule_id, state, requested_at, ended_at, full_file_revision,
                executable_digest, schema_digest, inputs_json, rejection_json, last_output_seq)
             VALUES ('{run}', '{ID}', 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one',
                'schedule', '{schedule}', 'rejected', {NOW_MS}, {NOW_MS}, '{rev}', '{rev}',
                '{rev}', '{{}}', '{{\"code\":\"not_approved\"}}', 0);
             INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES ('{schedule}', 1, {NOW_MS}, 'blocked', 'not_approved', '{run}', {NOW_MS});",
            rev = "b".repeat(64),
        ))
        .unwrap();
    }
    let runs = rows(&temp.raw(), "runs");
    let occurrences = rows(&temp.raw(), "occurrences");
    drop(Store::open(&temp.path, &through(26), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    assert_eq!(rows(&conn, "runs"), runs);
    assert_eq!(rows(&conn, "occurrences"), occurrences);
    assert!(rows(&conn, "problems").is_empty());
    let insert = |values: &str| {
        conn.execute(
            &format!(
                "INSERT INTO problems (problem_id, kind, recorded_at, command_id, run_id,
                    schedule_id, revision, due_at, decision, stage, error_json, resolved_at,
                    resolved_by)
                 VALUES ({values})"
            ),
            [],
        )
    };
    let refused = r#"'decision.admit', 'decision', '{"code":"presence_required"}'"#;
    let occurrence = format!("'{schedule}', 1, {NOW_MS}");
    insert(&format!(
        "'prb_1', 'run_rejected', {NOW_MS}, '{ID}', '{run}', NULL, NULL, NULL, NULL, NULL, NULL,
            {NOW_MS}, 'later_success'"
    ))
    .unwrap();
    insert(&format!(
        "'prb_2', 'occurrence_blocked', {NOW_MS}, '{ID}', NULL, {occurrence}, NULL, NULL, NULL,
            NULL, NULL"
    ))
    .unwrap();
    insert(&format!(
        "'prb_3', 'decision_refused', {NOW_MS}, NULL, NULL, NULL, NULL, NULL, {refused}, NULL,
            NULL"
    ))
    .unwrap();
    for (name, values, failure) in [
        (
            "a second problem of one run",
            format!(
                "'prb_4', 'run_failed', {NOW_MS}, '{ID}', '{run}', NULL, NULL, NULL, NULL, NULL,
                    NULL, NULL, NULL"
            ),
            "UNIQUE constraint failed",
        ),
        (
            "a run's problem without its run",
            format!(
                "'prb_5', 'run_failed', {NOW_MS}, '{ID}', NULL, NULL, NULL, NULL, NULL, NULL,
                    NULL, NULL, NULL"
            ),
            "CHECK constraint failed",
        ),
        (
            "an occurrence's problem naming its run",
            format!(
                "'prb_6', 'occurrence_blocked', {NOW_MS}, '{ID}', '{run}', {occurrence}, NULL,
                    NULL, NULL, NULL, NULL"
            ),
            "CHECK constraint failed",
        ),
        (
            "a refused decision resolved by a later success",
            format!(
                "'prb_7', 'decision_refused', {NOW_MS}, NULL, NULL, NULL, NULL, NULL, {refused},
                    {NOW_MS}, 'later_success'"
            ),
            "CHECK constraint failed",
        ),
        (
            "a run's problem resolved as decided",
            format!(
                "'prb_8', 'run_failed', {NOW_MS}, '{ID}', NULL, NULL, NULL, NULL, NULL, NULL,
                    NULL, {NOW_MS}, 'decided'"
            ),
            "CHECK constraint failed",
        ),
        (
            "a resolution before the problem",
            format!(
                "'prb_9', 'decision_refused', {NOW_MS}, NULL, NULL, NULL, NULL, NULL, {refused},
                    {NOW_MS} - 1, 'decided'"
            ),
            "CHECK constraint failed",
        ),
        (
            "an error object that isn't JSON",
            format!(
                "'prb_10', 'decision_refused', {NOW_MS}, NULL, NULL, NULL, NULL, NULL,
                    'decision.admit', 'decision', 'not json', NULL, NULL"
            ),
            "CHECK constraint failed",
        ),
        (
            "a run's problem about no command",
            format!(
                "'prb_11', 'run_failed', {NOW_MS}, NULL, 'run_absent', NULL, NULL, NULL, NULL,
                    NULL, NULL, NULL, NULL"
            ),
            "constraint failed",
        ),
    ] {
        let error = insert(&values).unwrap_err().to_string();
        assert!(error.contains(failure), "{name}: {error}");
    }
    drop(conn);
    assert_eq!(temp.backup_names(), [format!("overcoil-v25-{NOW_MS}.db")]);
}

/// Version 26 to version 27: `setting_lines`, empty, beside a problem log that keeps every row.
/// A row holds a line with no proposal, or a proposal with every column of its own, a decision
/// time exactly when the person answered it and a note only on a decline.
#[test]
fn the_setting_lines_step_adds_empty_lines_and_keeps_every_problem() {
    let temp = TempSupport::new("step-27");
    drop(Store::open(&temp.path, &through(26), &OPTIONS, temp.keys()).unwrap());
    {
        let conn = writer(&temp);
        conn.execute_batch(&format!(
            "INSERT INTO problems (problem_id, kind, recorded_at, command_id, decision, stage,
                error_json)
             VALUES ('prb_1', 'decision_refused', {NOW_MS}, '{ID}', 'decision.admit', 'decision',
                '{{\"code\":\"presence_required\"}}');"
        ))
        .unwrap();
    }
    let problems = rows(&temp.raw(), "problems");
    drop(Store::open(&temp.path, &through(27), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    assert_eq!(rows(&conn, "problems"), problems);
    assert!(rows(&conn, "setting_lines").is_empty());
    let insert = |values: &str| {
        conn.execute(
            &format!(
                "INSERT INTO setting_lines (key, scope_kind, scope_name, line_json, state,
                    page_id, asked_json, in_force_json, read_number, read_at, decided_at, note)
                 VALUES ({values})"
            ),
            [],
        )
    };
    let page = "'set_01j8x3n1b3c5d7e9f1g3h5j7k9'";
    insert("'confirmations.lifetime_seconds', 'global', '', '200', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL").unwrap();
    insert(&format!(
        "'retention.run_payload_age_days', 'global', '', '7', 'declined', {page}, '7', '30', 1,
            {NOW_MS}, {NOW_MS}, 'keep a month'"
    ))
    .unwrap();
    for (name, values) in [
        (
            "a global scope with a name",
            "'presence.secrets', 'global', 'x', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"
                .to_owned(),
        ),
        (
            "a proposal missing its page",
            format!(
                "'presence.secrets', 'global', '', 'false', 'pending', NULL, 'false', 'true', 1,
                    {NOW_MS}, NULL, NULL"
            ),
        ),
        (
            "a pending proposal with a decision time",
            format!(
                "'presence.secrets', 'global', '', 'false', 'pending', {page}, 'false', 'true',
                    1, {NOW_MS}, {NOW_MS}, NULL"
            ),
        ),
        (
            "a note on an approval",
            format!(
                "'presence.secrets', 'global', '', 'false', 'approved', {page}, 'false', 'true',
                    1, {NOW_MS}, {NOW_MS}, 'yes'"
            ),
        ),
        (
            "a line that isn't JSON",
            "'presence.secrets', 'global', '', 'not json', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"
                .to_owned(),
        ),
    ] {
        let refused = insert(&values).unwrap_err().to_string();
        assert!(refused.contains("CHECK constraint failed"), "{name}: {refused}");
    }
    assert_eq!(rows(&conn, "setting_lines").len(), 2);
}

/// Opening says what it did to the schema: a fresh store is created, an older one is migrated
/// from the version it was at, and one at the runtime's version is current. The runtime log
/// records the first two.
#[test]
fn opening_says_whether_it_created_migrated_or_found_the_store_current() {
    use overcoil_store::open::Opened;
    let temp = TempSupport::new("opened-created");
    let store = Store::open(&temp.path, &through(25), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.opened(), Opened::Created);
    drop(store);
    let store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.opened(), Opened::Migrated { from: 25 });
    drop(store);
    let store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.opened(), Opened::Current);
}

/// Version 27, the one release 0.10.3 ships, to version 28: the unsigned output paths stay under
/// `legacy_output_folders`, every request and setting line keeps every value, a step that fails
/// late leaves version 27 whole, and a runtime at version 27 refuses the migrated store.
#[test]
fn output_folder_step_preserves_legacy_rows_and_rolls_back_a_late_failure() {
    use overcoil_store::migrations::Migration;
    use overcoil_store::open::OpenError;
    let previous = through(27);
    for fail in [true, false] {
        let temp = TempSupport::new(if fail {
            "output-rollback"
        } else {
            "output-upgrade"
        });
        drop(Store::open(&temp.path, &previous, &OPTIONS, temp.keys()).unwrap());
        let conn = writer(&temp);
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES (?1, 'local', 'cli', 'Local', 'test', '{}', zeroblob(32), ?2)",
            rusqlite::params![PRINCIPAL, NOW_MS],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO output_folders VALUES ('/fixture/Reports',1), ('/fixture/Other',2);
             INSERT INTO setting_lines (key,scope_kind,scope_name,line_json,state,page_id,
                asked_json,in_force_json,read_number,read_at,decided_at,note)
             VALUES ('registered','folder','Work','false','pending','set_1','false','true',4,2,NULL,NULL),
                ('registered','folder','Old','false','declined','set_2','false','true',3,1,2,'keep it');"
        ).unwrap();
        conn.execute(
            "INSERT INTO client_requests VALUES
                ('req_a',?1,'register_root','{}','pending',1,7,NULL,NULL,NULL),
                ('req_b',?1,'secret_import','{}','decided',1,7,3,NULL,'[]'),
                ('req_c',?1,'retention','{}','declined',1,7,4,'no',NULL)",
            [PRINCIPAL],
        )
        .unwrap();
        let legacy = rows(&conn, "output_folders");
        let requests = rows(&conn, "client_requests");
        let lines = rows(&conn, "setting_lines");
        drop(conn);

        let mut steps: Vec<Migration> = through(28).steps().to_vec();
        if fail {
            let last = steps.last_mut().unwrap();
            last.sql
                .to_mut()
                .push_str("INSERT INTO setting_lines (key) VALUES (NULL);");
        }
        let migrations = Migrations::new(steps).unwrap();
        let opened = Store::open(&temp.path, &migrations, &OPTIONS, temp.keys());
        if fail {
            assert!(matches!(
                opened,
                Err(OpenError::MigrationFailed {
                    from: 27,
                    step: 28,
                    ..
                })
            ));
        } else {
            drop(opened.unwrap());
        }
        let backups = temp.backup_names();
        assert_eq!(backups, [format!("overcoil-v27-{NOW_MS}.db")]);
        let backup = Connection::open(temp.backups().join(&backups[0])).unwrap();
        assert_eq!(rows(&backup, "output_folders"), legacy);
        assert_eq!(rows(&backup, "client_requests"), requests);
        assert_eq!(rows(&backup, "setting_lines"), lines);

        let conn = writer(&temp);
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, if fail { 27 } else { 28 });
        assert_eq!(rows(&conn, "client_requests"), requests);
        assert_eq!(rows(&conn, "setting_lines"), lines);
        assert_eq!(
            rows(
                &conn,
                if fail {
                    "output_folders"
                } else {
                    "legacy_output_folders"
                }
            ),
            legacy
        );
        let new_line = conn.execute(
            "INSERT INTO setting_lines (key,scope_kind,scope_name,line_json)
             VALUES ('registered','output_folder','Reports','false')",
            [],
        );
        let new_request = conn.execute(
            "INSERT INTO client_requests VALUES
              ('req_d',?1,'register_output_folder','{}','pending',1,7,NULL,NULL,NULL)",
            [PRINCIPAL],
        );
        assert_eq!(new_line.is_ok(), !fail);
        assert_eq!(new_request.is_ok(), !fail);
        assert!(
            conn.execute(
                "INSERT INTO client_requests VALUES
              ('req_e',?1,'remove_output_folder','{}','pending',1,7,NULL,NULL,NULL)",
                [PRINCIPAL]
            )
            .is_err()
        );
        let violations: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
        drop(conn);
        let reopen = Store::open(&temp.path, &previous, &OPTIONS, temp.keys());
        if fail {
            drop(reopen.unwrap());
        } else {
            assert!(matches!(
                reopen,
                Err(OpenError::VersionUnsupported {
                    found: 28,
                    supported: 27,
                    ..
                })
            ));
        }
    }
}

/// A signed chain written before the step keeps every byte of every record through it, still
/// verifies against the key and head it had, and takes an output registration after it. The
/// chain is the contract's own, whose codes no build under test computed, and its legacy output
/// path registers nothing.
#[test]
fn a_signed_chain_from_before_the_output_step_keeps_its_bytes_and_verifies() {
    use overcoil_store::base64;
    use overcoil_store::chain::Integrity;
    use overcoil_store::keys::KeyItem;

    let manifest = overcoil_fixtures::Manifest::load("policy", "chain").unwrap();
    let chain = &manifest.document["chains"]["signed"];
    let records = chain["records"].as_array().unwrap();
    let temp = TempSupport::new("output-chain");
    drop(Store::open(&temp.path, &through(27), &OPTIONS, temp.keys()).unwrap());
    let key = manifest.document["key"]["value"].as_str().unwrap();
    temp.memory
        .set(KeyItem::Key, &base64::decode_url(key).unwrap());
    temp.memory.set(
        KeyItem::Head,
        &overcoil_format::canonical_json(&chain["head"]),
    );
    let conn = writer(&temp);
    conn.execute_batch(
        "INSERT INTO policy_chains (started_at) VALUES (1);
         INSERT INTO output_folders VALUES ('/fixture/Reports', 1);",
    )
    .unwrap();
    for record in records {
        conn.execute(
            "INSERT INTO policy_records (chain_id, seq, record_hash, record_json)
             VALUES (1, ?1, ?2, ?3)",
            rusqlite::params![
                record["seq"].as_i64().unwrap(),
                overcoil_store::chain::record_hash(record),
                String::from_utf8(overcoil_format::canonical_json(record)).unwrap(),
            ],
        )
        .unwrap();
    }
    let before = rows(&conn, "policy_records");
    assert_eq!(before.len(), records.len());
    drop(conn);
    let writes = temp.memory.writes();

    let mut store = Store::open(&temp.path, &through(28), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(rows(&temp.raw(), "policy_records"), before);
    assert_eq!(temp.memory.writes(), writes, "no keychain write");
    assert!(
        store
            .registered_output_folders()
            .unwrap()
            .history()
            .is_empty(),
        "a legacy path is no registration"
    );

    let new = support::output_folder("Reports", "/fixture/Reports", 'a', '1');
    support::register_output(&mut store, "challenge", new);
    drop(store);
    let mut store = Store::open(&temp.path, &through(28), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(
        store
            .registered_output_folders()
            .unwrap()
            .in_force()
            .count(),
        1
    );
    assert_eq!(
        rows(&temp.raw(), "policy_records")[..before.len()],
        before[..]
    );
}

/// Version 28 to version 29: a schedule keeps every value, and none is said to have run without
/// approval.
#[test]
fn the_version_a_schedule_runs_on_is_unknown_for_every_earlier_row() {
    let temp = TempSupport::new("eligible-digest");
    drop(Store::open(&temp.path, &through(28), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    conn.execute(
        "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
            pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at,
            position)
         VALUES ('sch_01j8x3n1b3c5d7e9f1g3h5j7k9', '4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d', 3,
            '{}', 'paused', 'person', NULL, 1, 2, 3, 4, 0)",
        [],
    )
    .unwrap();
    let before = rows(&conn, "schedules");
    drop(conn);
    drop(Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap());
    let conn = writer(&temp);
    let digest: Option<String> = conn
        .query_row("SELECT eligible_digest FROM schedules", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(digest, None);
    conn.execute_batch("ALTER TABLE schedules DROP COLUMN eligible_digest")
        .unwrap();
    assert_eq!(rows(&conn, "schedules"), before);
}
