//! The person's decisions about what Overcoil keeps (`spec/policy/decisions.md`, Retention and
//! Artifacts and routine state): `decision.retention` appends a signed `retention_settings`
//! record with its scope's row and runs the retention job at once; `decision.artifact` deletes an
//! artifact's content or protects it from expiry; `decision.state_reset` empties a command's
//! routine state, keeping one backup. All three are served on the approval endpoint only;
//! `retention.show`, which reads the limits they set, is served on both.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_protocol::decisions::{
    ArtifactAction, ArtifactDecision, DecisionArtifactParams, DecisionArtifactResult,
    DecisionRetentionParams, DecisionRetentionResult, DecisionStateResetParams,
    DecisionStateResetResult, RetentionChoice, StateResetDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    Capability, ClientRequestKind, RetentionShowParams, RetentionShowResult, RoutineState,
    StateFile, StateListParams, StateListResult, StateReadParams, StateReadResult,
};
use overcoil_store::artifacts::{
    ARTIFACT_BUDGET_BYTES, ARTIFACT_MAX_AGE_MS, MarkedArtifact, PersonOutcome,
};
use overcoil_store::instant::to_time;
use overcoil_store::policy::{Payload, PayloadKind};
use overcoil_store::retention::{
    RUN_MAX_AGE_MS, RUN_MAX_COUNT, RUN_MAX_OUTPUT_BYTES, preview_limits,
};

use crate::artifacts;
use crate::decisions::{checked_presence, internal, store_error, to_map};
use crate::error;
use crate::lifecycle::listed;
use crate::ops::{self, Answer, Caller, answer, parse_params};
use crate::presence;
use crate::requests::Answering;
use crate::retention;
use crate::server::Shared;
use crate::state;

fn invalid(field: &str, message: &str) -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        message,
        Some(&format!("/params/{field}")),
        json!({}),
    )
}

/// Each limit within the range the defaults bound, and each member in the scope it belongs to,
/// for a choice under `prefix` in the parameters: the decision's under `/params/decision`, and
/// `retention.show`'s preview, checked as the decision is, under `/params/preview`.
fn check_at(prefix: &str, choice: &RetentionChoice) -> Result<(), Box<ProtocolError>> {
    let invalid = |field: &str, message: &str| invalid(&format!("{prefix}{field}"), message);
    let within = |field: &str, value: Option<u64>, min: u64, max: u64| match value {
        Some(value) if value < min || value > max => Err(invalid(
            field,
            &format!("{field} is between {min} and {max}: a decision only reduces what is kept."),
        )),
        _ => Ok(()),
    };
    let age = u64::try_from(RUN_MAX_AGE_MS).unwrap_or(u64::MAX);
    within("run_max_age_ms", choice.run_max_age_ms, 1, age)?;
    within("run_max_count", choice.run_max_count, 1, RUN_MAX_COUNT)?;
    within(
        "run_max_output_bytes",
        choice.run_max_output_bytes,
        0,
        RUN_MAX_OUTPUT_BYTES,
    )?;
    let artifact_age = u64::try_from(ARTIFACT_MAX_AGE_MS).unwrap_or(u64::MAX);
    within(
        "artifact_max_age_ms",
        choice.artifact_max_age_ms,
        1,
        artifact_age,
    )?;
    within(
        "artifact_budget_bytes",
        choice.artifact_budget_bytes,
        0,
        ARTIFACT_BUDGET_BYTES,
    )?;
    match (
        &choice.command_id,
        choice.metadata_only,
        choice.artifact_budget_bytes,
    ) {
        (None, true, _) => Err(invalid(
            "metadata_only",
            "Metadata only is set per command, not globally.",
        )),
        (Some(_), _, Some(_)) => Err(invalid(
            "artifact_budget_bytes",
            "The artifact budget is global; a command\u{2019}s decision leaves it null.",
        )),
        _ => Ok(()),
    }
}

/// A retention decision's limits checked as `decision.retention` and the challenge that names it
/// check them, each refusal at its member under `/params/<member>/`: within their ranges and
/// scopes, and the command one the catalogue lists in some state.
pub(crate) fn checked(
    shared: &Shared,
    member: &str,
    choice: &RetentionChoice,
) -> Result<(), Box<ProtocolError>> {
    check_at(&format!("{member}/"), choice)?;
    if let Some(command_id) = &choice.command_id
        && shared.catalogue().by_id(command_id).is_empty()
    {
        return Err(error::error(
            "command_not_found",
            format!("No command has the ID {command_id}."),
            Some(&format!("/params/{member}/command_id")),
            json!({"reference": command_id}),
        ));
    }
    Ok(())
}

/// `decision.retention`: the `retention_settings` record appended, with its presence assertion
/// checked and its challenge consumed in the same transaction, since changing how long run
/// history is kept always takes Touch ID (`spec/policy/approval.md`, what takes Touch ID).
pub(crate) async fn retention(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRetentionParams = parse_params(params)?;
    let answering = Answering::named(
        params.request_id.clone(),
        ClientRequestKind::Retention,
        &params.decision,
    )?;
    checked(shared, "decision", &params.decision)?;
    let now = shared.now_ms();
    let paths = shared.paths.clone();
    let problem_keep_days = shared.settings.problems_keep_days();
    let log = shared.log.clone();
    let owner = Arc::clone(shared);
    let result = shared
        .with_store(move |store| {
            if let Some(answering) = &answering {
                answering.check(store, now)?;
            }
            let choice = params.decision;
            let payload = Payload::RetentionSettings(choice.clone());
            let challenge = checked_presence(
                &owner,
                store,
                presence::requires_presence(PayloadKind::RetentionSettings, false),
                params.presence.as_ref(),
                &presence::decision_fingerprint(&payload),
                now,
            )?;
            let record = store
                .append_retention_decision(
                    &choice,
                    answering
                        .as_ref()
                        .map(|answering| answering.request_id.as_str()),
                    challenge.as_deref(),
                    now,
                )
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            // What the new limits no longer cover goes now rather than at the next finish.
            retention::sweep_now(store, &paths, now, problem_keep_days, &log);
            Ok::<_, Box<ProtocolError>>(DecisionRetentionResult {
                seq: record.seq,
                recorded_at: record.recorded_at,
                settings: choice,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// `retention.show`: the global limits in force and, when the parameters name a command, its
/// own values (`spec/protocol/operations.md`).
pub async fn retention_show(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(show(shared, caller, params).await)
}

async fn show(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: RetentionShowParams = parse_params(params)?;
    let command_id = match params.command.clone().flatten() {
        Some(reference) => {
            let catalogue = shared.catalogue();
            let (entry, _) = ops::resolve_identified(caller, &catalogue, &reference)?;
            entry.id.clone()
        }
        None => None,
    };
    // The preview names its scope and values as the decision would, and is checked as the
    // decision is; its scope is the one the parameters name.
    let preview = params.preview.clone().flatten();
    if let Some(choice) = &preview {
        check_at("preview/", choice)?;
        if choice.command_id != command_id {
            return Err(invalid(
                "preview/command_id",
                "A preview names the command the parameters name, or none without one.",
            ));
        }
    }
    let usage = params.usage == Some(true);
    let now = shared.now_ms();
    let result = shared
        .with_store(move |store| {
            let global = store.global_retention().map_err(store_error)?;
            let command = command_id
                .as_deref()
                .map(|id| store.command_retention(id))
                .transpose()
                .map_err(store_error)?;
            let usage = usage
                .then(|| store.retention_usage(command_id.as_deref()))
                .transpose()
                .map_err(store_error)?;
            // A read: nothing is removed or recorded, whatever the preview's limits.
            let preview = preview
                .map(|choice| store.retention_preview(now, &preview_limits(&choice)))
                .transpose()
                .map_err(store_error)?;
            Ok::<_, Box<ProtocolError>>(RetentionShowResult {
                global,
                command,
                usage,
                preview,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// `decision.artifact`.
pub(crate) async fn artifact(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionArtifactParams = parse_params(params)?;
    let answering = Answering::named(
        params.request_id.clone(),
        ClientRequestKind::Artifact,
        &ArtifactDecision {
            run_id: params.run_id.clone(),
            name: params.name.clone(),
            action: params.action,
        },
    )?;
    let now = shared.now_ms();
    let runs = shared.paths.runs.clone();
    let result = shared
        .with_store(move |store| {
            if let Some(answering) = &answering {
                answering.check(store, now)?;
            }
            let answers = answering
                .as_ref()
                .map(|answering| answering.request_id.as_str());
            if store.run(&params.run_id).map_err(store_error)?.is_none() {
                return Err(error::error(
                    "run_not_found",
                    "No run has that ID.",
                    Some("/params/run_id"),
                    json!({}),
                ));
            }
            let outcome = match params.action {
                ArtifactAction::Delete => {
                    store.delete_artifact(&params.run_id, &params.name, answers, now)
                }
                ArtifactAction::Protect => {
                    store.protect_artifact(&params.run_id, &params.name, answers, now)
                }
            }
            .map_err(store_error)?;
            let record = match outcome {
                PersonOutcome::Done(record) => record,
                PersonOutcome::NotFound => {
                    return Err(artifacts::artifact_not_found(
                        "The run admitted no artifact by that name.",
                    ));
                }
                PersonOutcome::Removed(_) => {
                    return Err(error::error(
                        "payload_expired",
                        "This artifact\u{2019}s content is no longer kept.",
                        Some("/params/name"),
                        json!({"payload": "artifact"}),
                    ));
                }
            };
            if params.action == ArtifactAction::Delete {
                // The row says removed and is committed; the file follows, as retention's do.
                let marked = [MarkedArtifact {
                    run_id: params.run_id.clone(),
                    path: record.path.clone(),
                }];
                artifacts::delete_marked(store, &runs, &marked).map_err(store_error)?;
            }
            Ok(DecisionArtifactResult {
                run_id: params.run_id,
                artifact: artifacts::entry(&record),
                recorded_at: to_time(now),
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// `decision.state_reset`. The store is held from the check to the end, so no run of the command
/// crosses the dispatch boundary while its state is being emptied.
pub(crate) async fn state_reset(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionStateResetParams = parse_params(params)?;
    let answering = Answering::named(
        params.request_id.clone(),
        ClientRequestKind::StateReset,
        &StateResetDecision {
            command_id: params.command_id.clone(),
        },
    )?;
    listed(shared, &params.command_id)?;
    let now = shared.now_ms();
    let root = shared.paths.state.clone();
    let result = shared
        .with_store(move |store| {
            if let Some(answering) = &answering {
                answering.check(store, now)?;
            }
            let answers = answering
                .as_ref()
                .map(|answering| answering.request_id.as_str());
            let active = store
                .runs_past_boundary(&params.command_id)
                .map_err(store_error)?;
            if let Some(active) = active.first() {
                return Err(error::error(
                    "already_running",
                    "A run of this command could be writing its state; reset it once the run ends.",
                    Some("/params/command_id"),
                    json!({"active_run_id": active}),
                ));
            }
            let backed_up = state::reset(&root, &params.command_id)
                .map_err(|e| internal(format!("resetting the state failed: {e}")))?;
            let measured = state::measure(&root.join(&params.command_id), now);
            store
                .record_state_reset(&params.command_id, &measured, answers, now)
                .map_err(store_error)?;
            Ok(DecisionStateResetResult {
                command_id: params.command_id,
                reset_at: to_time(now),
                backed_up,
            })
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// The command a routine state read names, when the caller may read its state: with
/// `runs.observe_all` any command, with `proposals.write` one whose file is in a root it may
/// write; any other is `command_not_found`, as one that doesn't exist.
fn state_command(
    shared: &Shared,
    caller: &ops::Caller,
    reference: &str,
) -> Result<String, Box<ProtocolError>> {
    let catalogue = shared.catalogue();
    let (entry, _) = ops::resolve_identified(caller, &catalogue, reference)?;
    let may = caller.has(Capability::RunsObserveAll)
        || (caller.has(Capability::ProposalsWrite)
            && caller
                .principal
                .writable_roots
                .contains(&entry.root.root_id));
    match (&entry.id, may) {
        (Some(id), true) => Ok(id.clone()),
        _ => Err(error::error(
            "command_not_found",
            format!("No command matches {reference}."),
            Some("/params/command"),
            json!({"reference": reference}),
        )),
    }
}

fn state_file_not_found() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "No regular file in the command\u{2019}s routine state has that path.",
        Some("/params/path"),
        json!({"resource": "state_file"}),
    )
}

/// `state.list`: a page of the regular files in a command's routine state directory, by path,
/// with the measurement its entry reports.
pub(crate) async fn state_list(
    shared: &Arc<Shared>,
    caller: &ops::Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(list_state(shared, caller, params).await)
}

async fn list_state(
    shared: &Arc<Shared>,
    caller: &ops::Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: StateListParams = parse_params(params)?;
    let command_id = state_command(shared, caller, &params.command)?;
    let paging = ops::Paging::read(
        caller,
        "state.list",
        &json!({"command_id": command_id}),
        params.page.as_ref(),
    )?;
    let dir = shared.paths.state.join(&command_id);
    let listed = tokio::task::spawn_blocking(move || state::files(&dir))
        .await
        .map_err(|e| internal(e.to_string()))?;
    let id = command_id.clone();
    let measured = shared
        .with_store(move |store| store.routine_states())
        .await
        .map_err(internal)?
        .map_err(store_error)?
        .remove(&id);
    let page = paging.take(
        listed
            .into_iter()
            .map(|(path, size)| StateFile { path, size })
            .collect(),
    );
    to_map(&StateListResult {
        command_id,
        items: page.items,
        next_cursor: page.next_cursor,
        routine_state: measured.map(|state| RoutineState {
            size_bytes: state.size_bytes,
            files: state.files,
            over_limit: state.over_limit,
            measured_at: to_time(state.measured_at),
        }),
    })
}

/// `state.read`: a byte range of one regular file in a command's routine state, reached through
/// real directories only.
pub(crate) async fn state_read(
    shared: &Arc<Shared>,
    caller: &ops::Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(read_state(shared, caller, params).await)
}

async fn read_state(
    shared: &Arc<Shared>,
    caller: &ops::Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    use std::io::{Read, Seek, SeekFrom};
    let params: StateReadParams = parse_params(params)?;
    let length = params.length.unwrap_or(artifacts::MAX_READ);
    if !(1..=artifacts::MAX_READ).contains(&length) {
        return Err(invalid("length", "The length is between 1 and 1048576."));
    }
    let offset = params.offset.unwrap_or(0);
    let command_id = state_command(shared, caller, &params.command)?;
    let dir = shared.paths.state.join(&command_id);
    let path = params.path.clone();
    let read = tokio::task::spawn_blocking(move || -> Option<(u64, Vec<u8>)> {
        let mut file = state::open_file(&dir, &path)?;
        let size = file.metadata().ok()?.len();
        let wanted = size.saturating_sub(offset).min(length);
        let mut bytes = Vec::new();
        if wanted > 0 {
            file.seek(SeekFrom::Start(offset)).ok()?;
            file.take(wanted).read_to_end(&mut bytes).ok()?;
        }
        Some((size, bytes))
    })
    .await
    .map_err(|e| internal(e.to_string()))?;
    let (size, bytes) = read.ok_or_else(state_file_not_found)?;
    let wanted = size.saturating_sub(offset).min(length);
    let served = crate::artifacts::Served::of(bytes, offset, size, wanted);
    to_map(&StateReadResult {
        path: params.path,
        size,
        offset,
        length: served.length,
        encoding: served.encoding,
        data: served.data,
        eof: served.eof,
    })
}
