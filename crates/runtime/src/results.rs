//! A run's result file, read once after its process group is reaped and kept in the store
//! (`spec/results/result-file.md`, `spec/storage/transactions.md`), and `result.get`, which
//! serves the two outcomes side by side (`spec/protocol/operations.md`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::Entry;
use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::locations::Reach;
use overcoil_engine::redact::Redaction;
use overcoil_engine::result::{self, Reading, Requirement, ResultFile};
use overcoil_format::examples_folder;
use overcoil_format::v2::ValueSchema;
use overcoil_protocol::envelope::{Diagnostic, ProtocolError};
use overcoil_protocol::ops::{ResultGetResult, RunParams};
use overcoil_store::runs::{Reported, ResultRecord, RunRow, StoredResult};

use crate::error;
use crate::ops::{
    Answer, Caller, answer, internal, parse_params, process_outcome, run_state, task_outcome,
    to_map, visible_run,
};
use crate::server::Shared;

/// Whether a command file has at least one saved example case: an immediate subdirectory of its
/// examples folder holding a regular `example.json` (`spec/results/examples.md`). Symbolic links
/// are not followed, as the examples revision follows none. An examples folder `reach` may not
/// read counts as none: nothing inside a protected location is read without the grant.
pub fn has_example_cases(entry: &Entry, reach: &Reach) -> bool {
    let Some(folder) = entry
        .absolute
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(examples_folder)
        .map(|folder| entry.absolute.with_file_name(folder))
    else {
        return false;
    };
    if !reach.may_read(&folder) {
        return false;
    }
    let Ok(cases) = fs::read_dir(folder) else {
        return false;
    };
    cases.flatten().any(|case| {
        case.file_type().is_ok_and(|kind| kind.is_dir())
            && fs::symlink_metadata(case.path().join("example.json"))
                .is_ok_and(|meta| meta.file_type().is_file())
    })
}

/// Whether the run had to leave a result: its command has saved examples, or it is a
/// verification run.
pub fn requirement(shared: &Shared, command_id: &str, verification: bool) -> Requirement {
    let catalogue = shared.catalogue();
    if verification || {
        let reach = shared.reach();
        catalogue
            .by_id(command_id)
            .into_iter()
            .any(|entry| has_example_cases(entry, &reach))
    } {
        Requirement::Required
    } else {
        Requirement::Optional
    }
}

/// Reads the run's result file with every stage, redacting it of the run's known values, and
/// its outputs against the ones its command declares: a version 1 command declares none.
pub fn read(
    result_path: &Path,
    requirement: Requirement,
    redaction: &Redaction,
    artifact_dir: &Path,
    output_folders: &[PathBuf],
    reach: &Reach,
    outputs: Option<&ValueSchema>,
) -> Reading {
    result::read(
        result::read_file(result_path).as_deref(),
        requirement,
        redaction,
        artifact_dir,
        output_folders,
        reach,
        outputs,
    )
}

/// The `run_results` row a reading becomes.
pub fn record(reading: &Reading, read_at: i64) -> ResultRecord {
    ResultRecord {
        result_json: reading
            .result
            .as_ref()
            .and_then(|result| serde_json::to_string(result).ok())
            .unwrap_or_else(|| "null".to_owned()),
        diagnostics_json: serde_json::to_string(&reading.diagnostics)
            .unwrap_or_else(|_| "[]".to_owned()),
        read_at,
    }
}

/// What a run reported that its flow reads, when it is a step run that isn't detached: its
/// accepted outputs and its deliverables as its result wrote them, kept for the flow's life
/// whatever its command's retention (`spec/storage/transactions.md`, step.finish).
pub fn reported(reading: &Reading) -> Reported {
    let result = reading.result.as_ref();
    Reported {
        outputs_json: result
            .and_then(ResultFile::accepted_outputs)
            .and_then(|outputs| serde_json::to_string(outputs).ok()),
        deliverables_json: result
            .and_then(|result| serde_json::to_string(&result.deliverables).ok())
            .unwrap_or_else(|| "[]".to_owned()),
    }
}

/// A stored result, as the engine's types: the normalized result, none when the file was not
/// valid (stored as JSON null) or retention removed it (SQL NULL), and the diagnostics, which
/// retention keeps.
pub fn stored(row: &StoredResult) -> (Option<ResultFile>, Vec<ResultsDiagnostic>) {
    (
        row.result_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<Option<ResultFile>>(json).ok())
            .flatten(),
        serde_json::from_str(&row.diagnostics_json).unwrap_or_default(),
    )
}

/// A results diagnostic as the protocol carries it, with the message a person reads.
pub fn wire_diagnostic(diagnostic: &ResultsDiagnostic) -> Diagnostic {
    Diagnostic {
        code: diagnostic.code.as_str().to_owned(),
        severity: diagnostic.severity.into(),
        message: diagnostic
            .message
            .clone()
            .unwrap_or_else(|| diagnostic.code.message().to_owned()),
        field: diagnostic.field.clone(),
        spans: Vec::new(),
    }
}

fn payload_expired() -> Box<ProtocolError> {
    error::error(
        "payload_expired",
        "Retention removed this run\u{2019}s result; its outcomes and diagnostics remain.",
        Some("/params/run_id"),
        json!({"payload": "result"}),
    )
}

/// `result.get`: the engine-observed process outcome and the routine-reported task outcome, with
/// the result only for a valid file and every diagnostic reading it produced.
pub async fn result_get(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: RunParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let row = match visible_run(shared, caller, params.run_id).await {
        Ok(row) => row,
        Err(e) => return answer(Err(e)),
    };
    let run_id = row.run_id.clone();
    let stored_row = match shared
        .with_store(move |store| store.run_result(&run_id))
        .await
    {
        Ok(Ok(stored_row)) => stored_row,
        Ok(Err(e)) => return answer(Err(internal(e.to_string()))),
        Err(e) => return answer(Err(internal(e))),
    };
    if stored_row
        .as_ref()
        .is_some_and(|stored_row| stored_row.result_expired_at.is_some())
    {
        return answer(Err(payload_expired()));
    }
    if row.flow {
        return answer(flow_result_get(&row, stored_row.as_ref()));
    }
    let (result, diagnostics) = stored_row.as_ref().map(stored).unwrap_or_default();
    let result = match result.map(serde_json::to_value) {
        Some(Ok(Value::Object(result))) => Some(result),
        Some(_) => return answer(Err(internal("stored result unreadable".to_owned()))),
        None => None,
    };
    answer(to_map(&ResultGetResult {
        run_id: row.run_id.clone(),
        state: run_state(&row.state),
        process_outcome: process_outcome(&row),
        task_outcome: task_outcome(&row),
        result,
        result_diagnostics: diagnostics.iter().map(wire_diagnostic).collect(),
        flow_result: None,
    }))
}

/// `result.get` for a flow's run, which has no process, file or output: its flow result once its
/// end recorded one, and null until then (`spec/protocol/operations.md`, `result.get`).
fn flow_result_get(
    row: &RunRow,
    stored_row: Option<&StoredResult>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let flow_result = match stored_row.and_then(|stored_row| stored_row.result_json.as_deref()) {
        Some(json) => serde_json::from_str::<Option<Map<String, Value>>>(json)
            .map_err(|_| internal("stored flow result unreadable".to_owned()))?,
        None => None,
    };
    to_map(&ResultGetResult {
        run_id: row.run_id.clone(),
        state: run_state(&row.state),
        process_outcome: None,
        task_outcome: task_outcome(row),
        result: None,
        result_diagnostics: Vec::new(),
        flow_result: Some(flow_result),
    })
}
