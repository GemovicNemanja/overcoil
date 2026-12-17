//! The problem log (`spec/protocol/operations.md`, problems; decision 0037): which refused human
//! decisions the approval endpoint records, who reads which problem, and `problem.list` and
//! `problem.show`, which build each problem's code, message, details and next step when it is
//! read, from the record it points at.
//!
//! The store records a run's and an occurrence's problem in the transaction that settles it, and
//! resolves problems in the commits that resolve them (`overcoil_store::problems`). The approval
//! endpoint records a refused decision here, in a commit of its own, before it answers, and the
//! decision being served travels with every store hold its task makes ([`DECIDING`]), so its own
//! commit resolves the refusals it decides again.
//!
//! [`recorded_refusal`] and [`reads`] are the rules alone, so
//! `spec/protocol/fixtures/problems.json` drives them without a runtime.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::Catalogue;
use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::ops::{
    Capability, CommandSummary, Listing, Problem, ProblemDecision, ProblemFailure, ProblemFlowStep,
    ProblemKind, ProblemListParams, ProblemOccurrence, ProblemResolution, ProblemShowParams,
    ProblemShowResult, ProblemStage, ProblemState,
};
use overcoil_store::chain::StoreError;
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::problems::{
    Deciding, PROBLEM_PREFIX, ProblemQuery, ProblemRow, RefusedDecision, kind,
};
use overcoil_store::runs::RunRow;

use crate::catalogue::RegisteredRoot;
use crate::error;
use crate::observation;
use crate::ops::{self, Answer, Caller, KeyedPaging, answer, internal, parse_params, resolve};
use crate::server::Shared;

tokio::task_local! {
    /// The human decision the current task serves. Every store hold the task makes carries it
    /// (`overcoil_store::open::Store::set_deciding`), so the decision's own commit resolves the
    /// refused decisions it makes again.
    pub(crate) static DECIDING: Deciding;
}

/// The operations on the approval endpoint that decide nothing, so their refusals record
/// nothing.
const DECIDE_NOTHING: [&str; 5] = [
    "run.pending",
    "client.pending",
    "request.pending",
    "admission.forecast",
    "settings.set",
];

/// The codes of refusals before a decision is read, and of a fault the runtime never read the
/// decision past: none records a problem.
const BEFORE_THE_DECISION: [&str; 10] = [
    "invalid_frame",
    "invalid_envelope",
    "session_not_ready",
    "session_busy",
    "runtime_starting",
    "unknown_operation",
    "approval_channel_required",
    "approval_channel_rejected",
    "integrity_lockdown",
    "internal_error",
];

/// The `presence_required` reasons of a Touch ID mishap the person retries on the spot.
const RETRIED_ON_THE_SPOT: [&str; 4] = ["missing", "expired", "used", "unknown_challenge"];

/// The members a `decision.challenge` names its decision in, each with the decision's own
/// operation (`spec/policy/decisions.md`, presence).
pub const CHALLENGE_MEMBERS: [(&str, &str); 27] = [
    ("decision", "decision.admit"),
    ("profile_save", "decision.profile_save"),
    ("profile_delete", "decision.profile_delete"),
    ("recover", "decision.recover"),
    ("enroll_client", "decision.enroll_client"),
    ("schedule", "decision.schedule"),
    ("register_root", "decision.register_root"),
    ("setup", "decision.setup"),
    ("grant_capability", "decision.grant_capability"),
    ("retention", "decision.retention"),
    ("confirm_run", "decision.confirm_run"),
    ("secret_set", "decision.secret_set"),
    ("secret_remove", "decision.secret_remove"),
    ("secret_import", "decision.secret_import"),
    ("secret_add", "decision.secret_add"),
    ("disable_command", "decision.disable_command"),
    ("restore_command", "decision.restore_command"),
    ("set_buttons", "decision.set_buttons"),
    ("set_schedule_timing", "decision.set_schedule_timing"),
    ("settings", "decision.settings"),
    ("archive_command", "decision.archive_command"),
    ("revoke_client", "decision.revoke_client"),
    ("withdraw_capability", "decision.withdraw_capability"),
    ("remove_root", "decision.remove_root"),
    ("skip_cleanup", "decision.skip_cleanup"),
    ("answer_wait", "decision.answer_wait"),
    ("take_offer", "decision.take_offer"),
];

/// What a refused decision's problem holds besides its error object: the decision's own
/// operation, the stage refused, and the command it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub operation: String,
    pub stage: ProblemStage,
    pub command_id: Option<String>,
}

/// Every string value of a member named `name` anywhere below `value`.
fn strings_named<'a>(value: &'a Value, name: &str, found: &mut Vec<&'a str>) {
    match value {
        Value::Object(map) => {
            for (key, member) in map {
                if key == name
                    && let Value::String(text) = member
                {
                    found.push(text);
                }
                strings_named(member, name, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                strings_named(item, name, found);
            }
        }
        _ => {}
    }
}

/// The decision's own operation, the stage, and the part of the parameters that names the
/// decision; none for a challenge that names no decision, or more than one.
fn named_decision(op: &str, params: &Map<String, Value>) -> Option<(String, ProblemStage, Value)> {
    if op != "decision.challenge" {
        return Some((
            op.to_owned(),
            ProblemStage::Decision,
            Value::Object(params.clone()),
        ));
    }
    let mut named = CHALLENGE_MEMBERS
        .iter()
        .filter(|(member, _)| params.contains_key(*member));
    let (member, operation) = named.next()?;
    if named.next().is_some() {
        return None;
    }
    // The commands an admission re-approves sit beside it, in `readmit`.
    let mut scope = Map::new();
    for key in [*member, "readmit"] {
        if let Some(value) = params.get(key) {
            scope.insert(key.to_owned(), value.clone());
        }
    }
    Some((
        (*operation).to_owned(),
        ProblemStage::Challenge,
        Value::Object(scope),
    ))
}

/// The command a decision names: the one its parameters name by `command_id`, or, for one that
/// names several, the one its error's `details.command_id` names; none when it names none, or
/// when it names several and its error names none, so only a client that reads every run reads
/// the problem.
fn named_command(scope: &Value, error: &ProtocolError) -> Option<String> {
    let mut found = Vec::new();
    strings_named(scope, "command_id", &mut found);
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [] => None,
        [one] => Some((*one).to_owned()),
        _ => error
            .details
            .get("command_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// Whether a refusal on the approval endpoint records a problem, and what it holds besides its
/// error object (`spec/protocol/operations.md`, what records a problem). Nothing is recorded for
/// an operation that decides nothing, a refusal before the decision is read, a Touch ID mishap
/// the person retries on the spot, or a challenge that names no one decision. An error that
/// would carry any value the decision's parameters hold in a `value` member is never recorded,
/// so a typed secret can't reach the log even if an error ever echoed one.
pub fn recorded_refusal(
    op: &str,
    params: &Map<String, Value>,
    error: &ProtocolError,
) -> Option<Refusal> {
    if !op.starts_with("decision.") || DECIDE_NOTHING.contains(&op) {
        return None;
    }
    if BEFORE_THE_DECISION.contains(&error.code.as_str()) {
        return None;
    }
    if error.code == "presence_required"
        && error
            .details
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|reason| RETRIED_ON_THE_SPOT.contains(&reason))
    {
        return None;
    }
    let (operation, stage, scope) = named_decision(op, params)?;
    let whole = Value::Object(params.clone());
    let mut values = Vec::new();
    strings_named(&whole, "value", &mut values);
    let written = serde_json::to_string(error).ok()?;
    if values
        .iter()
        .any(|value| !value.is_empty() && written.contains(value))
    {
        return None;
    }
    Some(Refusal {
        operation,
        stage,
        command_id: named_command(&scope, error),
    })
}

/// The decision a successful human decision made, as its own commit resolves refused decisions:
/// its operation and every command its parameters name. None for an operation whose success
/// decides nothing: a challenge, a read, a forecast or a preference.
pub fn deciding(op: &str, params: &Map<String, Value>) -> Option<Deciding> {
    if !op.starts_with("decision.") || op == "decision.challenge" || DECIDE_NOTHING.contains(&op) {
        return None;
    }
    let whole = Value::Object(params.clone());
    let mut commands = Vec::new();
    strings_named(&whole, "command_id", &mut commands);
    let mut commands: Vec<String> = commands.into_iter().map(str::to_owned).collect();
    commands.sort_unstable();
    commands.dedup();
    Some(Deciding {
        operation: op.to_owned(),
        commands,
    })
}

/// Records the refused decision's problem, when it records one, before the refusal is answered.
/// A commit that fails leaves no problem, and the refusal is answered all the same.
pub(crate) async fn record_refusal(
    shared: &Arc<Shared>,
    op: &str,
    params: &Map<String, Value>,
    error: &ProtocolError,
) {
    let Some(refusal) = recorded_refusal(op, params, error) else {
        return;
    };
    let Ok(error_json) = serde_json::to_string(error) else {
        return;
    };
    let mut random = [0u8; 10];
    if crate::platform::random_bytes(&mut random).is_err() {
        return;
    }
    let now = shared.now_ms();
    let refused = RefusedDecision {
        problem_id: crate::ids::encode(PROBLEM_PREFIX, now, &random),
        recorded_at: now,
        operation: refusal.operation,
        stage: refusal.stage.as_str().to_owned(),
        command_id: refusal.command_id,
        error_json,
    };
    match shared
        .with_store(move |store| store.record_refused_decision(&refused))
        .await
    {
        Ok(Ok(())) => return,
        Ok(Err(e)) => eprintln!("overcoil-runtime: a refused decision was not recorded: {e}"),
        Err(e) => eprintln!("overcoil-runtime: a refused decision was not recorded: {e}"),
    }
    shared
        .log
        .failed(crate::runtime_log::Failure::ProblemNotRecorded);
}

/// Resolves, after a decision committed, the refused decisions it makes again that its own
/// commit didn't resolve, so none stays open.
pub(crate) async fn resolve_decided(shared: &Arc<Shared>, deciding: Deciding) {
    let now = shared.now_ms();
    if let Ok(Err(e)) = shared
        .with_store(move |store| store.resolve_decided(&deciding, now))
        .await
    {
        eprintln!("overcoil-runtime: a decision\u{2019}s refusals were not resolved: {e}");
        shared.log.failed(crate::runtime_log::Failure::Housekeeping(
            crate::runtime_log::Housekeeping::DecisionRefusals,
        ));
    }
}

/// What a problem is about, as who reads it is decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// A run's problem: whether the principal requested the run's origin, and whether a
    /// schedule did.
    Run { requested_it: bool, scheduled: bool },
    /// An occurrence's problem.
    Occurrence,
    /// A refused decision about a command, and whether the principal sees the command; or one
    /// that names no command.
    Decision { sees_command: Option<bool> },
}

/// Whether the principal holding `capabilities` reads a problem about this
/// (`spec/protocol/operations.md`, who reads a problem): a run's, when it reads the run with
/// `run.status`; an occurrence's, with `runs.observe_scheduled` or `runs.observe_all`; a refused
/// decision about a command, when it may call these operations and sees the command; and one
/// that names no command, with `runs.observe_all` alone.
pub fn reads(capabilities: &[Capability], about: About) -> bool {
    let observes = |capability| capabilities.contains(&capability);
    match about {
        About::Run {
            requested_it,
            scheduled,
        } => observation::reach(capabilities, requested_it, scheduled).is_some(),
        About::Occurrence => {
            observes(Capability::RunsObserveScheduled) || observes(Capability::RunsObserveAll)
        }
        About::Decision {
            sees_command: Some(sees),
        } => {
            sees && (observes(Capability::RunsObserveOwn)
                || observes(Capability::RunsObserveScheduled)
                || observes(Capability::RunsObserveAll))
        }
        About::Decision { sees_command: None } => observes(Capability::RunsObserveAll),
    }
}

/// What a problem points at, read with the store held.
struct Facts {
    /// The run a run's problem names, or an occurrence's claim created.
    run: Option<RunRow>,
    /// The run's origin, which says who reads it.
    origin: Option<RunRow>,
    /// A step run's flow run and step.
    flow_step: Option<(String, String)>,
    occurrence: Option<overcoil_store::problems::ProblemOccurrence>,
}

fn facts_of(store: &Store, row: &ProblemRow) -> Result<Facts, StoreError> {
    let occurrence = match &row.occurrence {
        Some((schedule_id, revision, due_at)) => {
            store.problem_occurrence(schedule_id, *revision, *due_at)?
        }
        None => None,
    };
    // An occurrence's problem reads the run its claim created from the occurrence.
    let run_id = row.run_id.clone().or_else(|| {
        occurrence
            .as_ref()
            .and_then(|occurrence| occurrence.run_id.clone())
    });
    let run = match &run_id {
        Some(run_id) => store.run(run_id)?,
        None => None,
    };
    let origin = match &run {
        Some(run) => Some(ops::origin_of(store, run)?),
        None => None,
    };
    let flow_step = match &run {
        Some(run) if run.requested_by == "flow" => store
            .step_parent(&run.run_id)?
            .map(|parent| (parent.instance.flow_run_id, parent.instance.step)),
        _ => None,
    };
    Ok(Facts {
        run,
        origin,
        flow_step,
        occurrence,
    })
}

/// Whether the caller reads the problem, from what it points at.
fn visible(caller: &Caller, catalogue: &Catalogue, row: &ProblemRow, facts: &Facts) -> bool {
    if caller.is_app() {
        return true;
    }
    let about = match row.kind.as_str() {
        kind::RUN_REJECTED | kind::RUN_FAILED => match &facts.origin {
            Some(origin) => About::Run {
                requested_it: caller.requested(origin),
                scheduled: origin.requested_by == "schedule",
            },
            // A run that can't be read is read by no client.
            None => return false,
        },
        kind::OCCURRENCE_BLOCKED => About::Occurrence,
        _ => About::Decision {
            sees_command: row.command_id.as_ref().map(|command_id| {
                !caller.is_on_button()
                    || catalogue
                        .by_id(command_id)
                        .iter()
                        .any(|entry| caller.sees(entry))
            }),
        },
    };
    reads(&caller.principal.capabilities, about)
}

/// The summary of a run's command, with the title it was requested under.
fn run_command(roots: &[RegisteredRoot], run: &RunRow) -> CommandSummary {
    let root = roots
        .iter()
        .find(|registered| registered.root.root_id == run.root_id)
        .map_or(run.root_id.clone(), |registered| {
            registered.root.name.clone()
        });
    CommandSummary {
        id: run.command_id.clone(),
        root,
        name: run.name.clone(),
        title: run.title.clone(),
    }
}

/// The usual next step of an error that carries none: the registry's for its code.
fn next_step_of(error: &ProtocolError) -> Option<NextStep> {
    error
        .next_step
        .clone()
        .or_else(|| error::usual_next_step(&error.code))
}

/// The members an error object stands behind: its code, reason, message, field, details and
/// next step.
struct FromError {
    code: Option<String>,
    reason: Option<String>,
    message: String,
    field: Option<String>,
    details: Option<Map<String, Value>>,
    next_step: Option<NextStep>,
}

fn from_error(json: Option<&str>) -> Option<FromError> {
    let error: ProtocolError = serde_json::from_str(json?).ok()?;
    Some(FromError {
        reason: error
            .details
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
        next_step: next_step_of(&error),
        code: Some(error.code),
        message: error.message,
        field: error.field,
        details: Some(error.details),
    })
}

/// A problem as it is served, built from its row and what it points at.
fn serve(
    row: ProblemRow,
    facts: Facts,
    roots: &[RegisteredRoot],
    catalogue: &Catalogue,
) -> Problem {
    let kind = match row.kind.as_str() {
        kind::DECISION_REFUSED => ProblemKind::DecisionRefused,
        kind::RUN_REJECTED => ProblemKind::RunRejected,
        kind::RUN_FAILED => ProblemKind::RunFailed,
        _ => ProblemKind::OccurrenceBlocked,
    };
    let catalogued = |command_id: &str| {
        catalogue
            .by_id(command_id)
            .first()
            .map(|entry| ops::summary(entry))
    };
    let command = match (&facts.run, &row.command_id) {
        (Some(run), _) => Some(run_command(roots, run)),
        (None, Some(command_id)) => catalogued(command_id),
        (None, None) => None,
    };
    let unreadable = || FromError {
        code: None,
        reason: None,
        message: "The record this problem points at can\u{2019}t be read.".to_owned(),
        field: None,
        details: None,
        next_step: None,
    };
    let mut failure = None;
    let read = match kind {
        ProblemKind::DecisionRefused => from_error(row.error_json.as_deref()),
        ProblemKind::RunRejected => facts
            .run
            .as_ref()
            .and_then(|run| from_error(run.rejection_json.as_deref())),
        ProblemKind::RunFailed => facts.run.as_ref().map(|run| {
            failure = ops::process_outcome(run).map(|outcome| ProblemFailure {
                exit_code: outcome.exit_code,
                signal: outcome.signal,
                spawn_error: outcome.spawn_error,
            });
            FromError {
                code: None,
                reason: Some(run.state.clone()),
                message: crate::history::run_summary(run),
                field: None,
                details: None,
                next_step: Some(error::action_step("fix_file")),
            }
        }),
        ProblemKind::OccurrenceBlocked => facts.occurrence.as_ref().map(|occurrence| {
            let rejection = facts
                .run
                .as_ref()
                .filter(|run| run.state == "rejected")
                .and_then(|run| from_error(run.rejection_json.as_deref()));
            match rejection {
                Some(rejection) => FromError {
                    reason: occurrence.reason.clone(),
                    ..rejection
                },
                None => {
                    let name = crate::history::command_name(catalogue, &occurrence.command_id);
                    FromError {
                        code: None,
                        reason: occurrence.reason.clone(),
                        message: crate::history::occurrence_summary(
                            &name,
                            &occurrence.outcome,
                            occurrence.reason.as_deref(),
                            1,
                        ),
                        field: None,
                        details: None,
                        next_step: None,
                    }
                }
            }
        }),
    }
    .unwrap_or_else(unreadable);
    Problem {
        problem_id: row.problem_id,
        kind,
        recorded_at: to_time(row.recorded_at),
        command,
        run_id: row
            .run_id
            .or_else(|| facts.run.as_ref().map(|run| run.run_id.clone())),
        flow_step: facts
            .flow_step
            .map(|(flow_run_id, step)| ProblemFlowStep { flow_run_id, step }),
        occurrence: row
            .occurrence
            .map(|(schedule_id, revision, due_at)| ProblemOccurrence {
                schedule_id,
                revision: u64::try_from(revision).unwrap_or(0),
                due_at: to_time(due_at),
            }),
        decision: match (row.decision, row.stage.as_deref()) {
            (Some(operation), Some("challenge")) => Some(ProblemDecision {
                operation,
                stage: ProblemStage::Challenge,
            }),
            (Some(operation), Some(_)) => Some(ProblemDecision {
                operation,
                stage: ProblemStage::Decision,
            }),
            _ => None,
        },
        code: read.code,
        reason: read.reason,
        message: read.message,
        field: read.field,
        details: read.details,
        next_step: read.next_step,
        failure,
        resolved_at: row.resolved_at.map(to_time),
        resolved_by: row.resolved_by.as_deref().and_then(|by| {
            ProblemResolution::ALL
                .iter()
                .copied()
                .find(|resolution| resolution.as_str() == by)
        }),
    }
}

/// How many rows one read of the store takes while a page fills with what the caller reads.
const READ_BATCH: usize = 200;

/// A cursor's place: the instant and the problem ID of the problem the page ended with.
fn place(at: i64, problem_id: &str) -> String {
    format!("{at}:{problem_id}")
}

fn read_place(place: &str) -> Result<(i64, String), Box<ProtocolError>> {
    let (at, problem_id) = place
        .split_once(':')
        .ok_or_else(ops::not_this_listings_cursor)?;
    let at = at.parse().map_err(|_| ops::not_this_listings_cursor())?;
    if !crate::ids::is_id(problem_id, PROBLEM_PREFIX) {
        return Err(ops::not_this_listings_cursor());
    }
    Ok((at, problem_id.to_owned()))
}

/// Logs each problem recorded since the last one the runtime log recorded, with its code, or its
/// reason when it has none (`spec/storage/runtime-log.md`). Called with the store held after
/// every store operation, so each is logged once, after the commit that recorded it. A read that
/// fails logs nothing now, and the problems it would have read are logged after the next
/// operation.
pub(crate) fn log_recorded(shared: &Shared, store: &Store) {
    use std::sync::atomic::Ordering;
    if !shared.log.is_enabled() {
        return;
    }
    let after = shared.log_position.load(Ordering::SeqCst);
    let Ok(rows) = store.problems_after(after, 64) else {
        return;
    };
    for (position, row) in rows {
        let (problem_id, kind) = (row.problem_id.clone(), row.kind.clone());
        let code = facts_of(store, &row).ok().and_then(|facts| {
            let problem = serve(row, facts, &[], &Catalogue::default());
            problem.code.or(problem.reason)
        });
        shared
            .log
            .record(&crate::runtime_log::Event::ProblemRecorded {
                problem_id,
                kind,
                code,
            });
        shared.log_position.store(position, Ordering::SeqCst);
    }
}

pub(crate) async fn problem_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(list(shared, caller, params).await)
}

async fn list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ProblemListParams = parse_params(params)?;
    let kinds = params
        .kinds
        .clone()
        .unwrap_or_else(|| ProblemKind::ALL.to_vec());
    let distinct = kinds
        .iter()
        .enumerate()
        .all(|(index, kind)| !kinds[..index].contains(kind));
    if kinds.is_empty() || !distinct {
        return Err(error::error(
            "invalid_params",
            "kinds lists at least one kind, each once.",
            Some("/params/kinds"),
            json!({}),
        ));
    }
    let paging = KeyedPaging::read(
        caller,
        "problem.list",
        &ProblemListParams {
            page: None,
            ..params.clone()
        },
        params.page.as_ref(),
    )?;
    let catalogue = shared.catalogue();
    let command_id = match params.command.clone().flatten() {
        None => None,
        Some(reference) => {
            let (entry, _) = resolve(caller, &catalogue, &reference)?;
            // An entry without an ID has had nothing go wrong under it.
            match &entry.id {
                Some(id) => Some(id.clone()),
                None => {
                    return ops::to_map(&Listing::<Problem> {
                        items: Vec::new(),
                        next_cursor: None,
                    });
                }
            }
        }
    };
    let state = match params.state.unwrap_or(ProblemState::Open) {
        ProblemState::Open => overcoil_store::problems::ProblemState::Open,
        ProblemState::Resolved => overcoil_store::problems::ProblemState::Resolved,
        ProblemState::All => overcoil_store::problems::ProblemState::All,
    };
    let mut query = ProblemQuery {
        kinds: kinds.iter().map(|kind| kind.as_str().to_owned()).collect(),
        command_id,
        state,
        after: paging.after.as_deref().map(read_place).transpose()?,
        limit: READ_BATCH,
    };
    let limit = paging.limit;
    let reader = caller.clone();
    let read_catalogue = Arc::clone(&catalogue);
    // Rows are read in batches until the page and one more are found, which says whether any
    // remain, or the log ends; rows the caller can't read are passed over.
    let found = shared
        .with_store(move |store| {
            let mut found: Vec<(ProblemRow, Facts)> = Vec::new();
            loop {
                let rows = store.problems(&query)?;
                let exhausted = rows.len() < query.limit;
                let last = rows
                    .last()
                    .map(|row| (row.recorded_at, row.problem_id.clone()));
                for row in rows {
                    let facts = facts_of(store, &row)?;
                    if visible(&reader, &read_catalogue, &row, &facts) {
                        found.push((row, facts));
                        if found.len() > limit {
                            return Ok(found);
                        }
                    }
                }
                match last {
                    Some(last) if !exhausted => query.after = Some(last),
                    _ => return Ok::<_, StoreError>(found),
                }
            }
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let more = found.len() > limit;
    let mut found = found;
    found.truncate(limit);
    let next = if more {
        found
            .last()
            .map(|(row, _)| place(row.recorded_at, &row.problem_id))
    } else {
        None
    };
    let roots = shared.roots();
    let items = found
        .into_iter()
        .map(|(row, facts)| serve(row, facts, &roots, &catalogue))
        .collect();
    ops::to_map(&paging.page(items, next))
}

pub(crate) async fn problem_show(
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
    let params: ProblemShowParams = parse_params(params)?;
    if !crate::ids::is_id(&params.problem_id, PROBLEM_PREFIX) {
        return Err(error::error(
            "invalid_params",
            "problem_id is a problem ID.",
            Some("/params/problem_id"),
            json!({}),
        ));
    }
    let catalogue = shared.catalogue();
    let reader = caller.clone();
    let read_catalogue = Arc::clone(&catalogue);
    let problem_id = params.problem_id.clone();
    let found = shared
        .with_store(move |store| {
            let Some(row) = store.problem(&problem_id)? else {
                return Ok(None);
            };
            let facts = facts_of(store, &row)?;
            Ok::<_, StoreError>(
                visible(&reader, &read_catalogue, &row, &facts).then_some((row, facts)),
            )
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    // A problem the caller may not read is reported as one that doesn't exist.
    let Some((row, facts)) = found else {
        return Err(error::error(
            "not_found",
            "No problem with that ID.",
            Some("/params/problem_id"),
            json!({"resource": "problem"}),
        ));
    };
    let roots = shared.roots();
    ops::to_map(&ProblemShowResult {
        problem: serve(row, facts, &roots, &catalogue),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(code: &str, details: Value) -> ProtocolError {
        *error::error(code, "refused", None, details)
    }

    fn params(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_challenge_naming_no_single_decision_records_nothing() {
        let error = refusal("invalid_params", json!({}));
        assert_eq!(
            recorded_refusal("decision.challenge", &params(json!({})), &error),
            None
        );
        assert_eq!(
            recorded_refusal(
                "decision.challenge",
                &params(json!({"retention": {}, "secret_set": {"slot": "fake-slot"}})),
                &error
            ),
            None
        );
    }

    #[test]
    fn a_decision_naming_several_commands_takes_its_errors_or_none() {
        let both = params(json!({
            "decision": {"command_id": "a"},
            "readmit": [{"command_id": "b"}]
        }));
        let named = refusal("reacknowledgment_refused", json!({"command_id": "b"}));
        assert_eq!(
            recorded_refusal("decision.admit", &both, &named)
                .unwrap()
                .command_id
                .as_deref(),
            Some("b")
        );
        let unnamed = refusal("approval_differs", json!({}));
        assert_eq!(
            recorded_refusal("decision.admit", &both, &unnamed)
                .unwrap()
                .command_id,
            None
        );
    }

    #[test]
    fn an_error_that_would_echo_a_value_is_never_recorded() {
        let echoed = refusal("invalid_params", json!({"seen": "fake-secret-value-0002"}));
        assert_eq!(
            recorded_refusal(
                "decision.secret_set",
                &params(json!({"slot": "fake-slot", "value": "fake-secret-value-0002"})),
                &echoed
            ),
            None
        );
    }

    #[test]
    fn a_fault_and_the_reads_record_nothing() {
        let fault = refusal("internal_error", json!({}));
        assert_eq!(
            recorded_refusal("decision.admit", &params(json!({})), &fault),
            None
        );
        let refused = refusal("invalid_params", json!({}));
        for op in DECIDE_NOTHING {
            assert_eq!(recorded_refusal(op, &params(json!({})), &refused), None);
        }
    }

    #[test]
    fn a_decision_decides_the_commands_it_names() {
        let decided = deciding(
            "decision.admit",
            &params(json!({"decision": {"command_id": "b"}, "readmit": [{"command_id": "a"}]})),
        )
        .unwrap();
        assert_eq!(decided.commands, ["a", "b"]);
        assert_eq!(deciding("decision.challenge", &params(json!({}))), None);
        assert_eq!(deciding("settings.set", &params(json!({}))), None);
    }
}
