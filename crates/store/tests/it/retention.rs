//! The retention job's transaction through a real store: every case of
//! `spec/storage/fixtures/retention.json` built from the DDL and swept at the case's instant,
//! with the tables whose rows the job deleted compared against the case; repair packages past
//! the age limit; unconsumed presence challenges past their lifetime; source revisions and each
//! protection that keeps their bytes, and no revision touched in lockdown; batches of at most
//! [`BATCH_RUNS`] runs; and the commit before `retention.after_mark`.

use crate::support;

use std::collections::BTreeMap;

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::ops::ClientKind;
use overcoil_store::artifacts::RetentionPoint;
use overcoil_store::chain::{Integrity, StoreError};
use overcoil_store::keys::KeyItem;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::RetentionSettings;
use overcoil_store::policy::{Admission, Payload};
use overcoil_store::retention::{
    BATCH_RUNS, Candidate, CommandLimits, DEDUP_WINDOW_MS, Loosened, PreviewLimits,
    RetentionPreview, RetentionUsage, RunLimits, losing_payloads, preview_limits,
};
use overcoil_store::runs::PrincipalRow;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const COMMAND: &str = "8730cfc7-f70a-4e48-b37f-bff7d321c5e0";

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub fn with_principal(name: &str) -> (TempSupport, Store) {
        let temp = TempSupport::new(name);
        let mut store = open(&temp);
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PRINCIPAL.to_owned(),
                name: "local".to_owned(),
                kind: ClientKind::Cli,
                display_name: "Local".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [7; 32],
                created_at: 0,
            })
            .unwrap();
        (temp, store)
    }

    /// A run row as a finish would leave it, with one output chunk of `bytes` and a result, and
    /// a dispatch-free record the job must never delete.
    pub fn run(
        raw: &Connection,
        run_id: &str,
        command_id: &str,
        state: &str,
        ended: Option<i64>,
        bytes: u64,
    ) {
        raw.execute(
            "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by, principal_id,
                state, requested_at, ended_at, full_file_revision, executable_digest,
                schema_digest, inputs_json, stdout_captured_bytes, stdout_total_bytes,
                stdout_truncated, last_output_seq, rejection_json)
             VALUES (?1, ?2, 'root_x', 'x.md', 'x', 'principal', ?3, ?4, 0, ?5, 'rev', 'digest',
                'schema', '{}', ?6, ?6, 0, ?7, ?8)",
            params![
                run_id,
                command_id,
                PRINCIPAL,
                state,
                ended,
                bytes as i64,
                i64::from(bytes > 0),
                (state == "rejected").then_some("{}"),
            ],
        )
        .unwrap();
        if bytes > 0 {
            raw.execute(
                "INSERT INTO output_chunks (run_id, seq, stream, kind, offset, length, data,
                    redacted, captured_at) VALUES (?1, 1, 'stdout', 'data', 0, ?2, ?3, 0, 0)",
                params![run_id, bytes as i64, vec![b'x'; bytes as usize]],
            )
            .unwrap();
        }
        raw.execute(
            "INSERT INTO run_results (run_id, result_json, diagnostics_json, read_at)
             VALUES (?1, '{\"status\":\"complete\"}', '[]', 0)",
            [run_id],
        )
        .unwrap();
    }

    /// The row count of every table, so a case can say which lost rows.
    pub fn counts(raw: &Connection) -> BTreeMap<String, i64> {
        let tables: Vec<String> = raw
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        tables
            .into_iter()
            .map(|table| {
                let n = raw
                    .query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                (table, n)
            })
            .collect()
    }

    pub fn input_bytes(input: &Value, run_id: &str) -> i64 {
        input["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["run_id"] == run_id)
            .and_then(|r| r["output_bytes"].as_i64())
            .unwrap()
    }

    /// The person's global retention decision with these run limits, appended to the chain.
    pub fn settings(store: &mut Store, age: i64, number: u64, bytes: u64) {
        decide(
            store,
            RetentionSettings {
                artifact_budget_bytes: None,
                artifact_max_age_ms: None,
                command_id: None,
                metadata_only: false,
                run_max_age_ms: Some(age as u64),
                run_max_count: Some(number),
                run_max_output_bytes: Some(bytes),
            },
        );
    }

    /// A retention decision appended to the chain.
    pub fn decide(store: &mut Store, settings: RetentionSettings) {
        store
            .append_retention_decision(&settings, None, None, NOW_MS)
            .unwrap();
    }

    /// A command's own retention decision.
    pub fn own(command_id: &str) -> RetentionSettings {
        RetentionSettings {
            artifact_budget_bytes: None,
            artifact_max_age_ms: None,
            command_id: Some(command_id.to_owned()),
            metadata_only: false,
            run_max_age_ms: None,
            run_max_count: None,
            run_max_output_bytes: None,
        }
    }

    pub fn revision(raw: &Connection, command_id: &str, revision: &str, observed: i64) {
        raw.execute(
            "INSERT INTO command_revisions (command_id, full_file_revision, origin,
                first_observed_at, source_bytes, source) VALUES (?1, ?2, 'external', ?3, 3, X'616263')",
            params![command_id, revision, observed],
        )
        .unwrap();
    }

    pub fn source_kept(raw: &Connection, revision: &str) -> bool {
        raw.query_row(
            "SELECT source IS NOT NULL FROM command_revisions WHERE full_file_revision = ?1",
            [revision],
            |row| row.get(0),
        )
        .unwrap()
    }

    pub fn admission(revision: &str) -> Admission {
        let manifest = Manifest::load("policy", "chain").unwrap();
        let payload = manifest.document["chains"]["signed"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["payload"]["kind"] == "admission")
            .unwrap()["payload"]
            .clone();
        let Payload::Admission(mut admission) = serde_json::from_value(payload).unwrap() else {
            panic!("an admission");
        };
        admission.command_id = COMMAND.to_owned();
        admission.full_file_revision = revision.to_owned();
        admission
    }

    /// A store holding a case of `retention.json`: its limits, command settings, runs,
    /// artifacts and deduplication records.
    pub fn build(name: &str, input: &Value) -> (TempSupport, Store) {
        let (temp, mut store) = with_principal(name);
        let raw = temp.raw();
        let limits = &input["limits"];
        settings(
            &mut store,
            limits["run_max_age_ms"].as_i64().unwrap(),
            limits["run_max_count"].as_u64().unwrap(),
            limits["run_max_output_bytes"].as_u64().unwrap(),
        );
        for (command, limits) in input["command_settings"].as_object().unwrap() {
            decide(
                &mut store,
                RetentionSettings {
                    run_max_age_ms: limits["run_max_age_ms"].as_u64(),
                    run_max_count: limits["run_max_count"].as_u64(),
                    run_max_output_bytes: limits["run_max_output_bytes"].as_u64(),
                    ..own(command)
                },
            );
        }
        for r in input["runs"].as_array().unwrap() {
            let run_id = r["run_id"].as_str().unwrap();
            run(
                &raw,
                run_id,
                r["command_id"].as_str().unwrap(),
                r["state"].as_str().unwrap(),
                r["ended_at"].as_i64(),
                r["output_bytes"].as_u64().unwrap(),
            );
            if r["has_payloads"] == false {
                raw.execute(
                    "UPDATE runs SET payloads_expired_at = 1 WHERE run_id = ?1",
                    [run_id],
                )
                .unwrap();
            }
            for a in r["artifacts"].as_array().unwrap() {
                raw.execute(
                    "INSERT INTO artifacts (run_id, path, size_bytes, admitted_at, expires_at)
                 VALUES (?1, ?2, 1, 0, ?3)",
                    params![
                        run_id,
                        a["path"].as_str().unwrap(),
                        a["expires_at"].as_i64()
                    ],
                )
                .unwrap();
            }
        }
        for d in input["dedup"].as_array().unwrap() {
            raw.execute(
                "INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, result_json) VALUES (?1, ?2, 'proposal.create', ?3, ?4, '{}')",
                params![
                    PRINCIPAL,
                    d["request_id"].as_str().unwrap(),
                    "0".repeat(64),
                    d["submitted_at"].as_i64().unwrap()
                ],
            )
            .unwrap();
        }
        drop(raw);
        (temp, store)
    }

    /// Every row of every table as text, so a test can say nothing changed.
    pub fn dump(raw: &Connection) -> BTreeMap<String, Vec<String>> {
        counts(raw)
            .into_keys()
            .map(|table| {
                let mut statement = raw.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
                let columns = statement.column_count();
                let mut rows: Vec<String> = statement
                    .query_map([], |row| {
                        let values: Vec<rusqlite::types::Value> =
                            (0..columns).map(|i| row.get(i)).collect::<Result<_, _>>()?;
                        Ok(format!("{values:?}"))
                    })
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                rows.sort();
                (table, rows)
            })
            .collect()
    }
}

use helpers::*;

#[test]
fn the_job_sweeps_as_the_fixtures_say() {
    let manifest = Manifest::load("storage", "retention").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let limits = &input["limits"];
        // The window is the contract's constant; each case's value is it or one no record in
        // the case sits between.
        let window = limits["dedup_window_ms"].as_i64().ok_or("no window")?;
        if window != DEDUP_WINDOW_MS && case.name != "everything-expired-deletes-no-evidence-row" {
            return Err(format!("a window of {window}"));
        }
        let (temp, mut store) = build(&case.name, input);
        let raw = temp.raw();
        let before = counts(&raw);
        let now = input["now"].as_i64().unwrap();
        let swept = store
            .retention_batch(now, &mut |_| false)
            .map_err(|e| e.to_string())?;
        let after = counts(&raw);
        if json!(swept.payloads_removed) != expected["payloads_removed"] {
            return Err(format!("payloads {:?}", swept.payloads_removed));
        }
        let artifacts: Vec<Value> = swept
            .artifacts
            .iter()
            .map(|a| json!({"run_id": a.run_id, "path": a.path}))
            .collect();
        if json!(artifacts) != expected["artifacts_removed"] {
            return Err(format!("artifacts {artifacts:?}"));
        }
        let kept_dedup: Vec<String> = raw
            .prepare("SELECT request_id FROM request_dedup")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let removed_dedup: Vec<&str> = input["dedup"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["request_id"].as_str().unwrap())
            .filter(|id| !kept_dedup.iter().any(|kept| kept == id))
            .collect();
        if json!(removed_dedup) != expected["dedup_removed"] {
            return Err(format!("dedup {removed_dedup:?}"));
        }
        let deleted: Vec<&str> = before
            .iter()
            .filter(|(table, n)| after[*table] < **n)
            .map(|(table, _)| table.as_str())
            .collect();
        if json!(deleted) != expected["rows_deleted"] {
            return Err(format!("rows deleted from {deleted:?}"));
        }
        // What lost its payloads keeps its row, byte counts and diagnostics; the rest is intact.
        for run_id in &swept.payloads_removed {
            let (expired, result, bytes): (Option<i64>, Option<String>, i64) = raw
                .query_row(
                    "SELECT r.payloads_expired_at, x.result_json, r.stdout_captured_bytes
                     FROM runs r JOIN run_results x USING (run_id) WHERE r.run_id = ?1",
                    [run_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            if expired != Some(now) || result.is_some() || bytes != input_bytes(input, run_id) {
                return Err(format!("{run_id} kept a payload or lost its byte count"));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The preview of `retention.show` over every case of `retention.json`, with the case's own
/// limits as the preview's: it counts exactly the runs and bytes the job then removes, and
/// reading it changes no row of any table.
#[test]
fn the_preview_counts_what_the_job_removes_and_removes_nothing() {
    let manifest = Manifest::load("storage", "retention").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let (temp, mut store) = build(&case.name, input);
        let raw = temp.raw();
        let now = input["now"].as_i64().unwrap();
        let limits = store.run_limits().map_err(|e| e.to_string())?;
        let before = dump(&raw);
        let preview = store
            .retention_preview(now, &PreviewLimits::Global(limits))
            .map_err(|e| e.to_string())?;
        if dump(&raw) != before {
            return Err("the preview changed a row".to_owned());
        }
        let removed = case.expected().ok_or("no expected")?["payloads_removed"]
            .as_array()
            .ok_or("no payloads")?
            .iter()
            .filter_map(Value::as_str)
            .map(|run_id| input_bytes(input, run_id) as u64)
            .collect::<Vec<_>>();
        if preview.runs != removed.len() as u64
            || preview.output_bytes != removed.iter().sum::<u64>()
        {
            return Err(format!(
                "previewed {preview:?}, the case removes {removed:?}"
            ));
        }
        let swept = store
            .retention_batch(now, &mut |_| false)
            .map_err(|e| e.to_string())?;
        if swept.payloads_removed.len() as u64 != preview.runs
            || swept.packages_expired.len() as u64 != preview.repair_packages
            || swept.revisions_expired != preview.source_revisions
        {
            return Err(format!("previewed {preview:?}, the job swept {swept:?}"));
        }
        Ok(())
    })
    .unwrap();
}

/// A preview of lower limits than those in force counts what they would remove, for one command
/// or globally, including repair packages and unprotected source revisions, and in lockdown no
/// revision; nothing is removed or recorded until a decision changes the limits.
#[test]
fn a_preview_of_lower_limits_counts_and_keeps_everything() {
    let (temp, mut store) = with_principal("preview");
    let raw = temp.raw();
    settings(&mut store, 10_000, 10, 1_000);
    const OTHER: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    for (i, ended) in [NOW_MS, NOW_MS - 1_000, NOW_MS - 2_000].iter().enumerate() {
        run(
            &raw,
            &format!("run_c{i}"),
            COMMAND,
            "succeeded",
            Some(*ended),
            10,
        );
        run(&raw, &format!("run_o{i}"), OTHER, "failed", Some(*ended), 5);
    }
    raw.execute(
        "INSERT INTO repair_packages (repair_package_id, run_id, command_id,
            full_file_revision, principal_id, request_id, created_at, shared_json,
            package_json) VALUES ('pkg_a', 'run_c2', ?1, 'rev', ?2, 'pkg_a', ?3, '[]', '{}')",
        params![COMMAND, PRINCIPAL, NOW_MS - 1_500],
    )
    .unwrap();
    revision(&raw, COMMAND, "old", NOW_MS - 1_500);
    store
        .append(Payload::Admission(admission("admitted")), NOW_MS)
        .unwrap();
    drop(raw);
    let raw = temp.raw();
    let before = dump(&raw);

    // Nothing is due under the limits in force.
    let global = store.run_limits().unwrap();
    assert_eq!(
        store
            .retention_preview(NOW_MS, &PreviewLimits::Global(global))
            .unwrap(),
        RetentionPreview::default()
    );
    // One command kept for a second: its two older runs, its package and its old revision.
    let own = RetentionSettings {
        artifact_budget_bytes: None,
        artifact_max_age_ms: None,
        command_id: Some(COMMAND.to_owned()),
        metadata_only: false,
        run_max_age_ms: Some(1_000),
        run_max_count: None,
        run_max_output_bytes: None,
    };
    let shown = store
        .retention_preview(NOW_MS, &preview_limits(&own))
        .unwrap();
    assert_eq!(
        shown,
        RetentionPreview {
            runs: 1,
            output_bytes: 10,
            repair_packages: 1,
            source_revisions: 1,
            source_bytes: 3,
        }
    );
    // Globally, at most two runs: the oldest of each command goes.
    let fewer = RetentionSettings {
        command_id: None,
        run_max_age_ms: None,
        run_max_count: Some(2),
        ..own.clone()
    };
    let preview = store
        .retention_preview(NOW_MS, &preview_limits(&fewer))
        .unwrap();
    assert_eq!((preview.runs, preview.output_bytes), (4, 30));
    assert_eq!(dump(&raw), before, "a preview changes no row");

    // In lockdown the job removes nothing, so the preview counts nothing.
    temp.memory.remove(KeyItem::Head);
    let mut locked = open(&temp);
    assert_ne!(locked.integrity(), Integrity::Verified);
    let locked_preview = locked
        .retention_preview(NOW_MS, &preview_limits(&own))
        .unwrap();
    assert_eq!(locked_preview, RetentionPreview::default());
    drop(locked);
    assert_eq!(dump(&raw), before);
}

/// What the store keeps, for one command and for the whole store: every run, the terminal runs
/// whose payloads are kept with their output bytes, the artifacts whose content is kept, and the
/// routine state measured; a command's own values only where it has a row.
#[test]
fn usage_counts_what_is_kept_by_scope() {
    let (temp, mut store) = with_principal("usage");
    let raw = temp.raw();
    const OTHER: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    run(&raw, "run_a", COMMAND, "succeeded", Some(NOW_MS), 10);
    run(&raw, "run_b", COMMAND, "failed", Some(NOW_MS), 20);
    run(&raw, "run_c", COMMAND, "running", None, 40);
    run(&raw, "run_d", OTHER, "succeeded", Some(NOW_MS), 7);
    raw.execute(
        "UPDATE runs SET payloads_expired_at = 1 WHERE run_id = 'run_b'",
        [],
    )
    .unwrap();
    for (run_id, path, size, removed) in [
        ("run_a", "a.txt", 100, None),
        ("run_a", "b.txt", 50, Some(1)),
        ("run_d", "d.txt", 3, None),
    ] {
        raw.execute(
            "INSERT INTO artifacts (run_id, path, size_bytes, admitted_at, expires_at, removed_at,
                removal_reason)
             VALUES (?1, ?2, ?3, 0, NULL, ?4, CASE WHEN ?4 IS NULL THEN NULL ELSE 'expired' END)",
            params![run_id, path, size, removed],
        )
        .unwrap();
    }
    raw.execute(
        "INSERT INTO routine_state (command_id, size_bytes, files, over_limit, measured_at)
         VALUES (?1, 2048, 3, 0, 0)",
        [COMMAND],
    )
    .unwrap();
    decide(
        &mut store,
        RetentionSettings {
            metadata_only: true,
            run_max_age_ms: Some(1_000),
            ..own(COMMAND)
        },
    );
    assert_eq!(
        store.retention_usage(Some(COMMAND)).unwrap(),
        RetentionUsage {
            runs: 3,
            runs_with_payloads: 1,
            output_bytes: 10,
            artifacts: 1,
            artifact_bytes: 100,
            state_bytes: 2048,
            state_files: 3,
        }
    );
    assert_eq!(
        store.retention_usage(None).unwrap(),
        RetentionUsage {
            runs: 4,
            runs_with_payloads: 2,
            output_bytes: 17,
            artifacts: 2,
            artifact_bytes: 103,
            state_bytes: 2048,
            state_files: 3,
        }
    );
    let own = store.command_retentions().unwrap();
    assert_eq!(own.keys().collect::<Vec<_>>(), [COMMAND]);
    assert_eq!(own[COMMAND], store.command_retention(COMMAND).unwrap());
    assert!(own[COMMAND].metadata_only);
}

/// A command's reductions only tighten: the smaller value wins either way.
#[test]
fn a_commands_limits_only_tighten_the_global_ones() {
    let global = RunLimits {
        max_age_ms: 100,
        max_count: 10,
        max_output_bytes: 50,
    };
    let own = CommandLimits {
        max_age_ms: Some(1_000),
        max_count: Some(2),
        max_output_bytes: None,
        loosened: Loosened::default(),
    };
    assert_eq!(
        own.within(global),
        RunLimits {
            max_age_ms: 100,
            max_count: 2,
            max_output_bytes: 50
        }
    );
    // A global limit spent by one command's runs spends it for every command.
    let candidates: Vec<Candidate> = (0..3)
        .map(|i| Candidate {
            run_id: format!("run_{i}"),
            command_id: if i == 2 { "b" } else { "a" }.to_owned(),
            ended_at: 100 - i,
            output_bytes: 30,
        })
        .collect();
    assert_eq!(
        losing_payloads(&candidates, 100, global, &BTreeMap::new()),
        ["run_1", "run_2"]
    );
}

/// `retention.show`'s two scopes: the global values in force, the defaults without a row, and a
/// command's own values, none where the global one applies.
#[test]
fn the_scopes_read_as_retention_show_reports_them() {
    let (_temp, mut store) = with_principal("retention-show");
    let global = store.global_retention().unwrap();
    assert_eq!(global.command_id, None);
    assert!(!global.metadata_only);
    assert_eq!(global.run_max_age_ms, Some(2_592_000_000));
    assert_eq!(global.run_max_count, Some(100_000));
    assert_eq!(global.run_max_output_bytes, Some(1_073_741_824));
    assert_eq!(global.artifact_budget_bytes, Some(1_073_741_824));
    assert_eq!(global.artifact_max_age_ms, Some(2_592_000_000));
    let shown = store.command_retention(COMMAND).unwrap();
    assert_eq!(shown.command_id.as_deref(), Some(COMMAND));
    assert!(!shown.metadata_only);
    assert_eq!(
        (
            shown.run_max_age_ms,
            shown.run_max_count,
            shown.run_max_output_bytes,
            shown.artifact_max_age_ms,
            shown.artifact_budget_bytes
        ),
        (None, None, None, None, None)
    );

    settings(&mut store, 1_000, 5, 64);
    decide(
        &mut store,
        RetentionSettings {
            metadata_only: true,
            run_max_count: Some(3),
            artifact_max_age_ms: Some(500),
            ..own(COMMAND)
        },
    );
    let global = store.global_retention().unwrap();
    assert_eq!(
        (
            global.run_max_age_ms,
            global.run_max_count,
            global.run_max_output_bytes
        ),
        (Some(1_000), Some(5), Some(64))
    );
    let shown = store.command_retention(COMMAND).unwrap();
    assert!(shown.metadata_only);
    assert_eq!(
        (
            shown.run_max_age_ms,
            shown.run_max_count,
            shown.run_max_output_bytes,
            shown.artifact_max_age_ms,
            shown.artifact_budget_bytes
        ),
        (None, Some(3), None, Some(500), None)
    );
}

/// Repair packages past the age limit lose their document, challenges nobody consumed lose
/// their row once expired, and the marks are committed before `retention.after_mark`.
#[test]
fn packages_and_challenges_expire_and_the_commit_precedes_the_point() {
    let (temp, mut store) = with_principal("packages");
    let raw = temp.raw();
    settings(&mut store, 1_000, 10, 1_000);
    run(&raw, "run_a", COMMAND, "succeeded", Some(NOW_MS), 0);
    for (id, created) in [("pkg_old", NOW_MS - 1_001), ("pkg_new", NOW_MS - 1_000)] {
        raw.execute(
            "INSERT INTO repair_packages (repair_package_id, run_id, command_id,
                full_file_revision, principal_id, request_id, created_at, shared_json,
                package_json) VALUES (?1, 'run_a', ?2, 'rev', ?3, ?1, ?4, '[]', '{}')",
            params![id, COMMAND, PRINCIPAL, created],
        )
        .unwrap();
    }
    // A challenge a decision with no record consumed is consumed, however old.
    for (challenge, expires, consumed_at) in [
        ("c-old", NOW_MS - 1, None),
        ("c-now", NOW_MS, None),
        ("c-used", NOW_MS - 1, Some(NOW_MS - 2)),
    ] {
        raw.execute(
            "INSERT INTO presence_challenges (challenge, decision_fingerprint, issued_at,
                expires_at, consumed_at) VALUES (?1, ?2, 0, ?3, ?4)",
            params![challenge, "0".repeat(64), expires, consumed_at],
        )
        .unwrap();
    }
    let mut asked = Vec::new();
    let stopped = store.retention_batch(NOW_MS, &mut |point| {
        asked.push(point);
        true
    });
    assert!(matches!(
        stopped,
        Err(StoreError::RetentionCrashed(RetentionPoint::AfterMark))
    ));
    assert_eq!(asked, [RetentionPoint::AfterMark]);
    let packages: Vec<(String, Option<String>, Option<i64>)> = raw
        .prepare(
            "SELECT repair_package_id, package_json, package_expired_at FROM repair_packages
             ORDER BY repair_package_id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        packages,
        [
            ("pkg_new".to_owned(), Some("{}".to_owned()), None),
            ("pkg_old".to_owned(), None, Some(NOW_MS)),
        ]
    );
    let left: Vec<String> = raw
        .prepare("SELECT challenge FROM presence_challenges ORDER BY challenge")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(left, ["c-now", "c-used"]);
    let again = store.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert!(again.is_empty(), "{again:?}");
}

/// A revision's bytes stay while the catalogue, the admission in force, a tombstone or a run
/// with its payloads names it; past the age limit and named by none, they go and the row stays.
/// In lockdown, when the admission in force can't be known, no revision is touched.
#[test]
fn source_revisions_keep_their_bytes_while_anything_protects_them() {
    let (temp, mut store) = with_principal("revisions");
    let raw = temp.raw();
    settings(&mut store, 1_000, 10, 1_000);
    for name in [
        "catalogued",
        "admitted",
        "tombstoned",
        "run-kept",
        "run-gone",
        "young",
        "orphan",
    ] {
        let observed = if name == "young" {
            NOW_MS - 1_000
        } else {
            NOW_MS - 1_001
        };
        revision(&raw, COMMAND, name, observed);
    }
    raw.execute(
        "INSERT INTO catalogue_entries (root_id, path, command_id, catalogue_state,
            full_file_revision, tags_json, diagnostics_json, observed_at)
         VALUES ('root_x', 'x.md', ?1, 'valid', 'catalogued', '[]', '[]', 0)",
        [COMMAND],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO tombstones (command_id, archived_at, root_id, path, full_file_revision)
         VALUES (?1, 1, 'root_x', 'x.md', 'tombstoned')",
        [COMMAND],
    )
    .unwrap();
    for (run_id, revision, expired) in [
        ("run_kept", "run-kept", None),
        ("run_gone", "run-gone", Some(1)),
    ] {
        run(&raw, run_id, COMMAND, "succeeded", Some(NOW_MS), 0);
        raw.execute(
            "UPDATE runs SET full_file_revision = ?2, payloads_expired_at = ?3 WHERE run_id = ?1",
            params![run_id, revision, expired],
        )
        .unwrap();
    }
    store
        .append(Payload::Admission(admission("admitted")), NOW_MS)
        .unwrap();

    // In lockdown nothing is removed: the head is gone, so the chain can't be verified.
    temp.memory.remove(KeyItem::Head);
    let mut locked = open(&temp);
    assert_ne!(locked.integrity(), Integrity::Verified);
    let swept = locked.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert_eq!(swept.revisions_expired, 0);
    assert!(source_kept(&raw, "orphan"));
    drop(locked);

    // On a verified chain the unprotected, old revisions go.
    let swept = store.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert_eq!(swept.revisions_expired, 2);
    for (name, kept) in [
        ("catalogued", true),
        ("admitted", true),
        ("tombstoned", true),
        ("run-kept", true),
        ("young", true),
        ("run-gone", false),
        ("orphan", false),
    ] {
        assert_eq!(source_kept(&raw, name), kept, "{name}");
    }
    assert_eq!(
        store.revision_source(COMMAND, "orphan").unwrap(),
        Some(None),
        "the row stays and says its bytes are gone"
    );
}

/// One batch removes at most `BATCH_RUNS` runs' payloads and says more are due; the next
/// removes the rest.
#[test]
fn a_batch_is_bounded_and_the_next_one_continues() {
    let (temp, mut store) = with_principal("batches");
    let raw = temp.raw();
    settings(&mut store, 1_000, 10, 1_000);
    raw.execute_batch("BEGIN").unwrap();
    for i in 0..=BATCH_RUNS {
        run(
            &raw,
            &format!("run_{i:05}"),
            COMMAND,
            "failed",
            Some(NOW_MS - 5_000),
            0,
        );
    }
    raw.execute_batch("COMMIT").unwrap();
    let first = store.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert_eq!(first.payloads_removed.len(), BATCH_RUNS);
    assert!(first.more);
    let second = store.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert_eq!(second.payloads_removed.len(), 1);
    assert!(!second.more);
}
