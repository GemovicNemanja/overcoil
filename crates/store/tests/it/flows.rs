//! The flow tables of store schema version 14 (`spec/storage/transactions.md`, flows): the rows
//! of `spec/storage/fixtures/flows.json` against the constraints that hold a claim, a run in
//! flight, an offer and a lease to their rules; each value a constraint admits against the
//! protocol's and the results area's lists of it, as the store's enums of them; and the flow
//! transactions' crash points against the transactions the document names. The transactions
//! themselves are driven in `tests/it/flow_transactions.rs`, and their points walked in
//! `tests/it/flow_crash_points.rs`.

use std::collections::BTreeSet;

use overcoil_fixtures::{Manifest, check_cases, pointer, spec_json, spec_text};
use overcoil_store::migrations::Migrations;
use rusqlite::{Connection, ErrorCode, ffi};
use serde_json::Value;

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use super::*;

    /// An in-memory database holding every shipped step, as a fresh store holds them, with
    /// foreign keys enforced when `foreign_keys` is set.
    pub fn fresh(foreign_keys: bool) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        for step in Migrations::builtin().steps() {
            conn.execute_batch(&format!("BEGIN;\n{}\nCOMMIT;", step.sql))
                .unwrap();
        }
        let setting = if foreign_keys { "ON" } else { "OFF" };
        conn.execute_batch(&format!("PRAGMA foreign_keys = {setting};"))
            .unwrap();
        conn
    }

    /// The transactions of the flows section of `transactions.md`, by their headings.
    pub fn flow_transactions() -> Vec<String> {
        let text = spec_text("storage/transactions.md").unwrap();
        let section = text
            .split("\n## Flows\n")
            .nth(1)
            .and_then(|rest| rest.split("\n## ").next())
            .unwrap_or_default();
        section
            .lines()
            .filter_map(|line| line.strip_prefix("### "))
            .flat_map(|heading| heading.split([',', ' ']))
            .filter(|word| word.contains('.'))
            .map(str::to_owned)
            .collect()
    }

    /// The columns and values of one fixture object. A column ending in `_hex` is written as
    /// bytes.
    fn columns(object: &Value) -> (Vec<String>, Vec<rusqlite::types::Value>) {
        let mut columns = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        for (column, value) in object.as_object().unwrap() {
            if let Some(name) = column.strip_suffix("_hex") {
                columns.push(name.to_owned());
                let hex = value.as_str().unwrap();
                let bytes = (0..hex.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                    .collect();
                values.push(rusqlite::types::Value::Blob(bytes));
                continue;
            }
            columns.push(column.clone());
            values.push(match value {
                Value::Null => rusqlite::types::Value::Null,
                Value::String(text) => rusqlite::types::Value::Text(text.clone()),
                Value::Number(number) => rusqlite::types::Value::Integer(number.as_i64().unwrap()),
                other => panic!("a fixture value is text, an integer or null, not {other}"),
            });
        }
        (columns, values)
    }

    /// One fixture row: an insert of its `values`, or an update to `set` of the rows that
    /// equal `where`.
    pub fn write(conn: &Connection, row: &Value) -> rusqlite::Result<usize> {
        let table = row["table"].as_str().unwrap();
        if row.get("values").is_none() {
            let (set, mut values) = columns(&row["set"]);
            let (keys, matched) = columns(&row["where"]);
            values.extend(matched);
            let assignments: Vec<String> = set.iter().map(|name| format!("{name} = ?")).collect();
            let conditions: Vec<String> = keys.iter().map(|name| format!("{name} = ?")).collect();
            return conn.execute(
                &format!(
                    "UPDATE {table} SET {} WHERE {}",
                    assignments.join(", "),
                    conditions.join(" AND ")
                ),
                rusqlite::params_from_iter(values),
            );
        }
        let (columns, values) = columns(&row["values"]);
        let marks = vec!["?"; columns.len()].join(", ");
        conn.execute(
            &format!(
                "INSERT INTO {table} ({}) VALUES ({marks})",
                columns.join(", ")
            ),
            rusqlite::params_from_iter(values),
        )
    }

    /// The kind of constraint that refused a write, in the fixture's words.
    pub fn constraint(error: &rusqlite::Error) -> Option<&'static str> {
        let rusqlite::Error::SqliteFailure(failure, _) = error else {
            return None;
        };
        if failure.code != ErrorCode::ConstraintViolation {
            return None;
        }
        match failure.extended_code {
            ffi::SQLITE_CONSTRAINT_CHECK => Some("check"),
            ffi::SQLITE_CONSTRAINT_UNIQUE => Some("unique"),
            ffi::SQLITE_CONSTRAINT_PRIMARYKEY => Some("primary_key"),
            ffi::SQLITE_CONSTRAINT_TRIGGER => Some("trigger"),
            _ => None,
        }
    }

    /// Whether `sql` writes, undone at once, so each value is tried against the same rows.
    pub fn accepts(conn: &Connection, sql: &str) -> bool {
        conn.execute_batch("SAVEPOINT attempt;").unwrap();
        let accepted = conn.execute_batch(sql).is_ok();
        conn.execute_batch("ROLLBACK TO attempt; RELEASE attempt;")
            .unwrap();
        accepted
    }

    /// The strings of a schema list, leaving out null.
    pub fn strings(document: &Value, at: &str) -> Vec<String> {
        pointer(document, at)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect()
    }

    /// A run row with the requester columns `requested_by` needs and `extra` columns, as SQL.
    pub fn run_insert(run_id: &str, requested_by: &str, extra: &[(&str, &str)]) -> String {
        let mut columns = vec![("requested_by", format!("'{requested_by}'"))];
        match requested_by {
            "principal" => columns.push(("principal_id", "'prn_x'".to_owned())),
            "schedule" => columns.push(("schedule_id", "'sch_x'".to_owned())),
            "verification" => {
                columns.push(("verification_id", "'vrf_x'".to_owned()));
                columns.push(("verification_case", "'case'".to_owned()));
                columns.push(("verification_repetition", "1".to_owned()));
            }
            _ => {}
        }
        columns.extend(
            extra
                .iter()
                .map(|(name, value)| (*name, (*value).to_owned())),
        );
        let rev = "b".repeat(64);
        let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
        let values: Vec<&str> = columns.iter().map(|(_, value)| value.as_str()).collect();
        format!(
            "INSERT INTO runs (run_id, command_id, root_id, path, name, state, requested_at,
                full_file_revision, executable_digest, schema_digest, inputs_json,
                last_output_seq, {}) VALUES ('{run_id}', 'cmd', 'root', 'one.md', 'one',
                'succeeded', 1, '{rev}', '{rev}', '{rev}', '{{}}', 0, {});",
            names.join(", "),
            values.join(", ")
        )
    }
}

use helpers::*;

/// `flows.json`: each case's rows are written after the base rows, and the first one the store
/// refuses, with the kind of constraint that refuses it, is the one the case expects.
#[test]
fn flow_rows_meet_the_constraints_the_cases_expect() {
    let manifest = Manifest::load("storage", "flows").unwrap();
    assert_eq!(manifest.document["user_version"], Value::from(22));
    check_cases(&manifest, |case| {
        let conn = fresh(true);
        for row in manifest.document["base"].as_array().ok_or("no base")? {
            let written =
                write(&conn, row).map_err(|error| format!("a base row is refused: {error}"))?;
            (written == 1)
                .then_some(())
                .ok_or(format!("a base row wrote {written} rows"))?;
        }
        let rows = case.input().ok_or("no input")?["json"]["rows"]
            .as_array()
            .ok_or("no rows")?;
        let mut refused = (Value::Null, Value::Null);
        for (index, row) in rows.iter().enumerate() {
            match write(&conn, row) {
                Ok(0) => return Err(format!("row {index} wrote nothing")),
                Ok(_) => {}
                Err(error) => {
                    let kind = constraint(&error).ok_or(format!("row {index}: {error}"))?;
                    refused = (Value::from(index), Value::from(kind));
                    break;
                }
            }
        }
        let expected = case.expected().ok_or("no expected")?;
        let wanted = (
            expected["refused_at"].clone(),
            expected["constraint"].clone(),
        );
        (refused == wanted)
            .then_some(())
            .ok_or(format!("refused {refused:?}, expected {wanted:?}"))
    })
    .unwrap();
}

/// The values flows add to the constraints of version 1, and the values each flow table
/// admits, are exactly the protocol's and the results area's: each is accepted and a value no
/// list holds is refused. Foreign keys are off, so only the constraint under test decides.
#[test]
fn the_flow_constraints_admit_exactly_the_listed_values() {
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let flow_result = spec_json("results/flow-result.schema.json").unwrap();
    let conn = fresh(false);
    let unknown = "not_a_listed_value";

    for kind in strings(
        &operations,
        "/$defs/run/properties/requested_by/properties/kind/enum",
    ) {
        assert!(accepts(&conn, &run_insert("run_k", &kind, &[])), "{kind}");
    }
    assert!(!accepts(&conn, &run_insert("run_k", unknown, &[])));
    for file in strings(
        &operations,
        "/$defs/task_outcome/oneOf/0/properties/result_file/enum",
    ) {
        let value = format!("'{file}'");
        let sql = run_insert("run_f", "flow", &[("result_file", &value)]);
        assert!(accepts(&conn, &sql), "{file}");
    }
    let value = format!("'{unknown}'");
    assert!(!accepts(
        &conn,
        &run_insert("run_f", "flow", &[("result_file", &value)])
    ));
    assert!(!accepts(
        &conn,
        &run_insert("run_r", "flow", &[("request_id", "'req-1'")])
    ));

    let removal = |reason: &str| {
        format!(
            "INSERT INTO artifacts (run_id, path, size_bytes, admitted_at, removed_at,
                removal_reason) VALUES ('run_a', 'a.txt', 1, 1, 2, '{reason}');"
        )
    };
    for reason in strings(
        &operations,
        "/$defs/artifact_entry/properties/removal_reason/enum",
    ) {
        assert!(accepts(&conn, &removal(&reason)), "{reason}");
    }
    assert!(!accepts(&conn, &removal(unknown)));

    let instance = |columns: &str, values: &str| {
        format!(
            "INSERT INTO flow_steps (flow_run_id, step, items_json, began_at, {columns})
             VALUES ('run_f', 'scan', '[]', 1, {values});"
        )
    };
    let lanes = strings(&operations, "/$defs/step_row/properties/lane/enum");
    for lane in &lanes {
        let (columns, values) = match lane.as_str() {
            "pending" => ("lane", "'pending'".to_owned()),
            "parked" => (
                "lane, parked_on, parked_at, until_boot, until_continuous_ms, until_at",
                "'parked', 'person', 1, 'boot', 2, 3".to_owned(),
            ),
            "active" => ("lane, active_run_id", "'active', 'run_s'".to_owned()),
            "settled" => (
                "lane, settled, failed, settled_at",
                "'settled', 'ran', 0, 2".to_owned(),
            ),
            other => panic!("{other} is a lane this test doesn't know"),
        };
        assert!(accepts(&conn, &instance(columns, &values)), "{lane}");
    }
    assert!(!accepts(&conn, &instance("lane", &format!("'{unknown}'"))));

    // A reason belongs to exactly its settlement's list, and `ran` and `handed_off` have none.
    let lists = [
        ("skipped", "/$defs/skip_reason/enum"),
        ("offered", "/$defs/offer_reason/enum"),
        ("refused", "/$defs/refusal_reason/enum"),
    ];
    let mut reasons: Vec<Option<String>> = vec![None, Some(unknown.to_owned())];
    for (_, at) in lists {
        reasons.extend(strings(&operations, at).into_iter().map(Some));
    }
    for settled in strings(&flow_result, "/$defs/settled/enum") {
        let own: BTreeSet<String> = lists
            .iter()
            .filter(|(name, _)| *name == settled)
            .flat_map(|(_, at)| strings(&operations, at))
            .collect();
        let failed = i32::from(settled == "refused");
        for reason in &reasons {
            let expected = match reason {
                None => own.is_empty(),
                Some(reason) => own.contains(reason),
            };
            let holder = if reason.as_deref() == Some("deduplicated") {
                "'run_h'"
            } else {
                "NULL"
            };
            let reason_sql = reason
                .as_ref()
                .map_or("NULL".to_owned(), |reason| format!("'{reason}'"));
            let sql = instance(
                "lane, settled, reason, failed, settled_at, duplicate_of_run_id",
                &format!("'settled', '{settled}', {reason_sql}, {failed}, 2, {holder}"),
            );
            assert_eq!(accepts(&conn, &sql), expected, "{settled} {reason:?}");
        }
    }

    let step_run = |stopped_by: &str| {
        format!(
            "INSERT INTO flow_step_runs (run_id, flow_run_id, step, items_json, attempt, claim,
                detached, stopped_by) VALUES ('run_s', 'run_f', 'scan', '[]', 1, 1, 0,
                '{stopped_by}');"
        )
    };
    for stopped_by in strings(
        &operations,
        "/$defs/run/properties/parent/properties/stopped_by/enum",
    ) {
        assert!(accepts(&conn, &step_run(&stopped_by)), "{stopped_by}");
    }
    assert!(!accepts(&conn, &step_run(unknown)));

    let offer = |state: &str, closed: &str| {
        let taken = if state == "taken" { "'run_t'" } else { "NULL" };
        format!(
            "INSERT INTO offers (offer_id, flow_run_id, step, items_json, command_id, generation,
                inputs_json, state, made_at, expires_boot, expires_continuous_ms, expires_at,
                closed_at, taken_run_id) VALUES ('ofr_x', 'run_f', 'remove', '[]', 'cmd', 1,
                '{{}}', '{state}', 1, 'boot', 2, 3, {closed}, {taken});"
        )
    };
    assert!(accepts(&conn, &offer("open", "NULL")));
    for state in strings(&operations, "/$defs/closed_offer_state/enum") {
        assert!(accepts(&conn, &offer(&state, "2")), "{state}");
    }
    assert!(!accepts(&conn, &offer(unknown, "2")));

    // A poll's attempt is dispatched under its step grant's scope, so it never waits for a
    // confirmation; every other run state is one an attempt can be in.
    let attempt = |state: &str| {
        let dispatch = if matches!(state, "queued" | "cancelled" | "rejected") {
            "NULL"
        } else {
            "1"
        };
        let rejection = if state == "rejected" { "'{}'" } else { "NULL" };
        format!(
            "INSERT INTO poll_attempts (run_id, attempt, claim, dispatch, state, rejection_json,
                claimed_at) VALUES ('run_s', 1, 1, {dispatch}, '{state}', {rejection}, 1);"
        )
    };
    for state in strings(&operations, "/$defs/run_state/enum") {
        let asks = matches!(state.as_str(), "requested" | "awaiting_confirmation");
        assert_eq!(accepts(&conn, &attempt(&state)), !asks, "{state}");
    }
}

/// The store's enums of the values the flow tables hold are exactly the protocol's and the
/// results area's lists, and a park waits on what a step row's `waiting.on` names.
#[test]
fn the_flow_enums_are_the_listed_values() {
    use overcoil_store::flows::{
        Lane, OfferReason, OfferState, ParkedOn, RefusalReason, Settled, SkipReason, StoppedBy,
    };
    fn names<T: Copy>(all: &[T], name: fn(T) -> &'static str) -> Vec<String> {
        all.iter().map(|value| name(*value).to_owned()).collect()
    }
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let flow_result = spec_json("results/flow-result.schema.json").unwrap();
    let mut offer_states = vec!["open".to_owned()];
    offer_states.extend(strings(&operations, "/$defs/closed_offer_state/enum"));
    // The list ends with null, for a step run nothing stopped, which no enum value spells.
    let stopped = strings(
        &operations,
        "/$defs/run/properties/parent/properties/stopped_by/enum",
    );
    assert_eq!(
        names(Lane::ALL, Lane::as_str),
        strings(&operations, "/$defs/step_row/properties/lane/enum")
    );
    assert_eq!(
        names(SkipReason::ALL, SkipReason::as_str),
        strings(&operations, "/$defs/skip_reason/enum")
    );
    assert_eq!(
        names(OfferReason::ALL, OfferReason::as_str),
        strings(&operations, "/$defs/offer_reason/enum")
    );
    assert_eq!(
        names(RefusalReason::ALL, RefusalReason::as_str),
        strings(&operations, "/$defs/refusal_reason/enum")
    );
    assert_eq!(names(StoppedBy::ALL, StoppedBy::as_str), stopped);
    assert_eq!(names(OfferState::ALL, OfferState::as_str), offer_states);
    assert_eq!(
        names(Settled::ALL, Settled::as_str),
        strings(&flow_result, "/$defs/settled/enum")
    );
    let waiting_on = strings(
        &operations,
        "/$defs/step_row/properties/waiting/oneOf/0/properties/on/enum",
    );
    for parked in names(ParkedOn::ALL, ParkedOn::as_str) {
        assert!(waiting_on.contains(&parked), "{parked}");
    }
}

/// Every transaction the flows section names has its `before_commit` and `after_commit` points
/// in `crash-points.json`, and every point of a flow transaction belongs to one the section
/// names, in the section's order.
#[test]
fn the_flow_crash_points_are_the_flow_transactions() {
    let transactions = flow_transactions();
    assert!(transactions.len() >= 10, "{transactions:?}");
    let registry = spec_json("storage/crash-points.json").unwrap();
    let points: Vec<(String, String)> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| {
            point["transaction"]
                .as_str()
                .is_some_and(|name| name.contains('.'))
        })
        .map(|point| {
            for member in ["after", "finds", "settles", "holds"] {
                assert!(
                    point[member].as_str().is_some_and(|text| !text.is_empty()),
                    "{point}"
                );
            }
            (
                point["transaction"].as_str().unwrap().to_owned(),
                point["point"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let mut order = Vec::new();
    for (transaction, point) in &points {
        assert!(
            transactions.contains(transaction),
            "{point}: {transaction} isn't a flow transaction"
        );
        assert!(
            point.starts_with(&format!("{transaction}.")),
            "{point} is named by its transaction"
        );
        if order.last() != Some(transaction) {
            assert!(
                !order.contains(transaction),
                "{transaction}'s points are together"
            );
            order.push(transaction.clone());
        }
    }
    assert_eq!(
        order, transactions,
        "every flow transaction, in the section's order"
    );
    for transaction in &transactions {
        for end in ["before_commit", "after_commit"] {
            let name = format!("{transaction}.{end}");
            assert!(
                points.iter().any(|(_, point)| *point == name),
                "{name} is a point"
            );
        }
    }
}
