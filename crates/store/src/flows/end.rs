//! The transactions that end step runs and flows: `step.ready`, `step.finish` with a poll's
//! attempts, `flow.cancel`, `flow.deadline`, `flow.lockdown`, `cleanup.skip` and `flow.settle`.

use std::collections::{HashMap, HashSet};

use rusqlite::{TransactionBehavior, params};

use super::begin::insert_settled;
use super::{
    FlowClock, FlowPoint, Instance, InstanceRow, Lane, ParkedOn, Settlement, SkipReason,
    StepRunRow, StoppedBy, attempt_in_flight, attempts_of, instance_holding, runs_of_instance,
    select_flow_run, select_instance, select_step_run, settle_instance, stamp_enclosing, stop_at,
    stopped_by,
};
use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::{Finish, RunChange, is_terminal, select_run, state_change, write_finish};

/// What becomes of an instance once its step run, or a sub-flow's run, ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepNext {
    /// It settles `ran`, failed or not.
    Settle { failed: bool },
    /// A retry its step allows: `pending` when the delay is 0, otherwise parked on
    /// `next_attempt` until the delay passes on the flow's clock.
    Retry { delay_ms: i64 },
}

/// How a poll's attempt ended: its record's state, its end and whether its `until` held over
/// its accepted outputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptEnd {
    pub state: String,
    pub ended_at: i64,
    pub until_held: Option<bool>,
    /// Present exactly when `state` is `rejected`.
    pub rejection_json: Option<String>,
}

/// What a poll does after an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollNext {
    /// The attempt failed, its `until` held or `max_seconds` passed: the poll's run ends with
    /// this attempt's outcome and result, with `stopped_by` when `stopped` names what stopped
    /// it, and the instance settles `ran`.
    End {
        finish: Box<Finish>,
        failed: bool,
        stopped: Option<StoppedBy>,
    },
    /// The instance parks on `next_attempt` for the interval; the run stays `running`.
    Park { interval_ms: i64 },
}

/// One step run `flow.cancel` reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelledStep {
    pub run_id: String,
    /// Whether the run ended in the commit: it was before its boundary, or a poll's run between
    /// its attempts. Otherwise the cancellation is recorded and the runtime stops its process.
    pub ended: bool,
}

/// What `flow.cancel` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowCancelOutcome {
    /// The run is no flow's run past its boundary that is still `running`; nothing was written.
    NotRunning,
    Cancelled {
        /// The flow's run already had a cancellation recorded; none for a cancellation of steps.
        flow_already_requested: Option<bool>,
        /// The step runs the commit cancelled or recorded a cancellation on, at every depth of
        /// sub-flows.
        step_runs: Vec<CancelledStep>,
        /// The step runs in flight that already had a cancellation recorded.
        already_requested: Vec<String>,
    },
}

/// What `cleanup.skip` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupSkipOutcome {
    /// The run is no flow's run past its boundary that is still `running`; nothing was written.
    NotRunning,
    Skipped {
        /// Whether the flow's cancellation was requested before the decision. When it was, the
        /// decision cancels nothing more, so a clean-up step claimed since runs to its end.
        flow_already_requested: bool,
        /// The step runs the decision's cancellation reached, at every depth of sub-flows, as
        /// `flow.cancel` reaches them; none when the cancellation was requested already.
        step_runs: Vec<CancelledStep>,
        /// The step runs in flight that already had a cancellation recorded.
        already_requested: Vec<String>,
        /// The clean-up instances the commit settled skipped, in the order they were named.
        skipped: Vec<Instance>,
    },
}

/// What `flow.deadline` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeadlineOutcome {
    /// The run is no flow's run past its boundary that is still `running`.
    NotRunning,
    /// The deadline isn't due on the flow's clock.
    NotDue,
    /// The deadline stop had already committed.
    AlreadyStopped,
    /// The stop committed; these step runs past their boundaries, at every depth of sub-flows,
    /// are the runtime's to stop.
    Stopped { stopping: Vec<String> },
}

/// What `flow.lockdown` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockdownOutcome {
    /// The run is no flow's run past its boundary that is still `running`.
    NotRunning,
    /// The store observed no lockdown.
    NotInLockdown,
    /// The run had its lockdown recorded already.
    AlreadyRecorded,
    /// The lockdown is recorded on the run.
    Recorded,
}

/// One artifact `keep` keeps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeptArtifact {
    pub run_id: String,
    pub path: String,
}

/// What the engine composed for a flow's end from its rows (`spec/results/flows.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposedFlow {
    /// The flow result document.
    pub result_json: String,
    /// The flow result's task status.
    pub result_status: Option<String>,
    /// For a flow that declares outputs, whether every one is available; none otherwise.
    pub outputs_accepted: Option<bool>,
    pub continued_past_failure: bool,
    /// The deliverables of the steps `keep` names.
    pub kept: Vec<KeptArtifact>,
    /// The sub-flow runs whose steps `keep` names, which keep what their own end left.
    pub kept_flows: Vec<String>,
}

/// A flow's end, as `flow.settle` writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowEnd {
    /// The state by `spec/results/flows.md`'s rows 2 to 5; a committed deadline stop makes it
    /// `timed_out` whatever this says.
    pub state: String,
    pub composed: ComposedFlow,
    /// For a sub-flow, how its instance in its parent settles.
    pub parent: StepNext,
}

/// The outputs a flow result reports, as JSON text, or none while they are null.
fn reported_outputs(composed: &ComposedFlow) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(&composed.result_json)
        .ok()?
        .get("outputs")
        .filter(|outputs| outputs.is_object())
        .map(serde_json::Value::to_string)
}

/// What `flow.settle` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowSettleOutcome {
    /// The run is no flow's run past its boundary that is still `running`; nothing was written.
    NotRunning,
    /// An instance it began hasn't settled; nothing was written.
    Unsettled,
    /// The flow's run ended in `state`; these artifacts were marked removed with `flow_ended`,
    /// and their files are the runtime's to delete.
    Ended {
        state: String,
        removed: Vec<KeptArtifact>,
    },
}

const FLOW_STATES: [&str; 5] = [
    "succeeded",
    "failed",
    "cancelled",
    "timed_out",
    "interrupted_unknown",
];

/// Ends the poll's run of `instance` that is between its attempts, which has no process: a
/// `queued` attempt record is `cancelled`, and a run with no attempt record in `starting` or
/// `running` ends in `state` with `stopped_by`. The instance is parked on `next_attempt`, or
/// pending again once that park ended or a restart cancelled its queued record. Answers the run
/// change to record, or none when no poll's run of the instance is between its attempts.
pub(crate) fn end_poll_between_attempts(
    tx: &rusqlite::Connection,
    instance: &Instance,
    state: &str,
    by: StoppedBy,
    at: i64,
) -> Result<Option<RunChange>, StoreError> {
    let Some(last) = runs_of_instance(tx, instance)?.into_iter().last() else {
        return Ok(None);
    };
    let Some(run) = select_run(tx, &last.run_id)? else {
        return Ok(None);
    };
    if run.state != "running" || attempts_of(tx, &run.run_id)?.is_empty() {
        return Ok(None);
    }
    tx.execute(
        "UPDATE poll_attempts SET state = 'cancelled', ended_at = ?2
         WHERE run_id = ?1 AND state = 'queued'",
        params![run.run_id, at],
    )?;
    if attempt_in_flight(tx, &run.run_id)?.is_some() {
        return Ok(None);
    }
    tx.execute(
        "UPDATE runs SET state = ?2, ended_at = ?3 WHERE run_id = ?1",
        params![run.run_id, state, at],
    )?;
    stopped_by(tx, &run.run_id, by)?;
    crate::problems::run_ended(tx, &run.run_id, at)?;
    Ok(Some(state_change(
        &run.run_id,
        &run.command_id,
        state,
        Some(at),
        None,
    )))
}

/// Gives an instance whose run ended its next state.
pub(crate) fn apply_next(
    tx: &rusqlite::Connection,
    instance: &Instance,
    next: StepNext,
    now: &FlowClock,
    at: i64,
) -> Result<(), StoreError> {
    match next {
        StepNext::Settle { failed } => {
            settle_instance(tx, instance, Settlement::Ran { failed }, at)?;
        }
        StepNext::Retry { delay_ms } if delay_ms <= 0 => {
            tx.execute(
                "UPDATE flow_steps SET lane = 'pending', active_run_id = NULL, parked_on = NULL,
                    parked_at = NULL, until_boot = NULL, until_continuous_ms = NULL,
                    until_at = NULL
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                params![instance.flow_run_id, instance.step, instance.items_json()?],
            )?;
        }
        StepNext::Retry { delay_ms } => park_next_attempt(tx, instance, now, delay_ms)?,
    }
    Ok(())
}

/// Parks an instance on `next_attempt` from the clock's instant for `delay_ms`.
fn park_next_attempt(
    tx: &rusqlite::Connection,
    instance: &Instance,
    now: &FlowClock,
    delay_ms: i64,
) -> Result<(), StoreError> {
    let until = now.after(delay_ms);
    tx.execute(
        "UPDATE flow_steps SET lane = 'parked', active_run_id = NULL,
            parked_on = 'next_attempt', parked_at = ?4, until_boot = ?5,
            until_continuous_ms = ?6, until_at = ?7
         WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
        params![
            instance.flow_run_id,
            instance.step,
            instance.items_json()?,
            now.wall_ms,
            until.boot,
            until.continuous_ms,
            until.at
        ],
    )?;
    Ok(())
}

/// The step runs of `flow_run_id` that aren't detached, in the order they were claimed.
fn attached_runs(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
) -> Result<Vec<StepRunRow>, StoreError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {} FROM flow_step_runs WHERE flow_run_id = ?1 AND detached = 0 ORDER BY rowid",
        super::STEP_RUN_COLUMNS
    ))?;
    let rows = statement
        .query_map([flow_run_id], super::read_step_run)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Whether `run_id` is a flow's run past its boundary.
fn is_flow(tx: &rusqlite::Connection, run_id: &str) -> Result<bool, StoreError> {
    Ok(select_flow_run(tx, run_id)?.is_some())
}

/// Whether the poll's run is between its attempts: `running`, with attempt records and none in
/// `starting` or `running`.
fn between_attempts(
    tx: &rusqlite::Connection,
    run_id: &str,
    state: &str,
) -> Result<bool, StoreError> {
    if state != "running" || attempts_of(tx, run_id)?.is_empty() {
        return Ok(false);
    }
    Ok(attempt_in_flight(tx, run_id)?.is_none_or(|attempt| attempt.state == "queued"))
}

/// The instances of a flow that haven't settled.
pub(crate) fn unsettled(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
) -> Result<Vec<InstanceRow>, StoreError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {} FROM flow_steps WHERE flow_run_id = ?1 AND lane <> 'settled' ORDER BY rowid",
        super::INSTANCE_COLUMNS
    ))?;
    let rows = statement
        .query_map([flow_run_id], super::read_instance)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Every instance of a flow's run, in the order they were recorded.
pub(crate) fn instances_of(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
) -> Result<Vec<InstanceRow>, StoreError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {} FROM flow_steps WHERE flow_run_id = ?1 ORDER BY rowid",
        super::INSTANCE_COLUMNS
    ))?;
    let rows = statement
        .query_map([flow_run_id], super::read_instance)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The rows of a flow's run that hold others, each with every row it holds, as `enclosing`
/// names the rows an instance sits in (`FlowRecovery::enclosing`).
pub(crate) fn held_rows(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    enclosing: &mut dyn FnMut(&Instance) -> Vec<Instance>,
) -> Result<HashMap<Instance, Vec<Instance>>, StoreError> {
    let mut held: HashMap<Instance, Vec<Instance>> = HashMap::new();
    for row in &instances_of(tx, flow_run_id)? {
        for whole in enclosing(&row.instance) {
            held.entry(whole).or_default().push(row.instance.clone());
        }
    }
    Ok(held)
}

/// Whether the latest step run of `instance` that isn't detached reported ready.
fn reported_ready(tx: &rusqlite::Connection, instance: &Instance) -> Result<bool, StoreError> {
    Ok(runs_of_instance(tx, instance)?
        .iter()
        .rev()
        .find(|run| !run.detached())
        .is_some_and(|run| run.ready_at.is_some()))
}

/// Settles each pending row of `held` `ran` once every row it holds has settled, innermost
/// first: a fan-out's row as a whole, whose list was read, and a scope's item, whose services or
/// inner steps were reached since it holds a row, as a stop by `step.settle` settles them. Each
/// one failed when a row it holds failed, and a scope's item also when one of its services, which
/// `service` answers, never reported ready. A row that holds one still unsettled stays `pending`,
/// for `step.settle` to settle once it has (`spec/storage/transactions.md`, flow.deadline and
/// recover).
pub(crate) fn settle_holding(
    tx: &rusqlite::Connection,
    held: &HashMap<Instance, Vec<Instance>>,
    service: &mut dyn FnMut(&Instance) -> bool,
    now_ms: i64,
) -> Result<(), StoreError> {
    let mut holding: Vec<(&Instance, &Vec<Instance>)> = held.iter().collect();
    // An outer row holds each row an inner one holds and the inner one too, so it holds more.
    holding.sort_by(|(a, inside_a), (b, inside_b)| {
        (inside_a.len(), &a.step, &a.items).cmp(&(inside_b.len(), &b.step, &b.items))
    });
    'rows: for (whole, inside) in holding {
        let Some(row) = select_instance(tx, whole)? else {
            continue;
        };
        if row.lane != Lane::Pending {
            continue;
        }
        let fan_out = inside.iter().any(|member| member.step == whole.step);
        let mut failed = false;
        for member in inside {
            let Some(member_row) = select_instance(tx, member)? else {
                continue;
            };
            if member_row.lane != Lane::Settled {
                continue 'rows;
            }
            failed |= member_row.settlement.is_some_and(Settlement::failed);
            if !fan_out && service(member) {
                failed |= !reported_ready(tx, member)?;
            }
        }
        settle_instance(tx, whole, Settlement::Ran { failed }, now_ms)?;
    }
    Ok(())
}

/// Marks removed with `flow_ended`, at `at`, every artifact not yet removed of the flow's step
/// runs that `kept` doesn't keep, leaving out detached runs and everything under a sub-flow in
/// `kept_flows`; a sub-flow's steps not kept are marked at every depth.
fn mark_flow_artifacts(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    kept: &HashSet<KeptArtifact>,
    kept_flows: &HashSet<String>,
    at: i64,
    removed: &mut Vec<KeptArtifact>,
) -> Result<(), StoreError> {
    for step_run in attached_runs(tx, flow_run_id)? {
        if is_flow(tx, &step_run.run_id)? {
            if !kept_flows.contains(&step_run.run_id) {
                mark_flow_artifacts(
                    tx,
                    &step_run.run_id,
                    &HashSet::new(),
                    &HashSet::new(),
                    at,
                    removed,
                )?;
            }
            continue;
        }
        let paths: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT path FROM artifacts WHERE run_id = ?1 AND removed_at IS NULL ORDER BY path",
            )?;
            statement
                .query_map([&step_run.run_id], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for path in paths {
            let artifact = KeptArtifact {
                run_id: step_run.run_id.clone(),
                path,
            };
            if kept.contains(&artifact) {
                continue;
            }
            tx.execute(
                "UPDATE artifacts SET removed_at = ?3, removal_reason = 'flow_ended'
                 WHERE run_id = ?1 AND path = ?2",
                params![artifact.run_id, artifact.path, at],
            )?;
            removed.push(artifact);
        }
    }
    Ok(())
}

/// Ends a flow's run in `state` at `at`, as `flow.settle` steps 1 to 3 end it: its state with
/// `result_file` `composed`, its flow result, its flag, the artifacts `keep` doesn't keep marked,
/// and its leases released. Answers the marked artifacts and the run change.
pub(crate) fn end_flow_in(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    state: &str,
    composed: &ComposedFlow,
    at: i64,
) -> Result<(Vec<KeptArtifact>, RunChange), StoreError> {
    if !FLOW_STATES.contains(&state) {
        return Err(StoreError::Invalid {
            what: format!("a flow ending in {state}"),
        });
    }
    tx.execute(
        "UPDATE runs SET state = ?2, ended_at = ?3, result_file = 'composed', result_status = ?4,
            outputs_accepted = ?5
         WHERE run_id = ?1",
        params![
            flow_run_id,
            state,
            at,
            composed.result_status,
            composed.outputs_accepted.map(i64::from)
        ],
    )?;
    crate::problems::run_ended(tx, flow_run_id, at)?;
    tx.execute(
        "INSERT INTO run_results (run_id, result_json, diagnostics_json, read_at)
         VALUES (?1, ?2, '[]', ?3)",
        params![flow_run_id, composed.result_json, at],
    )?;
    tx.execute(
        "UPDATE flow_runs SET continued_past_failure = ?2 WHERE run_id = ?1",
        params![flow_run_id, i64::from(composed.continued_past_failure)],
    )?;
    let kept: HashSet<KeptArtifact> = composed.kept.iter().cloned().collect();
    let kept_flows: HashSet<String> = composed.kept_flows.iter().cloned().collect();
    let mut removed = Vec::new();
    mark_flow_artifacts(tx, flow_run_id, &kept, &kept_flows, at, &mut removed)?;
    tx.execute(
        "DELETE FROM flow_leases WHERE flow_run_id = ?1",
        [flow_run_id],
    )?;
    // What its step runs reported for it lasts as long as the flow's run.
    tx.execute(
        "UPDATE flow_step_runs SET outputs_json = NULL, deliverables_json = NULL
         WHERE flow_run_id = ?1",
        [flow_run_id],
    )?;
    let command_id = super::command_of(tx, flow_run_id)?;
    Ok((
        removed,
        state_change(flow_run_id, &command_id, state, Some(at), None),
    ))
}

/// Whether the run is a flow's run past its boundary that is still `running`.
fn running_flow(tx: &rusqlite::Connection, run_id: &str) -> Result<bool, StoreError> {
    Ok(is_flow(tx, run_id)? && select_run(tx, run_id)?.is_some_and(|run| run.state == "running"))
}

/// The cancel transaction's write on a run before its boundary: `cancelled` with the
/// cancellation, its pending confirmation `invalidated` and its occurrence blocked.
fn cancel_before_boundary(
    tx: &rusqlite::Connection,
    run_id: &str,
    principal_id: Option<&str>,
    at: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE runs SET state = 'cancelled', cancel_requested_at = ?2, cancel_principal_id = ?3,
            cancel_before_dispatch = 1, ended_at = ?2
         WHERE run_id = ?1",
        params![run_id, at, principal_id],
    )?;
    tx.execute(
        "UPDATE confirmations SET state = 'invalidated' WHERE run_id = ?1 AND state = 'pending'",
        [run_id],
    )?;
    tx.execute(
        "UPDATE occurrences SET outcome = 'blocked', reason = 'cancelled'
         WHERE run_id = ?1 AND outcome = 'queued'",
        [run_id],
    )?;
    tx.execute(
        "UPDATE poll_attempts SET state = 'cancelled', ended_at = ?2
         WHERE run_id = ?1 AND state = 'queued'",
        params![run_id, at],
    )?;
    Ok(())
}

/// The cancel transaction's write on a run past its boundary: the cancellation recorded.
fn record_cancel(
    tx: &rusqlite::Connection,
    run_id: &str,
    principal_id: Option<&str>,
    at: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE runs SET cancel_requested_at = ?2, cancel_principal_id = ?3,
            cancel_before_dispatch = 0
         WHERE run_id = ?1",
        params![run_id, at, principal_id],
    )?;
    Ok(())
}

/// What a cancellation collects across the step runs it reaches.
#[derive(Default)]
struct Cancellation {
    step_runs: Vec<CancelledStep>,
    already: Vec<String>,
    changes: Vec<RunChange>,
    /// The flows' runs whose step rows it changed: those of each step run it ended.
    flows: Vec<String>,
}

/// The cancel transaction's write on a flow's run past its boundary, and on every step run of it
/// that hasn't ended, as `flow.cancel` writes them for the flow's run. Answers whether a
/// cancellation of the flow's run was recorded already.
fn cancel_flow_run(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    principal_id: Option<&str>,
    at: i64,
    out: &mut Cancellation,
) -> Result<bool, StoreError> {
    let already = select_run(tx, flow_run_id)?.is_some_and(|run| run.cancel_requested_at.is_some());
    if !already {
        record_cancel(tx, flow_run_id, principal_id, at)?;
    }
    cancel_step_runs(tx, attached_runs(tx, flow_run_id)?, principal_id, at, out)?;
    Ok(already)
}

/// Whether `run_id` is `flow_run_id` or the run of a sub-flow under it, at any depth.
fn within_flow(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    run_id: &str,
) -> Result<bool, StoreError> {
    let mut current = run_id.to_owned();
    loop {
        if current == flow_run_id {
            return Ok(true);
        }
        match select_step_run(tx, &current)? {
            Some(parent) if !parent.detached() => current = parent.instance.flow_run_id,
            _ => return Ok(false),
        }
    }
}

/// Cancels each step run in `targets` that hasn't ended, as `flow.cancel` cancels a step run,
/// and every step run in flight of a sub-flow among them.
fn cancel_step_runs(
    tx: &rusqlite::Connection,
    targets: Vec<StepRunRow>,
    principal_id: Option<&str>,
    at: i64,
    out: &mut Cancellation,
) -> Result<(), StoreError> {
    for target in targets {
        let Some(run) = select_run(tx, &target.run_id)? else {
            continue;
        };
        if is_terminal(&run.state) {
            continue;
        }
        if run.cancel_requested_at.is_some() {
            out.already.push(run.run_id);
            continue;
        }
        stopped_by(tx, &run.run_id, StoppedBy::Cancellation)?;
        let ended = if matches!(
            run.state.as_str(),
            "requested" | "awaiting_confirmation" | "queued"
        ) {
            cancel_before_boundary(tx, &run.run_id, principal_id, at)?;
            super::after_run_ended(tx, &run.run_id, super::RunEnded::Failed, at)?;
            true
        } else if between_attempts(tx, &run.run_id, &run.state)? {
            record_cancel(tx, &run.run_id, principal_id, at)?;
            tx.execute(
                "UPDATE poll_attempts SET state = 'cancelled', ended_at = ?2
                 WHERE run_id = ?1 AND state = 'queued'",
                params![run.run_id, at],
            )?;
            tx.execute(
                "UPDATE runs SET state = 'cancelled', ended_at = ?2 WHERE run_id = ?1",
                params![run.run_id, at],
            )?;
            settle_instance(tx, &target.instance, Settlement::Ran { failed: true }, at)?;
            true
        } else {
            record_cancel(tx, &run.run_id, principal_id, at)?;
            if is_flow(tx, &run.run_id)? {
                out.step_runs.push(CancelledStep {
                    run_id: run.run_id.clone(),
                    ended: false,
                });
                let inner = attached_runs(tx, &run.run_id)?;
                cancel_step_runs(tx, inner, principal_id, at, out)?;
                continue;
            }
            false
        };
        if ended {
            out.flows.push(target.instance.flow_run_id.clone());
            out.changes.push(state_change(
                &run.run_id,
                &run.command_id,
                "cancelled",
                Some(at),
                None,
            ));
        }
        out.step_runs.push(CancelledStep {
            run_id: run.run_id,
            ended,
        });
    }
    Ok(())
}

/// What a deadline stop collects across the flows it reaches, and what it reads of their blocks.
struct DeadlineStop<'a> {
    stopping: Vec<String>,
    changes: Vec<RunChange>,
    /// The flows' runs it reached: the flow's own and each sub-flow's running under it.
    flows: Vec<String>,
    /// As `FlowRecovery::enclosing`.
    enclosing: &'a mut dyn FnMut(&Instance) -> Vec<Instance>,
    /// As `FlowRecovery::service`.
    service: &'a mut dyn FnMut(&Instance) -> bool,
}

/// Commits a flow's deadline stop in its own rows, and in those of each sub-flow running under
/// it: `flow.deadline` steps 1 to 4, a row that holds others settling after them as
/// [`settle_holding`] settles it.
fn stop_at_deadline(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    at: i64,
    out: &mut DeadlineStop<'_>,
) -> Result<(), StoreError> {
    out.flows.push(flow_run_id.to_owned());
    tx.execute(
        "UPDATE flow_runs SET deadline_stopped_at = ?2
         WHERE run_id = ?1 AND deadline_stopped_at IS NULL",
        params![flow_run_id, at],
    )?;
    for step_run in attached_runs(tx, flow_run_id)? {
        let Some(run) = select_run(tx, &step_run.run_id)? else {
            continue;
        };
        if is_terminal(&run.state) {
            continue;
        }
        if matches!(
            run.state.as_str(),
            "requested" | "awaiting_confirmation" | "queued"
        ) {
            stopped_by(tx, &run.run_id, StoppedBy::FlowDeadline)?;
            cancel_before_boundary(tx, &run.run_id, None, at)?;
            super::after_run_ended(tx, &run.run_id, super::RunEnded::Failed, at)?;
            out.changes.push(state_change(
                &run.run_id,
                &run.command_id,
                "cancelled",
                Some(at),
                None,
            ));
        } else if between_attempts(tx, &run.run_id, &run.state)? {
            let queued = attempt_in_flight(tx, &run.run_id)?.is_some();
            if queued {
                out.changes.extend(end_poll_between_attempts(
                    tx,
                    &step_run.instance,
                    "timed_out",
                    StoppedBy::FlowDeadline,
                    at,
                )?);
                settle_instance(tx, &step_run.instance, Settlement::Ran { failed: true }, at)?;
            }
        } else {
            stopped_by(tx, &run.run_id, StoppedBy::FlowDeadline)?;
            if running_flow(tx, &run.run_id)? {
                stop_at_deadline(tx, &run.run_id, at, out)?;
            } else {
                out.stopping.push(run.run_id);
            }
        }
    }
    let held = held_rows(tx, flow_run_id, out.enclosing)?;
    for row in unsettled(tx, flow_run_id)? {
        if row.lane == Lane::Pending && held.contains_key(&row.instance) {
            continue;
        }
        let settlement = match (row.lane, row.parked_on) {
            (Lane::Parked, Some(ParkedOn::Person)) => Settlement::Skipped(SkipReason::FlowDeadline),
            (Lane::Pending | Lane::Parked, _) => {
                let ended = end_poll_between_attempts(
                    tx,
                    &row.instance,
                    "timed_out",
                    StoppedBy::FlowDeadline,
                    at,
                )?;
                between_attempts_settlement(
                    tx,
                    &row,
                    ended,
                    &mut out.changes,
                    SkipReason::FlowDeadline,
                )?
            }
            (Lane::Active | Lane::Settled, _) => continue,
        };
        settle_instance(tx, &row.instance, settlement, at)?;
    }
    settle_holding(tx, &held, out.service, at)
}

/// Whether a pending instance is between a retry's attempts: a run of it that isn't detached
/// crossed its boundary, so it is pending only because its step allows a retry, with no delay or
/// once its park on `next_attempt` ended. An instance whose first run hasn't crossed its
/// boundary, one a restart reopened before it included, has none.
pub(crate) fn between_retry_attempts(
    tx: &rusqlite::Connection,
    instance: &Instance,
) -> Result<bool, StoreError> {
    let crossed: i64 = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM flow_step_runs s
                        JOIN dispatch_records d ON d.run_id = s.run_id
                        WHERE s.flow_run_id = ?1 AND s.step = ?2 AND s.items_json = ?3
                          AND s.detached = 0)",
        params![instance.flow_run_id, instance.step, instance.items_json()?],
        |row| row.get(0),
    )?;
    Ok(crossed != 0)
}

/// How a pending instance, or one parked on `next_attempt`, of a flow that stops or ends
/// settles: `ran`, failed, when it is between a poll's attempts, whose run `ended` holds the end
/// of, or between a retry's attempts, parked or pending again; otherwise skipped with `skipped`.
pub(crate) fn between_attempts_settlement(
    tx: &rusqlite::Connection,
    row: &InstanceRow,
    ended: Option<RunChange>,
    changes: &mut Vec<RunChange>,
    skipped: SkipReason,
) -> Result<Settlement, StoreError> {
    Ok(match ended {
        Some(change) => {
            changes.push(change);
            Settlement::Ran { failed: true }
        }
        None if row.lane == Lane::Parked || between_retry_attempts(tx, &row.instance)? => {
            Settlement::Ran { failed: true }
        }
        None => Settlement::Skipped(skipped),
    })
}

impl Store {
    /// The `step.ready` transaction: a service's run in `running` reported ready, so its
    /// parentage row records `ready_at` and the readiness value, once. Answers whether it was
    /// recorded now.
    pub fn record_ready(
        &mut self,
        run_id: &str,
        ready_at: i64,
        ready_json: &str,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE flow_step_runs SET ready_at = ?2, ready_json = ?3
             WHERE run_id = ?1 AND ready_at IS NULL
               AND run_id IN (SELECT run_id FROM runs WHERE state = 'running')",
            params![run_id, ready_at, ready_json],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let parent = select_step_run(&tx, run_id)?;
        stop_at(crash, FlowPoint::StepReadyBeforeCommit)?;
        tx.commit()?;
        if let Some(parent) = parent {
            self.run_changes
                .push(super::steps_changed(&parent.instance.flow_run_id));
        }
        stop_at(crash, FlowPoint::StepReadyAfterCommit)?;
        Ok(true)
    }

    /// The `step.finish` transaction for a step run in `starting` or `running`: the finish
    /// transaction's writes, `stopped_by` when the decision names what stopped it
    /// ([`finished_by`]), and its instance's next state in the same commit. A detached run's instance settled when it
    /// handed the run off, so it is left as it is. Answers whether the run was in one of those
    /// states.
    pub fn finish_step(
        &mut self,
        run_id: &str,
        finish: &Finish,
        stopped: Option<StoppedBy>,
        next: StepNext,
        now: &FlowClock,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !write_finish(&tx, run_id, finish)? {
            return Ok(false);
        }
        if let Some(by) = stopped {
            finished_by(&tx, run_id, by)?;
        }
        let row = instance_holding(&tx, run_id)?;
        if let Some(row) = &row {
            apply_next(&tx, &row.instance, next, now, finish.ended_at)?;
        }
        let command_id = super::command_of(&tx, run_id)?;
        stop_at(crash, FlowPoint::StepFinishBeforeCommit)?;
        tx.commit()?;
        if let Some(row) = row {
            self.run_changes
                .push(super::steps_changed(&row.instance.flow_run_id));
        }
        self.run_changes.push(state_change(
            run_id,
            &command_id,
            &finish.state,
            Some(finish.ended_at),
            finish.rejection_json.clone(),
        ));
        stop_at(crash, FlowPoint::StepFinishAfterCommit)?;
        Ok(true)
    }

    /// The `step.finish` transaction for a poll's attempt in `starting` or `running`: the
    /// record's state, `ended_at` and `until_held`; then either the poll's run ends with the
    /// finish transaction's writes and its instance settles `ran`, or the instance parks on
    /// `next_attempt` and the run stays `running`. Answers whether an attempt was in flight past
    /// its dispatch.
    pub fn finish_poll_attempt(
        &mut self,
        run_id: &str,
        end: &AttemptEnd,
        next: &PollNext,
        now: &FlowClock,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE poll_attempts SET state = ?2, ended_at = ?3, until_held = ?4,
                rejection_json = ?5
             WHERE run_id = ?1 AND state IN ('starting', 'running')",
            params![
                run_id,
                end.state,
                end.ended_at,
                end.until_held.map(i64::from),
                end.rejection_json
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let row = instance_holding(&tx, run_id)?;
        let mut change = None;
        match next {
            PollNext::End {
                finish,
                failed,
                stopped,
            } => {
                write_finish(&tx, run_id, finish)?;
                if let Some(by) = stopped {
                    stopped_by(&tx, run_id, *by)?;
                }
                if let Some(row) = &row {
                    settle_instance(
                        &tx,
                        &row.instance,
                        Settlement::Ran { failed: *failed },
                        finish.ended_at,
                    )?;
                }
                let command_id = super::command_of(&tx, run_id)?;
                change = Some(state_change(
                    run_id,
                    &command_id,
                    &finish.state,
                    Some(finish.ended_at),
                    finish.rejection_json.clone(),
                ));
            }
            PollNext::Park { interval_ms } => {
                if let Some(row) = &row {
                    park_next_attempt(&tx, &row.instance, now, *interval_ms)?;
                }
            }
        }
        stop_at(crash, FlowPoint::StepFinishBeforeCommit)?;
        tx.commit()?;
        if let Some(row) = row {
            self.run_changes
                .push(super::steps_changed(&row.instance.flow_run_id));
        }
        self.run_changes.extend(change);
        stop_at(crash, FlowPoint::StepFinishAfterCommit)?;
        Ok(true)
    }

    /// The `flow.cancel` transaction, `run.cancel` of a flow's run after its boundary, or with
    /// `steps` of those instances' runs in flight, in one commit. For the flow's run, the
    /// cancellation recorded on it, and every step run of it that hasn't ended; with `steps`,
    /// the step runs of those instances that haven't ended. Each step run before its boundary is
    /// cancelled with `stopped_by` `cancellation` and its instance settled `ran`, failed; a
    /// poll's run between its attempts ends `cancelled` the same way, its queued attempt record
    /// with it; a run past its boundary gets the cancellation and `stopped_by` recorded, and,
    /// when it is a sub-flow's, its own step runs are cancelled the same way. Detached runs are
    /// never reached. Pending and parked instances are left to `step.settle`.
    pub fn cancel_flow(
        &mut self,
        flow_run_id: &str,
        steps: Option<&[Instance]>,
        principal_id: Option<&str>,
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<FlowCancelOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !running_flow(&tx, flow_run_id)? {
            return Ok(FlowCancelOutcome::NotRunning);
        }
        let mut cancellation = Cancellation::default();
        let flow_already_requested = match steps {
            None => Some(cancel_flow_run(
                &tx,
                flow_run_id,
                principal_id,
                at,
                &mut cancellation,
            )?),
            Some(instances) => {
                let mut targets = Vec::new();
                for instance in instances {
                    if instance.flow_run_id != flow_run_id {
                        return Err(StoreError::Invalid {
                            what: format!(
                                "an instance of {} cancelled in {flow_run_id}",
                                instance.flow_run_id
                            ),
                        });
                    }
                    targets.extend(
                        runs_of_instance(&tx, instance)?
                            .into_iter()
                            .filter(|run| !run.detached()),
                    );
                }
                cancel_step_runs(&tx, targets, principal_id, at, &mut cancellation)?;
                None
            }
        };
        stop_at(crash, FlowPoint::FlowCancelBeforeCommit)?;
        tx.commit()?;
        // A step run it ended settles its instance in its flow, a sub-flow's included.
        self.run_changes.extend(super::steps_changed_in(
            std::iter::once(flow_run_id).chain(cancellation.flows.iter().map(String::as_str)),
        ));
        self.run_changes.extend(cancellation.changes);
        stop_at(crash, FlowPoint::FlowCancelAfterCommit)?;
        Ok(FlowCancelOutcome::Cancelled {
            flow_already_requested,
            step_runs: cancellation.step_runs,
            already_requested: cancellation.already,
        })
    }

    /// The `flow.deadline` transaction, once the flow's deadline is due on the continuous clock,
    /// in one commit: `deadline_stopped_at`; each step run not past its boundary, and each
    /// queued attempt record, cancelled before dispatch with `stopped_by` `flow_deadline`, its
    /// instance settled `ran`, failed; each pending instance, and each parked on the person,
    /// skipped with `flow_deadline`, clean-up steps included; each parked on `next_attempt`, or
    /// pending between a poll's or a retry's attempts, settled `ran`, failed, a poll's run ending
    /// `timed_out` with `stopped_by` `flow_deadline`; and `stopped_by` `flow_deadline` on each
    /// step run past its boundary, with the same stop in the rows of each sub-flow running under
    /// it. A row that holds others, which `enclosing` names as `FlowRecovery::enclosing` does,
    /// settles as [`settle_holding`] settles it once each has settled, `service` answering as
    /// `FlowRecovery::service` does, and stays `pending` until then. Open offers stay open.
    pub fn stop_flow_at_deadline(
        &mut self,
        flow_run_id: &str,
        now: &FlowClock,
        enclosing: &mut dyn FnMut(&Instance) -> Vec<Instance>,
        service: &mut dyn FnMut(&Instance) -> bool,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<DeadlineOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !running_flow(&tx, flow_run_id)? {
            return Ok(DeadlineOutcome::NotRunning);
        }
        let Some(flow) = select_flow_run(&tx, flow_run_id)? else {
            return Ok(DeadlineOutcome::NotRunning);
        };
        if flow.deadline_stopped_at.is_some() {
            return Ok(DeadlineOutcome::AlreadyStopped);
        }
        if !now.is_due(&flow.deadline) {
            return Ok(DeadlineOutcome::NotDue);
        }
        let mut stop = DeadlineStop {
            stopping: Vec::new(),
            changes: Vec::new(),
            flows: Vec::new(),
            enclosing,
            service,
        };
        stop_at_deadline(&tx, flow_run_id, now.wall_ms, &mut stop)?;
        stop_at(crash, FlowPoint::FlowDeadlineBeforeCommit)?;
        tx.commit()?;
        self.run_changes.extend(super::steps_changed_in(
            stop.flows.iter().map(String::as_str),
        ));
        self.run_changes.extend(stop.changes);
        stop_at(crash, FlowPoint::FlowDeadlineAfterCommit)?;
        Ok(DeadlineOutcome::Stopped {
            stopping: stop.stopping,
        })
    }

    /// The `flow.lockdown` transaction, for a flow's run past its boundary that is still
    /// `running` while the store is in lockdown, in one commit: `lockdown_stopped_at` set to
    /// `observed_at`, the instant the runtime observed the lockdown, unless it is set already.
    /// Nothing else is written.
    pub fn record_flow_lockdown(
        &mut self,
        flow_run_id: &str,
        observed_at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<LockdownOutcome, StoreError> {
        if self.lockdown.is_none() {
            return Ok(LockdownOutcome::NotInLockdown);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !running_flow(&tx, flow_run_id)? {
            return Ok(LockdownOutcome::NotRunning);
        }
        let Some(flow) = select_flow_run(&tx, flow_run_id)? else {
            return Ok(LockdownOutcome::NotRunning);
        };
        if flow.lockdown_stopped_at.is_some() {
            return Ok(LockdownOutcome::AlreadyRecorded);
        }
        tx.execute(
            "UPDATE flow_runs SET lockdown_stopped_at = ?2 WHERE run_id = ?1",
            params![flow_run_id, observed_at],
        )?;
        stop_at(crash, FlowPoint::FlowLockdownBeforeCommit)?;
        tx.commit()?;
        stop_at(crash, FlowPoint::FlowLockdownAfterCommit)?;
        Ok(LockdownOutcome::Recorded)
    }

    /// The `cleanup.skip` transaction, `decision.skip_cleanup`, for a flow's run past its
    /// boundary that is still `running`, in one commit: unless its cancellation was requested
    /// already, the cancellation `flow.cancel` writes for the flow's run, with `principal_id` and
    /// every step run of it that hasn't ended, clean-up steps' included; then each clean-up
    /// instance in `steps`, of the flow or of a sub-flow under it, with no run claimed, settled
    /// skipped with `person_skipped`, its row inserted when it has none. An instance with a run
    /// claimed, or already settled, is left as it is. When one settles, each row of `enclosing`
    /// with no `began_at` takes `at`. An instance or an enclosing row of another flow is refused
    /// with nothing written.
    pub fn skip_cleanup(
        &mut self,
        flow_run_id: &str,
        principal_id: Option<&str>,
        steps: &[Instance],
        enclosing: &[Instance],
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<CleanupSkipOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !running_flow(&tx, flow_run_id)? {
            return Ok(CleanupSkipOutcome::NotRunning);
        }
        for instance in steps.iter().chain(enclosing) {
            if !within_flow(&tx, flow_run_id, &instance.flow_run_id)? {
                return Err(StoreError::Invalid {
                    what: format!(
                        "an instance of {} skipped in {flow_run_id}",
                        instance.flow_run_id
                    ),
                });
            }
        }
        let mut cancellation = Cancellation::default();
        let flow_already_requested =
            select_run(&tx, flow_run_id)?.is_some_and(|run| run.cancel_requested_at.is_some());
        if !flow_already_requested {
            cancel_flow_run(&tx, flow_run_id, principal_id, at, &mut cancellation)?;
        }
        let skip = Settlement::Skipped(SkipReason::PersonSkipped);
        let mut skipped = Vec::new();
        for instance in steps {
            let settled = match select_instance(&tx, instance)? {
                None => {
                    insert_settled(&tx, instance, skip, at)?;
                    true
                }
                Some(row) => {
                    matches!(row.lane, Lane::Pending | Lane::Parked)
                        && runs_of_instance(&tx, instance)?.is_empty()
                        && settle_instance(&tx, instance, skip, at)?
                }
            };
            if settled {
                skipped.push(instance.clone());
            }
        }
        if !skipped.is_empty() {
            stamp_enclosing(&tx, enclosing, at)?;
        }
        stop_at(crash, FlowPoint::CleanupSkipBeforeCommit)?;
        tx.commit()?;
        // What it skipped or stamped may be a sub-flow's, as may a step run it ended.
        let stamped = if skipped.is_empty() {
            &[][..]
        } else {
            enclosing
        };
        self.run_changes.extend(super::steps_changed_in(
            std::iter::once(flow_run_id)
                .chain(cancellation.flows.iter().map(String::as_str))
                .chain(
                    skipped
                        .iter()
                        .chain(stamped)
                        .map(|instance| instance.flow_run_id.as_str()),
                ),
        ));
        self.run_changes.extend(cancellation.changes);
        stop_at(crash, FlowPoint::CleanupSkipAfterCommit)?;
        Ok(CleanupSkipOutcome::Skipped {
            flow_already_requested,
            step_runs: cancellation.step_runs,
            already_requested: cancellation.already,
            skipped,
        })
    }

    /// The `flow.settle` transaction, once every instance the flow began has settled, in one
    /// commit: the run's state, `timed_out` when its deadline stop committed and `end.state`
    /// otherwise, with `ended_at` the clock's instant, `result_file` `composed`, the flow
    /// result's task status and its `run_results` row with empty diagnostics; its flag; every
    /// artifact of its step runs that `keep` doesn't keep marked removed with `flow_ended`; its
    /// leases released; and, for a sub-flow, its instance in its parent settled as `end.parent`
    /// says, with the flow result's outputs on its parentage row, as a step run's finish records
    /// them.
    pub fn settle_flow(
        &mut self,
        flow_run_id: &str,
        end: &FlowEnd,
        now: &FlowClock,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<FlowSettleOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !running_flow(&tx, flow_run_id)? {
            return Ok(FlowSettleOutcome::NotRunning);
        }
        if !unsettled(&tx, flow_run_id)?.is_empty() {
            return Ok(FlowSettleOutcome::Unsettled);
        }
        let deadline_stopped = select_flow_run(&tx, flow_run_id)?
            .is_some_and(|flow| flow.deadline_stopped_at.is_some());
        let state = if deadline_stopped {
            "timed_out"
        } else {
            end.state.as_str()
        };
        let at = now.wall_ms;
        let (removed, change) = end_flow_in(&tx, flow_run_id, state, &end.composed, at)?;
        let mut parent_flow = None;
        if let Some(parent) = select_step_run(&tx, flow_run_id)?
            && !parent.detached()
            && let Some(row) = instance_holding(&tx, flow_run_id)?
        {
            parent_flow = Some(row.instance.flow_run_id.clone());
            apply_next(&tx, &row.instance, end.parent, now, at)?;
            // What the sub-flow reports for its parent's later steps, as a step run's finish
            // records its accepted outputs: the flow result's outputs, none while they're null.
            tx.execute(
                "UPDATE flow_step_runs SET outputs_json = ?2 WHERE run_id = ?1",
                params![flow_run_id, reported_outputs(&end.composed)],
            )?;
        }
        stop_at(crash, FlowPoint::FlowSettleBeforeCommit)?;
        tx.commit()?;
        // A sub-flow's instance in its parent settled.
        self.run_changes
            .extend(parent_flow.as_deref().map(super::steps_changed));
        self.run_changes.push(change);
        stop_at(crash, FlowPoint::FlowSettleAfterCommit)?;
        Ok(FlowSettleOutcome::Ended {
            state: state.to_owned(),
            removed,
        })
    }
}

/// Records what stopped a step run as it finishes, keeping a cause already recorded, except
/// that a timeout, which the run's process saw begin before any other stop reached it, replaces
/// a `scope_end` its scope's end recorded meanwhile: the timeout began first, and the run's
/// state follows it (`spec/environment/baseline.md`, stopping a run).
fn finished_by(tx: &rusqlite::Connection, run_id: &str, by: StoppedBy) -> Result<(), StoreError> {
    if matches!(by, StoppedBy::Timeout | StoppedBy::ReadinessTimeout) {
        tx.execute(
            "UPDATE flow_step_runs SET stopped_by = ?2
             WHERE run_id = ?1 AND stopped_by = 'scope_end'",
            params![run_id, by.as_str()],
        )?;
    }
    stopped_by(tx, run_id, by)
}
