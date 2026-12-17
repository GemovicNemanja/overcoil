//! The flow rows of the recover transaction (`spec/storage/transactions.md`, recover): which
//! runs a restart settles and which it leaves, the instances that follow from them, the flows a
//! step run's unknown outcome ends, and the clock readings of an earlier boot session.

use std::collections::HashSet;

use rusqlite::params;

use super::end::{
    ComposedFlow, between_attempts_settlement, end_flow_in, end_poll_between_attempts, held_rows,
    instances_of, settle_holding, unsettled,
};
use super::{
    FlowClock, FlowRunRow, Instance, InstanceRow, Lane, ParkedOn, Settlement, SkipReason,
    StepRunRow, StoppedBy, after_run_ended, instance_holding, select_flow_run, select_step_run,
    settle_instance, stopped_by,
};
use crate::chain::StoreError;
use crate::runs::{RunChange, RunRow, select_run};

/// A flow's run the recover transaction ends, with the rows the engine composes its flow result
/// from, each instance settled already.
#[derive(Debug, Clone, PartialEq)]
pub struct EndingFlow {
    pub run: RunRow,
    pub flow: FlowRunRow,
    /// `timed_out` when its deadline stop had committed, otherwise `interrupted_unknown`.
    pub state: String,
    pub instances: Vec<InstanceRow>,
    pub step_runs: Vec<StepRunRow>,
    /// Each step run's row as this recovery left it, in the order of `step_runs`.
    pub runs: Vec<RunRow>,
}

/// What the recover transaction needs from the runtime for flows: one reading of the flow's
/// clock, which re-anchors the readings of an earlier boot session, the rows each instance sits
/// in by its flow's block, and the engine's composition of each flow's end.
pub struct FlowRecovery<'a> {
    pub clock: FlowClock,
    /// The rows an instance sits in, as the transactions that first move it out of `pending`
    /// name them (`StepClaim::enclosing`): a fan-out's row as a whole for one of its items, and
    /// for a service or an inner step its scope's item, with a fan-out scope's row as a whole.
    pub enclosing: &'a mut dyn FnMut(&Instance) -> Vec<Instance>,
    /// Whether an instance is a service's, which fails its scope's item unless its latest run
    /// reported ready.
    pub service: &'a mut dyn FnMut(&Instance) -> bool,
    pub compose: &'a mut dyn FnMut(&EndingFlow) -> ComposedFlow,
}

impl std::fmt::Debug for FlowRecovery<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowRecovery")
            .field("clock", &self.clock)
            .finish_non_exhaustive()
    }
}

/// Whether the store holds what only a flow recovery can settle: a running flow's run past its
/// boundary, a parked instance or an open offer.
pub(crate) fn needs_flow_recovery(tx: &rusqlite::Connection) -> Result<bool, StoreError> {
    let found: i64 = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM flow_runs f JOIN runs r ON r.run_id = f.run_id
                        WHERE r.state = 'running')
             OR EXISTS (SELECT 1 FROM flow_steps WHERE lane = 'parked')
             OR EXISTS (SELECT 1 FROM offers WHERE state = 'open')",
        [],
        |row| row.get(0),
    )?;
    Ok(found != 0)
}

fn ids(tx: &rusqlite::Connection, sql: &str) -> Result<Vec<String>, StoreError> {
    let mut statement = tx.prepare(sql)?;
    let rows = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(rows)
}

/// The runs past their boundary that a restart settles `interrupted_unknown`: every run in
/// `starting` or `running` but a flow's run and a poll's run between its attempts.
pub(crate) fn interrupted_runs(tx: &rusqlite::Connection) -> Result<Vec<String>, StoreError> {
    ids(
        tx,
        "SELECT r.run_id FROM runs r
         WHERE r.state IN ('starting', 'running')
           AND NOT EXISTS (SELECT 1 FROM flow_runs f WHERE f.run_id = r.run_id)
           AND NOT (r.state = 'running'
                    AND EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = r.run_id)
                    AND NOT EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = r.run_id
                                      AND p.state IN ('starting', 'running')))
         ORDER BY r.requested_at, r.rowid",
    )
}

/// The runs an instance holds in flight that a restart ends before their boundary: a step run
/// in `requested`, `awaiting_confirmation` or `queued`, or a poll's run whose attempt record is
/// `queued`.
pub(crate) fn reopened_runs(tx: &rusqlite::Connection) -> Result<Vec<String>, StoreError> {
    ids(
        tx,
        "SELECT s.active_run_id FROM flow_steps s JOIN runs r ON r.run_id = s.active_run_id
         WHERE r.state IN ('requested', 'awaiting_confirmation', 'queued')
            OR (r.state = 'running'
                AND EXISTS (SELECT 1 FROM poll_attempts p
                            WHERE p.run_id = r.run_id AND p.state = 'queued'))
         ORDER BY s.rowid",
    )
}

/// Records `stopped_by` `restart` on every step run, detached ones included, that the first
/// three rows of the recovery table settle: those in `requested`, `awaiting_confirmation` or
/// `queued`, and those in `interrupted`.
pub(crate) fn stopped_by_restart(
    tx: &rusqlite::Connection,
    interrupted: &[String],
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE flow_step_runs SET stopped_by = coalesce(stopped_by, 'restart')
         WHERE run_id IN (SELECT run_id FROM runs
                          WHERE state IN ('requested', 'awaiting_confirmation', 'queued'))",
        [],
    )?;
    for run_id in interrupted {
        stopped_by(tx, run_id, StoppedBy::Restart)?;
    }
    Ok(())
}

/// Settles the poll attempt records a restart finds in flight: `queued` ones `cancelled`, and
/// those past their dispatch `interrupted_unknown` with their run.
pub(crate) fn settle_attempts(tx: &rusqlite::Connection, now_ms: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE poll_attempts SET state = 'cancelled', ended_at = ?1 WHERE state = 'queued'",
        [now_ms],
    )?;
    tx.execute(
        "UPDATE poll_attempts SET state = 'interrupted_unknown', ended_at = ?1
         WHERE state IN ('starting', 'running')",
        [now_ms],
    )?;
    Ok(())
}

/// Gives each instance its next state once the runs settled: pending again, or parked on the
/// person again, for a run in `reopened`, and settled `ran`, failed, for one in `interrupted`.
pub(crate) fn settle_instances(
    tx: &rusqlite::Connection,
    reopened: &[String],
    interrupted: &[String],
    now_ms: i64,
) -> Result<(), StoreError> {
    for run_id in reopened {
        after_run_ended(tx, run_id, super::RunEnded::Restarted, now_ms)?;
    }
    for run_id in interrupted {
        after_run_ended(tx, run_id, super::RunEnded::Failed, now_ms)?;
    }
    Ok(())
}

/// The running flows' runs past their boundary that have a step run, detached ones left out, in
/// `ended`.
fn flows_reached(
    tx: &rusqlite::Connection,
    ended: &HashSet<String>,
) -> Result<Vec<String>, StoreError> {
    let running = ids(
        tx,
        "SELECT r.run_id FROM runs r JOIN flow_runs f ON f.run_id = r.run_id
         WHERE r.state = 'running' ORDER BY r.requested_at, r.rowid",
    )?;
    let mut reached = Vec::new();
    for flow_run_id in running {
        let mut statement = tx
            .prepare("SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND detached = 0")?;
        let children = statement
            .query_map([&flow_run_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if children.iter().any(|child| ended.contains(child)) {
            reached.push(flow_run_id);
        }
    }
    Ok(reached)
}

/// What ending the interrupted flows did.
#[derive(Debug, Default)]
pub(crate) struct FlowsEnded {
    pub ended: u64,
    /// The flows' runs that ended `interrupted_unknown`, whose schedules pause.
    pub interrupted: Vec<String>,
    pub changes: Vec<RunChange>,
}

/// Ends one flow's run as `flow.settle` ends it, in the state recovery gives it, after ending
/// each sub-flow still running under it the same way and settling its unsettled instances as a
/// stopped flow's, with `flow_interrupted`: each row that holds other rows after them, as
/// [`settle_holding`] settles it.
fn end_flow(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
    recovery: &mut FlowRecovery<'_>,
    now_ms: i64,
    out: &mut FlowsEnded,
) -> Result<(), StoreError> {
    let (Some(run), Some(flow)) = (
        select_run(tx, flow_run_id)?,
        select_flow_run(tx, flow_run_id)?,
    ) else {
        return Ok(());
    };
    if run.state != "running" {
        return Ok(());
    }
    for row in unsettled(tx, flow_run_id)? {
        if row.lane == Lane::Active
            && let Some(child) = row.active_run_id.as_deref()
            && select_flow_run(tx, child)?.is_some()
        {
            end_flow(tx, child, recovery, now_ms, out)?;
        }
    }
    let held = held_rows(tx, flow_run_id, recovery.enclosing)?;
    for row in unsettled(tx, flow_run_id)? {
        if row.lane == Lane::Pending && held.contains_key(&row.instance) {
            continue;
        }
        let settlement = match (row.lane, row.parked_on) {
            (Lane::Parked, Some(ParkedOn::Person)) => {
                Settlement::Skipped(SkipReason::FlowInterrupted)
            }
            (Lane::Pending | Lane::Parked, _) => {
                let ended = end_poll_between_attempts(
                    tx,
                    &row.instance,
                    "cancelled",
                    StoppedBy::Restart,
                    now_ms,
                )?;
                between_attempts_settlement(
                    tx,
                    &row,
                    ended,
                    &mut out.changes,
                    SkipReason::FlowInterrupted,
                )?
            }
            (Lane::Active | Lane::Settled, _) => Settlement::Ran { failed: true },
        };
        settle_instance(tx, &row.instance, settlement, now_ms)?;
    }
    settle_holding(tx, &held, recovery.service, now_ms)?;
    let state = if flow.deadline_stopped_at.is_some() {
        "timed_out"
    } else {
        "interrupted_unknown"
    };
    let step_runs: Vec<StepRunRow> = {
        let mut statement = tx.prepare(&format!(
            "SELECT {} FROM flow_step_runs WHERE flow_run_id = ?1 ORDER BY rowid",
            super::STEP_RUN_COLUMNS
        ))?;
        statement
            .query_map([flow_run_id], super::read_step_run)?
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut runs = Vec::with_capacity(step_runs.len());
    for step_run in &step_runs {
        if let Some(row) = select_run(tx, &step_run.run_id)? {
            runs.push(row);
        }
    }
    let ending = EndingFlow {
        instances: instances_of(tx, flow_run_id)?,
        step_runs,
        runs,
        state: state.to_owned(),
        run,
        flow,
    };
    let composed = (recovery.compose)(&ending);
    let (_, change) = end_flow_in(tx, flow_run_id, state, &composed, now_ms)?;
    out.changes.push(change);
    out.ended += 1;
    if state == "interrupted_unknown" {
        out.interrupted.push(flow_run_id.to_owned());
    }
    if let Some(parent) = select_step_run(tx, flow_run_id)?
        && !parent.detached()
        && let Some(row) = instance_holding(tx, flow_run_id)?
    {
        settle_instance(tx, &row.instance, Settlement::Ran { failed: true }, now_ms)?;
    }
    Ok(())
}

/// Ends every running flow with a step run, or a sub-flow, that this recovery ended
/// `interrupted_unknown`, and then each parent of a sub-flow it ended, until none is left.
pub(crate) fn end_interrupted_flows(
    tx: &rusqlite::Connection,
    interrupted: &[String],
    recovery: &mut FlowRecovery<'_>,
    now_ms: i64,
) -> Result<FlowsEnded, StoreError> {
    let mut ended: HashSet<String> = interrupted.iter().cloned().collect();
    let mut out = FlowsEnded::default();
    loop {
        let reached = flows_reached(tx, &ended)?;
        if reached.is_empty() {
            return Ok(out);
        }
        for flow_run_id in reached {
            let before = out.changes.len();
            end_flow(tx, &flow_run_id, recovery, now_ms, &mut out)?;
            for change in &out.changes[before..] {
                if let RunChange::State { run_id, .. } = change {
                    ended.insert(run_id.clone());
                }
            }
        }
    }
}

/// Re-anchors every reading of an earlier boot session once: a running flow's deadline, the end
/// of a park or of an opened waiting step's park, and an open offer's end. The continuous reading
/// becomes now on the continuous clock plus the wall-clock reading less now on the wall clock, or
/// now when that is negative. Answers how many rows it re-anchored.
pub(crate) fn reanchor(tx: &rusqlite::Connection, clock: &FlowClock) -> Result<u64, StoreError> {
    let deadlines = tx.execute(
        "UPDATE flow_runs SET deadline_boot = ?1,
            deadline_continuous_ms = ?2 + max(0, deadline_at - ?3)
         WHERE deadline_boot <> ?1
           AND run_id IN (SELECT run_id FROM runs WHERE state = 'running')",
        params![clock.boot, clock.continuous_ms, clock.wall_ms],
    )?;
    let parks = tx.execute(
        "UPDATE flow_steps SET until_boot = ?1,
            until_continuous_ms = ?2 + max(0, until_at - ?3)
         WHERE until_boot IS NOT NULL AND until_boot <> ?1 AND lane <> 'settled'",
        params![clock.boot, clock.continuous_ms, clock.wall_ms],
    )?;
    let offers = tx.execute(
        "UPDATE offers SET expires_boot = ?1,
            expires_continuous_ms = ?2 + max(0, expires_at - ?3)
         WHERE expires_boot <> ?1 AND state = 'open'",
        params![clock.boot, clock.continuous_ms, clock.wall_ms],
    )?;
    Ok(u64::try_from(deadlines + parks + offers).unwrap_or(u64::MAX))
}

/// The recover transaction's flow rows, after the runs settled by the first three rows: the
/// instances that follow, the flows that end and the readings re-anchored.
pub(crate) fn recover_flows(
    tx: &rusqlite::Connection,
    reopened: &[String],
    interrupted: &[String],
    recovery: Option<&mut FlowRecovery<'_>>,
    now_ms: i64,
) -> Result<(FlowsEnded, u64), StoreError> {
    settle_instances(tx, reopened, interrupted, now_ms)?;
    let Some(recovery) = recovery else {
        return Ok((FlowsEnded::default(), 0));
    };
    let ended = end_interrupted_flows(tx, interrupted, recovery, now_ms)?;
    let reanchored = reanchor(tx, &recovery.clock)?;
    Ok((ended, reanchored))
}
