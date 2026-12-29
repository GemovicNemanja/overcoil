//! The boundary transactions of flows: `flow.dispatch`, the dispatch transaction for a flow's
//! run, and `step.dispatch`, for a step run or a poll's attempt record.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{TransactionBehavior, params};

use super::{
    AttemptRow, Capture, FlowClock, FlowPoint, FlowRunRow, StepRunRow, StoppedBy, after_run_ended,
    attempt_in_flight, select_flow_run, select_step_run, stop_at, stopped_by,
};
use crate::catalogue::{NewRevision, insert_revision};
use crate::chain::StoreError;
use crate::invocation::ConfirmationState;
use crate::open::Store;
use crate::runs::{
    Dispatch, DispatchDecision, DispatchFacts, DispatchOutcome, RunRow, active_runs_ahead,
    boundary_facts, insert_dispatch_record, select_run, state_change, use_confirmation,
    write_refusal,
};

/// What a flow's boundary commits: its dispatch record, the revision of each pinned child it
/// captured and checked against its pin, the source it captured of the flow and of each child,
/// and its timeout, which sets its deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowDispatch {
    pub dispatch: Dispatch,
    pub captures: Vec<Capture>,
    /// The bytes of the flow's revision and of each captured child revision, each kept as an
    /// external revision in the same commit, or its bytes restored when retention removed them,
    /// so the coordinator reads what the boundary captured from rows.
    pub sources: Vec<NewRevision>,
    pub timeout_ms: i64,
}

/// What the runtime decided at a flow's boundary: the dispatch transaction's decisions, with a
/// flow's own dispatch. For a sub-flow, `stopped_by` records a stop of its parent that the caller
/// gate refused it for; a flow with no parent records none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowDispatchDecision {
    Refuse {
        error_json: String,
        confirmation: ConfirmationState,
        stopped_by: Option<StoppedBy>,
    },
    Cancel {
        stopped_by: Option<StoppedBy>,
    },
    Block {
        reason: String,
        cause: Option<String>,
    },
    Wait,
    Dispatch(FlowDispatch),
}

/// What the flow-run caller gate reads of a step run's flow, inside the step run's dispatch
/// transaction (`spec/policy/flows.md`, the flow-run caller).
#[derive(Debug, Clone, PartialEq)]
pub struct CallerFacts {
    /// The step run's parentage.
    pub parent: StepRunRow,
    /// The flow's run, as it is now.
    pub flow_run: RunRow,
    /// Its row past its boundary, with the deadline the caller gate compares on the flow's clock.
    pub flow: Option<FlowRunRow>,
    /// The chain and the sequence number of its head that the flow's dispatch record names: a
    /// decision later in that chain withdrew the flow's requester since its boundary.
    pub flow_chain_head: Option<(i64, u64)>,
    /// The runs ahead of it outside its flow run that sit inside another run of a flow it sits
    /// inside too ([`beside`]).
    pub beside: Beside,
}

/// By run, the flows a step run and a run ahead of it both sit inside, each by a run of its own:
/// the conflict check leaves such a run out while the person allows one of those flows several
/// runs (`spec/policy/flows.md`, conflicts and `exclusive`).
pub type Beside = BTreeMap<String, BTreeSet<String>>;

/// The facts a flow's boundary reads, all from inside the transaction: the dispatch
/// transaction's, and, for a sub-flow, which is a step run of its parent, what the flow-run
/// caller gate reads. A sub-flow's `active_runs` are the runs of its command ahead of it outside
/// its parent's flow run, as a step run's are.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowDispatchFacts {
    pub boundary: DispatchFacts,
    /// None for a flow a principal or a schedule requested.
    pub caller: Option<CallerFacts>,
}

/// Another run ahead of a run at its boundary, with the bytes of the revision it runs, which
/// declare the `exclusive` names it holds (`spec/policy/flows.md`, conflicts and
/// `exclusive`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAhead {
    pub run_id: String,
    pub command_id: String,
    /// None when the store holds no bytes for the revision any more.
    pub source: Option<Vec<u8>>,
}

/// The facts a step run's boundary reads, all from inside the transaction: the dispatch
/// transaction's, whose `active_runs` are the runs of the child's command ahead of it outside
/// its flow run, with what the flow-run caller gate reads.
#[derive(Debug, Clone, PartialEq)]
pub struct StepDispatchFacts {
    pub boundary: DispatchFacts,
    pub caller: CallerFacts,
    /// A poll's attempt record in `queued`, which this dispatch is for; none for a step run.
    pub attempt: Option<AttemptRow>,
}

/// What the runtime decided at a step run's boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepDispatchDecision {
    /// A gate refused: the run is `rejected`, a pending confirmation ends in `confirmation`, and
    /// `stopped_by` records a stop of its flow that the caller gate refused it for.
    Refuse {
        error_json: String,
        confirmation: ConfirmationState,
        stopped_by: Option<StoppedBy>,
    },
    /// The caller gate refused: the run is `cancelled` before dispatch.
    Cancel {
        stopped_by: Option<StoppedBy>,
    },
    /// No place under the running limit, or a run ahead of it: nothing is written.
    Wait,
    Dispatch(Dispatch),
}

/// The runs of `command_id` ahead of `run_id` at its boundary outside the flow run
/// `flow_run_id`, in the order the executor attempts them.
fn runs_ahead_outside(
    tx: &rusqlite::Connection,
    command_id: &str,
    run_id: &str,
    flow_run_id: &str,
) -> Result<Vec<String>, StoreError> {
    let mut statement = tx.prepare("SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1")?;
    let inside = statement
        .query_map([flow_run_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(active_runs_ahead(tx, command_id, run_id)?
        .into_iter()
        .filter(|ahead| !inside.contains(ahead))
        .collect())
}

/// The flow runs `run_id` sits inside, from the flow whose step it is outwards, each with its
/// flow's command. A detached run is a run of its own, so it sits inside none, and neither does
/// what runs inside it sit inside the flow that handed it off.
fn enclosing_flows(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Vec<(String, String)>, StoreError> {
    let mut statement = tx.prepare(
        "WITH RECURSIVE inside(run_id, depth) AS (
             SELECT flow_run_id, 1 FROM flow_step_runs WHERE run_id = ?1 AND detached = 0
             UNION
             SELECT s.flow_run_id, inside.depth + 1 FROM inside
             JOIN flow_step_runs s ON s.run_id = inside.run_id AND s.detached = 0)
         SELECT inside.run_id, r.command_id FROM inside JOIN runs r ON r.run_id = inside.run_id
         ORDER BY inside.depth",
    )?;
    let rows = statement
        .query_map([run_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Which of the runs `ahead` of the step run `run_id` sit inside another run of a flow it sits
/// inside, at any depth of sub-flows, with those flows' commands.
pub(crate) fn beside(
    tx: &rusqlite::Connection,
    run_id: &str,
    ahead: &[String],
) -> Result<Beside, StoreError> {
    let mut found = Beside::new();
    if ahead.is_empty() {
        return Ok(found);
    }
    let own = enclosing_flows(tx, run_id)?;
    for other in ahead {
        let flows: BTreeSet<String> = enclosing_flows(tx, other)?
            .into_iter()
            .filter(|(run, flow)| own.iter().any(|(mine, of)| of == flow && mine != run))
            .map(|(_, flow)| flow)
            .collect();
        if !flows.is_empty() {
            found.insert(other.clone(), flows);
        }
    }
    Ok(found)
}

/// The other runs ahead of `run_id` at its boundary, of any command, its own included, in the
/// order the executor attempts them, each with its revision's bytes: those past their boundary,
/// and those waiting that were requested before it, as the conflict check counts a command's
/// own. A flow's own run, which declares no `exclusive` name, is left out. A poll's run counts by
/// its attempts, since it holds no process between them: past its boundary while one is in
/// `starting` or `running`, waiting from the poll's request while one is `queued` at its
/// boundary, and otherwise left out.
pub(crate) fn other_runs_ahead(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Vec<RunAhead>, StoreError> {
    let mut statement = tx.prepare(
        "SELECT o.run_id, o.command_id, c.source FROM runs o
         JOIN runs r ON r.run_id = ?1
         LEFT JOIN command_revisions c
           ON c.command_id = o.command_id AND c.full_file_revision = o.full_file_revision
         WHERE o.run_id <> ?1 AND o.flow = 0
           AND (o.state IN ('starting', 'running')
                OR (o.state IN ('awaiting_confirmation', 'queued')
                    AND (o.requested_at, o.rowid) < (r.requested_at, r.rowid)))
           AND NOT (EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = o.run_id)
                    AND NOT EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = o.run_id
                                      AND p.state IN ('starting', 'running'))
                    AND NOT (EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = o.run_id
                                       AND p.state = 'queued')
                             AND (o.requested_at, o.rowid) < (r.requested_at, r.rowid)))
         ORDER BY o.requested_at, o.rowid",
    )?;
    let rows = statement
        .query_map(params![run_id], |row| {
            Ok(RunAhead {
                run_id: row.get(0)?,
                command_id: row.get(1)?,
                source: row.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The chain and head sequence number the first dispatch record of `run_id` names.
pub(crate) fn dispatch_head(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<(i64, u64)>, StoreError> {
    use rusqlite::OptionalExtension;
    let head: Option<(i64, i64)> = tx
        .query_row(
            "SELECT chain_id, chain_head_seq FROM dispatch_records
             WHERE run_id = ?1 ORDER BY dispatch LIMIT 1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    head.map(|(chain, seq)| {
        u64::try_from(seq)
            .map(|seq| (chain, seq))
            .map_err(|_| StoreError::Invalid {
                what: format!("a chain head sequence number {seq}"),
            })
    })
    .transpose()
}

/// Reads what the flow-run caller gate reads for the step run `parent` names.
fn caller_facts(tx: &rusqlite::Connection, parent: StepRunRow) -> Result<CallerFacts, StoreError> {
    let flow_run_id = parent.instance.flow_run_id.clone();
    let flow_run = select_run(tx, &flow_run_id)?.ok_or_else(|| StoreError::Invalid {
        what: format!("a step run names the missing flow run {flow_run_id}"),
    })?;
    let flow = select_flow_run(tx, &flow_run_id)?;
    let flow_chain_head = dispatch_head(tx, &flow_run_id)?;
    Ok(CallerFacts {
        parent,
        flow_run,
        flow,
        flow_chain_head,
        beside: Beside::new(),
    })
}

impl Store {
    /// Which of the runs `ahead` of the step run `run_id` sit inside another run of a flow it
    /// sits inside, as its `step.dispatch` transaction reads them ([`beside`]).
    pub fn beside(&self, run_id: &str, ahead: &[String]) -> Result<Beside, StoreError> {
        beside(&self.conn, run_id, ahead)
    }

    /// The other runs ahead of `run_id` at its boundary, as its `step.dispatch` transaction reads
    /// them ([`other_runs_ahead`]); empty for a run the store doesn't hold.
    pub fn other_runs_ahead(&self, run_id: &str) -> Result<Vec<RunAhead>, StoreError> {
        other_runs_ahead(&self.conn, run_id)
    }

    /// The `flow.dispatch` transaction for a flow's run in `queued`, a sub-flow's included: the
    /// dispatch transaction's gate reads and decision, and, dispatched, one capture row per
    /// pinned child, the dispatch record with its confirmation used or its scope use and a
    /// scheduled run's occurrence `dispatched`, the `flow_runs` row with the deadline the
    /// clock's instant plus the timeout, and the run `running` with `started_at`, since a flow's
    /// run spawns no process. A sub-flow is a step run of its parent: its facts carry what the
    /// caller gate reads of the parent, its runs ahead leave out those inside the parent's flow
    /// run, and a refusal records the `stopped_by` it names and settles its instance in its
    /// parent `ran`, failed. The captures precede the row they name in the order the contract
    /// gives, so the transaction checks its foreign keys at the commit.
    pub fn dispatch_flow(
        &mut self,
        run_id: &str,
        now: &FlowClock,
        decide: impl FnOnce(&FlowDispatchFacts) -> FlowDispatchDecision,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<DispatchOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(run) = select_run(&tx, run_id)? else {
            return Ok(DispatchOutcome::NotQueued);
        };
        if run.state != "queued" {
            return Ok(DispatchOutcome::NotQueued);
        }
        let at = now.wall_ms;
        let command_id = run.command_id.clone();
        let mut caller = match select_step_run(&tx, run_id)? {
            Some(parent) => Some(caller_facts(&tx, parent)?),
            None => None,
        };
        let ahead = match &caller {
            Some(caller) => runs_ahead_outside(
                &tx,
                &run.command_id,
                run_id,
                &caller.parent.instance.flow_run_id,
            )?,
            None => active_runs_ahead(&tx, &run.command_id, run_id)?,
        };
        if let Some(caller) = &mut caller {
            caller.beside = beside(&tx, run_id, &ahead)?;
        }
        let (boundary, tip) = boundary_facts(&tx, &*self.keys, &mut self.lockdown, run, ahead)?;
        let sub_flow = caller.is_some();
        let facts = FlowDispatchFacts { boundary, caller };
        let (refusal, by) = match decide(&facts) {
            FlowDispatchDecision::Wait => return Ok(DispatchOutcome::Waiting),
            FlowDispatchDecision::Refuse {
                error_json,
                confirmation,
                stopped_by,
            } => (
                DispatchDecision::Refuse {
                    error_json,
                    confirmation,
                },
                stopped_by,
            ),
            FlowDispatchDecision::Cancel { stopped_by } => (DispatchDecision::Cancel, stopped_by),
            FlowDispatchDecision::Block { reason, cause } => {
                (DispatchDecision::Block { reason, cause }, None)
            }
            FlowDispatchDecision::Dispatch(flow) => {
                tx.execute_batch("PRAGMA defer_foreign_keys = ON;")?;
                for source in &flow.sources {
                    insert_revision(&tx, source, true)?;
                }
                for capture in &flow.captures {
                    tx.execute(
                        "INSERT INTO flow_captures (flow_run_id, command_id, full_file_revision)
                         VALUES (?1, ?2, ?3)",
                        params![run_id, capture.command_id, capture.full_file_revision],
                    )?;
                }
                stop_at(crash, FlowPoint::FlowDispatchAfterCapture)?;
                use_confirmation(&tx, run_id, &flow.dispatch)?;
                insert_dispatch_record(&tx, run_id, &flow.dispatch, tip, 1)?;
                crate::schedules::settle_occurrence(&tx, run_id, "dispatched", None, None, at)?;
                let deadline = now.after(flow.timeout_ms);
                tx.execute(
                    "INSERT INTO flow_runs (run_id, deadline_boot, deadline_continuous_ms,
                        deadline_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![run_id, deadline.boot, deadline.continuous_ms, deadline.at],
                )?;
                tx.execute(
                    "UPDATE runs SET state = 'running', started_at = ?2 WHERE run_id = ?1",
                    params![run_id, at],
                )?;
                stop_at(crash, FlowPoint::FlowDispatchBeforeCommit)?;
                tx.commit()?;
                self.run_changes
                    .push(state_change(run_id, &command_id, "running", Some(at), None));
                stop_at(crash, FlowPoint::FlowDispatchAfterCommit)?;
                return Ok(DispatchOutcome::Dispatched);
            }
        };
        if by.is_some() && !sub_flow {
            return Err(StoreError::Invalid {
                what: format!("a stop of a parent recorded on {run_id}, which has none"),
            });
        }
        let (outcome, state, rejection) =
            write_refusal(&tx, run_id, at, &refusal)?.ok_or_else(|| StoreError::Invalid {
                what: "a refusal wrote nothing".to_owned(),
            })?;
        if let Some(by) = by {
            stopped_by(&tx, run_id, by)?;
        }
        after_run_ended(&tx, run_id, super::RunEnded::Failed, at)?;
        stop_at(crash, FlowPoint::FlowDispatchBeforeCommit)?;
        tx.commit()?;
        // A sub-flow refused here settles its instance in its parent.
        if let Some(caller) = &facts.caller {
            self.run_changes
                .push(super::steps_changed(&caller.parent.instance.flow_run_id));
        }
        self.run_changes.push(state_change(
            run_id,
            &command_id,
            state,
            Some(at),
            rejection,
        ));
        stop_at(crash, FlowPoint::FlowDispatchAfterCommit)?;
        Ok(outcome)
    }

    /// The `step.dispatch` transaction for a step run in `queued`, or for a poll's attempt
    /// record in `queued`, which the poll's run holds `queued` before its first dispatch and
    /// `running` after it. The runtime decides from the dispatch transaction's facts, read here,
    /// and the flow's run and row the caller gate reads.
    ///
    /// - **Refused or cancelled:** as the dispatch transaction refuses a run, with `stopped_by`
    ///   recorded when the decision names one, a poll's attempt record `rejected` or `cancelled`
    ///   with its run, and the instance settled `ran`, failed.
    /// - **Dispatched:** the confirmation used or the scope use recorded, and the dispatch record
    ///   numbered 1, or for a poll's attempt the run's next number, which the record names. The
    ///   run, or the attempt record and the run for a poll's first attempt, becomes `starting`;
    ///   for a poll's later attempt only the record does, and the run's output chunks are
    ///   deleted, so it keeps only its last attempt's output.
    pub fn dispatch_step(
        &mut self,
        run_id: &str,
        at: i64,
        decide: impl FnOnce(&StepDispatchFacts) -> StepDispatchDecision,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<DispatchOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (Some(run), Some(parent)) = (select_run(&tx, run_id)?, select_step_run(&tx, run_id)?)
        else {
            return Ok(DispatchOutcome::NotQueued);
        };
        let attempt = attempt_in_flight(&tx, run_id)?;
        let dispatchable = match &attempt {
            Some(attempt) => {
                attempt.state == "queued" && matches!(run.state.as_str(), "queued" | "running")
            }
            None => run.state == "queued",
        };
        if !dispatchable {
            return Ok(DispatchOutcome::NotQueued);
        }
        let later = run.state == "running";
        let mut caller = caller_facts(&tx, parent)?;
        let command_id = run.command_id.clone();
        let ahead = runs_ahead_outside(
            &tx,
            &run.command_id,
            run_id,
            &caller.parent.instance.flow_run_id,
        )?;
        caller.beside = beside(&tx, run_id, &ahead)?;
        let (boundary, tip) = boundary_facts(&tx, &*self.keys, &mut self.lockdown, run, ahead)?;
        let facts = StepDispatchFacts {
            boundary,
            caller,
            attempt,
        };
        let decision = decide(&facts);
        stop_at(crash, FlowPoint::StepDispatchAfterGateReads)?;
        let poll = facts.attempt.is_some();
        let flow_run_id = &facts.caller.parent.instance.flow_run_id;
        let (refusal, by) = match decision {
            StepDispatchDecision::Wait => return Ok(DispatchOutcome::Waiting),
            StepDispatchDecision::Dispatch(dispatch) => {
                use_confirmation(&tx, run_id, &dispatch)?;
                let number: i64 = if poll {
                    tx.query_row(
                        "SELECT coalesce(max(dispatch), 0) + 1 FROM dispatch_records
                         WHERE run_id = ?1",
                        [run_id],
                        |row| row.get(0),
                    )?
                } else {
                    1
                };
                insert_dispatch_record(&tx, run_id, &dispatch, tip, number)?;
                if poll {
                    tx.execute(
                        "UPDATE poll_attempts SET state = 'starting', dispatch = ?2
                         WHERE run_id = ?1 AND state = 'queued'",
                        params![run_id, number],
                    )?;
                }
                if later {
                    tx.execute("DELETE FROM output_chunks WHERE run_id = ?1", [run_id])?;
                } else {
                    tx.execute(
                        "UPDATE runs SET state = 'starting' WHERE run_id = ?1",
                        [run_id],
                    )?;
                }
                stop_at(crash, FlowPoint::StepDispatchBeforeCommit)?;
                tx.commit()?;
                self.run_changes.push(super::steps_changed(flow_run_id));
                if !later {
                    self.run_changes.push(state_change(
                        run_id,
                        &command_id,
                        "starting",
                        Some(at),
                        None,
                    ));
                }
                stop_at(crash, FlowPoint::StepDispatchAfterCommit)?;
                return Ok(DispatchOutcome::Dispatched);
            }
            StepDispatchDecision::Refuse {
                error_json,
                confirmation,
                stopped_by,
            } => (
                DispatchDecision::Refuse {
                    error_json,
                    confirmation,
                },
                stopped_by,
            ),
            StepDispatchDecision::Cancel { stopped_by } => (DispatchDecision::Cancel, stopped_by),
        };
        let (outcome, state, rejection) =
            write_refusal(&tx, run_id, at, &refusal)?.ok_or_else(|| StoreError::Invalid {
                what: "a refusal wrote nothing".to_owned(),
            })?;
        if let Some(by) = by {
            stopped_by(&tx, run_id, by)?;
        }
        tx.execute(
            "UPDATE poll_attempts SET state = ?2, rejection_json = ?3, ended_at = ?4
             WHERE run_id = ?1 AND state = 'queued'",
            params![run_id, state, rejection, at],
        )?;
        after_run_ended(&tx, run_id, super::RunEnded::Failed, at)?;
        stop_at(crash, FlowPoint::StepDispatchBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(super::steps_changed(flow_run_id));
        self.run_changes.push(state_change(
            run_id,
            &command_id,
            state,
            Some(at),
            rejection,
        ));
        stop_at(crash, FlowPoint::StepDispatchBlockedAfterCommit)?;
        Ok(outcome)
    }
}
