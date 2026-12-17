//! The transactions that request a step run as the flow-run caller: `step.claim`, with a
//! poll's later attempts and an instance whose lost input ends it, `wait.answer` and
//! `step.hand_off`. A step run has no request ID, so none of them writes a `request_dedup` row.

use rusqlite::{TransactionBehavior, params};

use super::offers::{NewOffer, insert_offer};
use super::{
    FlowClock, FlowPoint, HandOffFacts, Instance, InstanceRow, KeyHolder, Lane, OfferReason,
    ParkedOn, Settlement, SkipReason, StoppedBy, attempt_in_flight, attempts_of, command_of,
    hand_off_facts, runs_of_instance, select_instance, settle_instance, stamp_enclosing, stop_at,
};
use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::{
    RequestDecision, RequestFacts, RunChange, apply_request_decision, request_facts, state_change,
};

/// The `runs` row of a step run, inserted in state `requested` with `requested_by` `flow`: the
/// captured revision of the child, its digests, the masked inputs and, for a sub-flow's run,
/// that it is a flow's own run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStepRun {
    pub run_id: String,
    pub command_id: String,
    pub root_id: String,
    pub path: String,
    pub name: String,
    /// The title the command's file declares at `full_file_revision`, as the catalogue read it.
    pub title: Option<String>,
    pub requested_at: i64,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    /// The bound inputs with sensitive values masked.
    pub inputs_json: String,
    /// Whether the run is a sub-flow's, a flow's own run that is a step run of its parent.
    pub flow: bool,
}

/// A claim of a step run for an instance. The store numbers it from the instance's rows: attempt
/// 1 and claim 1 for its first run; the same attempt and the next claim when its last run ended
/// before its boundary without settling it; the next attempt and claim 1 for a retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepClaim {
    pub instance: Instance,
    pub run: NewStepRun,
    /// The run is a retry its step allows after its last attempt ended.
    pub retry: bool,
    /// The step polls: its run is claimed with its first attempt record.
    pub poll: bool,
    /// The rows of the scopes, and of the step with `for_each` as a whole, that hold the
    /// instance, each of which takes `began_at` from the claim when it has none.
    pub enclosing: Vec<Instance>,
}

/// What a claim did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// The instance is not where the claim takes it from; nothing was written.
    NotClaimable,
    /// The run, or the attempt record, was claimed under this identity and is in `state`.
    Claimed {
        attempt: u32,
        claim: u64,
        state: String,
    },
}

/// A detached hand-off of a pending instance (`spec/protocol/operations.md`, detached runs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOff {
    /// The detached run's claim, its first, with neither `retry` nor `poll`.
    pub claim: StepClaim,
    /// The string form of the hand-off's `dedupe_key`.
    pub dedupe_key: String,
    pub max_live: Option<u64>,
    pub max_per_day: Option<u64>,
    /// The start of the current day, in the time zone the runtime's clock is set to.
    pub day_started_at: i64,
    /// The step has `person: offer`: whatever its caps, a key not held makes the offer with
    /// reason `person_offer` in place of the run.
    pub person_offer: bool,
    /// The offer made in place of the run when the hand-off is over a cap, or its step offers.
    pub offer: NewOffer,
    pub now: FlowClock,
}

/// What the hand-off decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandOffOutcome {
    /// The flow's run isn't `running`, or its cancellation or its deadline stop committed, or
    /// `decide` found any other stop of it when the hand-off would request its run; nothing was
    /// written.
    FlowStopped,
    /// The instance is not pending; nothing was written.
    NotPending,
    /// The key was held: the instance settled skipped with `deduplicated`, naming the holder.
    Deduplicated(KeyHolder),
    /// Over a cap, or for a step with `person: offer`: the instance settled `offered` with this
    /// reason, and its offer holds the key.
    Offered(OfferReason),
    /// The run was requested and the instance settled `handed_off`; the run is in `state`.
    HandedOff { state: String },
}

/// Where a claim takes its instance from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    Pending,
    /// A waiting step the person opens, which keeps its park.
    Person,
}

/// The identity of the instance's next run.
fn next_identity(
    tx: &rusqlite::Connection,
    instance: &Instance,
    retry: bool,
) -> Result<(u32, u64), StoreError> {
    let last = runs_of_instance(tx, instance)?.into_iter().last();
    Ok(match last {
        None => (1, 1),
        Some(last) if retry => (last.attempt + 1, 1),
        Some(last) => (last.attempt, last.claim + 1),
    })
}

/// The command's runs in an active state, `except` and the step runs of `flow_run_id` left out,
/// in recorded order.
fn active_runs_outside(
    tx: &rusqlite::Connection,
    command_id: &str,
    except: &str,
    flow_run_id: &str,
) -> Result<Vec<String>, StoreError> {
    let mut statement = tx.prepare(
        "SELECT run_id FROM runs
         WHERE command_id = ?1 AND run_id <> ?2
           AND state IN ('awaiting_confirmation', 'queued', 'starting', 'running')
           AND run_id NOT IN (SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?3)
         ORDER BY requested_at, rowid",
    )?;
    let rows = statement
        .query_map(params![command_id, except, flow_run_id], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(rows)
}

/// Inserts a step run in `requested` and its parentage row.
fn insert_step_run(
    tx: &rusqlite::Connection,
    run: &NewStepRun,
    instance: &Instance,
    (attempt, claim): (u32, u64),
    dedupe_key: Option<&str>,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by, state,
            requested_at, full_file_revision, executable_digest, schema_digest, inputs_json,
            last_output_seq, flow, title)
         VALUES (?1, ?2, ?3, ?4, ?5, 'flow', 'requested', ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12)",
        params![
            run.run_id,
            run.command_id,
            run.root_id,
            run.path,
            run.name,
            run.requested_at,
            run.full_file_revision,
            run.executable_digest,
            run.schema_digest,
            run.inputs_json,
            i64::from(run.flow),
            run.title,
        ],
    )?;
    tx.execute(
        "INSERT INTO flow_step_runs (run_id, flow_run_id, step, items_json, attempt, claim,
            detached, dedupe_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            run.run_id,
            instance.flow_run_id,
            instance.step,
            instance.items_json()?,
            attempt,
            i64::try_from(claim).map_err(|_| StoreError::Invalid {
                what: format!("claim {claim}"),
            })?,
            i64::from(dedupe_key.is_some()),
            dedupe_key,
        ],
    )?;
    Ok(())
}

/// Sets an instance active with `run_id` in flight, keeping any park it had.
fn set_active(
    tx: &rusqlite::Connection,
    instance: &Instance,
    run_id: &str,
    at: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE flow_steps SET lane = 'active', active_run_id = ?4, parked_on = NULL,
            began_at = coalesce(began_at, ?5)
         WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
        params![
            instance.flow_run_id,
            instance.step,
            instance.items_json()?,
            run_id,
            at
        ],
    )?;
    Ok(())
}

/// The claim's writes inside `tx`, for an instance where `from` says: the step run and its
/// parentage, the instance active, a poll's first attempt record, and the gates' decision.
fn claim_in(
    tx: &rusqlite::Connection,
    keys: &dyn crate::keys::KeyStore,
    lockdown: &mut Option<crate::chain::Lockdown>,
    claim: &StepClaim,
    from: From,
    decide: impl FnOnce(&RequestFacts) -> RequestDecision,
) -> Result<(ClaimOutcome, Option<RunChange>), StoreError> {
    let Some(row) = select_instance(tx, &claim.instance)? else {
        return Ok((ClaimOutcome::NotClaimable, None));
    };
    let claimable = match from {
        From::Pending => row.lane == Lane::Pending,
        From::Person => row.lane == Lane::Parked && row.parked_on == Some(ParkedOn::Person),
    };
    if !claimable {
        return Ok((ClaimOutcome::NotClaimable, None));
    }
    let run = &claim.run;
    let at = run.requested_at;
    let (attempt, number) = next_identity(tx, &claim.instance, claim.retry)?;
    insert_step_run(tx, run, &claim.instance, (attempt, number), None)?;
    set_active(tx, &claim.instance, &run.run_id, at)?;
    stamp_enclosing(tx, &claim.enclosing, at)?;
    if claim.poll {
        tx.execute(
            "INSERT INTO poll_attempts (run_id, attempt, claim, state, claimed_at)
             VALUES (?1, 1, ?2, 'queued', ?3)",
            params![run.run_id, claim_param(number)?, at],
        )?;
    }
    let active = active_runs_outside(
        tx,
        &run.command_id,
        &run.run_id,
        &claim.instance.flow_run_id,
    )?;
    let facts = request_facts(tx, keys, lockdown, &run.run_id, active)?;
    let (state, rejection) = apply_request_decision(tx, &run.run_id, at, decide(&facts))?;
    if let Some(rejection) = &rejection {
        tx.execute(
            "UPDATE poll_attempts SET state = 'rejected', rejection_json = ?2, ended_at = ?3
             WHERE run_id = ?1 AND state = 'queued'",
            params![run.run_id, rejection, at],
        )?;
        settle_instance(tx, &claim.instance, Settlement::Ran { failed: true }, at)?;
    }
    Ok((
        ClaimOutcome::Claimed {
            attempt,
            claim: number,
            state: state.to_owned(),
        },
        Some(state_change(
            &run.run_id,
            &run.command_id,
            state,
            Some(at),
            rejection,
        )),
    ))
}

/// Whether the flow's run is past its boundary, `running`, and neither cancelled nor stopped at
/// its deadline.
fn flow_not_stopped(tx: &rusqlite::Connection, flow_run_id: &str) -> Result<bool, StoreError> {
    let found: i64 = tx.query_row(
        "SELECT count(*) FROM runs r JOIN flow_runs f ON f.run_id = r.run_id
         WHERE r.run_id = ?1 AND r.state = 'running' AND r.cancel_requested_at IS NULL
           AND f.deadline_stopped_at IS NULL",
        [flow_run_id],
        |row| row.get(0),
    )?;
    Ok(found == 1)
}

fn claim_param(claim: u64) -> Result<i64, StoreError> {
    i64::try_from(claim).map_err(|_| StoreError::Invalid {
        what: format!("claim {claim}"),
    })
}

impl Store {
    /// The `step.claim` transaction for a pending instance whose inputs bound: the step run in
    /// `requested` with its parentage row, the instance `active` with it in flight, `began_at`
    /// on each enclosing row that has none, a poll's first attempt record in `queued`, then
    /// every gate, as the request transaction applies them, from the facts read here: a refusal
    /// leaves the run `rejected` and settles the instance `ran`, failed; a confirmation leaves it
    /// `awaiting_confirmation`; otherwise it is `queued`. The conflict check's `active_runs`
    /// leave out the step runs of the same flow run.
    pub fn claim_step(
        &mut self,
        claim: &StepClaim,
        decide: impl FnOnce(&RequestFacts) -> RequestDecision,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<ClaimOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (outcome, change) = claim_in(
            &tx,
            &*self.keys,
            &mut self.lockdown,
            claim,
            From::Pending,
            decide,
        )?;
        let Some(change) = change else {
            return Ok(outcome);
        };
        stop_at(crash, FlowPoint::StepClaimBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&claim.instance.flow_run_id));
        self.run_changes.push(change);
        stop_at(crash, FlowPoint::StepClaimAfterCommit)?;
        Ok(outcome)
    }

    /// The `step.claim` transaction for a poll past its first dispatch whose instance is
    /// pending again: its next attempt record in `queued` under the poll's run, which stays
    /// `running`, and the instance `active` with the run. The record takes the next attempt and
    /// claim 1, or, after a restart cancelled the last record before its dispatch, the same
    /// attempt and the next claim.
    pub fn claim_poll_attempt(
        &mut self,
        instance: &Instance,
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<ClaimOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending = select_instance(&tx, instance)?.is_some_and(|row| row.lane == Lane::Pending);
        let Some(run) = runs_of_instance(&tx, instance)?.into_iter().last() else {
            return Ok(ClaimOutcome::NotClaimable);
        };
        let state: Option<String> = crate::runs::select_run(&tx, &run.run_id)?.map(|r| r.state);
        let last = attempts_of(&tx, &run.run_id)?.into_iter().last();
        let between =
            state.as_deref() == Some("running") && attempt_in_flight(&tx, &run.run_id)?.is_none();
        let (Some(last), true, true) = (last, pending, between) else {
            return Ok(ClaimOutcome::NotClaimable);
        };
        let (attempt, number) = if last.state == "cancelled" && last.dispatch.is_none() {
            (last.attempt, last.claim + 1)
        } else {
            (last.attempt + 1, 1)
        };
        tx.execute(
            "INSERT INTO poll_attempts (run_id, attempt, claim, state, claimed_at)
             VALUES (?1, ?2, ?3, 'queued', ?4)",
            params![run.run_id, attempt, claim_param(number)?, at],
        )?;
        set_active(&tx, instance, &run.run_id, at)?;
        stop_at(crash, FlowPoint::StepClaimBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&instance.flow_run_id));
        stop_at(crash, FlowPoint::StepClaimAfterCommit)?;
        Ok(ClaimOutcome::Claimed {
            attempt,
            claim: number,
            state: "running".to_owned(),
        })
    }

    /// The `step.claim` transaction for a pending instance that has had a run and whose next run
    /// or attempt can't bind its inputs, because one reads a sensitive flow input a restart lost:
    /// it settles `ran`, failed, and a poll's run between its attempts ends `cancelled` with
    /// `stopped_by` `restart`, in one commit. Answers whether the instance was pending with a run.
    pub fn end_lost_step(
        &mut self,
        instance: &Instance,
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending = select_instance(&tx, instance)?.is_some_and(|row| row.lane == Lane::Pending);
        if !pending || runs_of_instance(&tx, instance)?.is_empty() {
            return Ok(false);
        }
        let changes = super::end::end_poll_between_attempts(
            &tx,
            instance,
            "cancelled",
            StoppedBy::Restart,
            at,
        )?;
        settle_instance(&tx, instance, Settlement::Ran { failed: true }, at)?;
        stop_at(crash, FlowPoint::StepClaimBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&instance.flow_run_id));
        self.run_changes.extend(changes);
        stop_at(crash, FlowPoint::StepClaimAfterCommit)?;
        Ok(true)
    }

    /// The `wait.answer` transaction when the person opens a waiting step parked on them: the
    /// `step.claim` writes, which end the park while the instance keeps `parked_at` and its end,
    /// so a confirmation that ends without a dispatch parks it on the person again within its
    /// original lifetime.
    pub fn open_waiting_step(
        &mut self,
        claim: &StepClaim,
        decide: impl FnOnce(&RequestFacts) -> RequestDecision,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<ClaimOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (outcome, change) = claim_in(
            &tx,
            &*self.keys,
            &mut self.lockdown,
            claim,
            From::Person,
            decide,
        )?;
        let Some(change) = change else {
            return Ok(outcome);
        };
        stop_at(crash, FlowPoint::WaitAnswerBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&claim.instance.flow_run_id));
        self.run_changes.push(change);
        stop_at(crash, FlowPoint::WaitAnswerAfterCommit)?;
        Ok(outcome)
    }

    /// The `wait.answer` transaction when the person skips a waiting step parked on them: it
    /// settles skipped with `person_skipped`. Answers whether it was parked on the person.
    pub fn skip_waiting_step(
        &mut self,
        instance: &Instance,
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let parked = select_instance(&tx, instance)?.is_some_and(|row: InstanceRow| {
            row.lane == Lane::Parked && row.parked_on == Some(ParkedOn::Person)
        });
        if !parked {
            return Ok(false);
        }
        settle_instance(
            &tx,
            instance,
            Settlement::Skipped(SkipReason::PersonSkipped),
            at,
        )?;
        stop_at(crash, FlowPoint::WaitAnswerBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&instance.flow_run_id));
        stop_at(crash, FlowPoint::WaitAnswerAfterCommit)?;
        Ok(true)
    }

    /// The `step.hand_off` transaction for a pending detached instance whose inputs and key
    /// bound, made only while its flow's run is `running` with neither a cancellation nor a
    /// deadline stop committed, since a detached run's caller gate needs nothing of its flow
    /// afterwards (`spec/policy/flows.md`, the flow-run caller); otherwise it answers
    /// [`HandOffOutcome::FlowStopped`]. It decides in order from the rows read inside it
    /// ([`super::hand_off_facts`]): a held key settles it skipped with `deduplicated`, naming
    /// the holder; a step with `person: offer`, then a hand-off over `max_live`, then over
    /// `max_per_day`, settles it `offered` with its open offer holding the key; otherwise the
    /// detached run is claimed as `step.claim` claims a run, with `detached` 1 and the key, the
    /// instance settles `handed_off` with no run in flight, and the gates decide the run's
    /// state, which leaves the instance as it is. `decide` answers none when the facts it reads
    /// show the flow stopped, and the transaction then writes nothing and answers
    /// [`HandOffOutcome::FlowStopped`], so a hand-off is made only while its flow is not stopped.
    pub fn hand_off(
        &mut self,
        hand_off: &HandOff,
        decide: impl FnOnce(&RequestFacts) -> Option<RequestDecision>,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<HandOffOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let instance = &hand_off.claim.instance;
        if !flow_not_stopped(&tx, &instance.flow_run_id)? {
            return Ok(HandOffOutcome::FlowStopped);
        }
        let pending = select_instance(&tx, instance)?.is_some_and(|row| row.lane == Lane::Pending);
        if !pending {
            return Ok(HandOffOutcome::NotPending);
        }
        let at = hand_off.now.wall_ms;
        stamp_enclosing(&tx, &hand_off.claim.enclosing, at)?;
        let flow_command_id = command_of(&tx, &instance.flow_run_id)?;
        let HandOffFacts {
            holder,
            live,
            today,
        } = hand_off_facts(
            &tx,
            &flow_command_id,
            &instance.step,
            &hand_off.dedupe_key,
            at,
            hand_off.day_started_at,
        )?;
        let over = if hand_off.person_offer {
            Some(OfferReason::PersonOffer)
        } else if hand_off.max_live.is_some_and(|max| live >= max) {
            Some(OfferReason::LiveCap)
        } else if hand_off.max_per_day.is_some_and(|max| today >= max) {
            Some(OfferReason::DailyCap)
        } else {
            None
        };
        let mut change = None;
        let outcome = if let Some(holder) = holder {
            let (run, offer) = match &holder {
                KeyHolder::Run(run_id) => (Some(run_id.as_str()), None),
                KeyHolder::Offer(offer_id) => (None, Some(offer_id.as_str())),
            };
            tx.execute(
                "UPDATE flow_steps SET lane = 'settled', settled = 'skipped',
                    reason = 'deduplicated', failed = 0, began_at = coalesce(began_at, ?4),
                    settled_at = ?4, duplicate_of_run_id = ?5, duplicate_of_offer_id = ?6
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                params![
                    instance.flow_run_id,
                    instance.step,
                    instance.items_json()?,
                    at,
                    run,
                    offer
                ],
            )?;
            HandOffOutcome::Deduplicated(holder)
        } else if let Some(reason) = over {
            settle_instance(&tx, instance, Settlement::Offered(reason), at)?;
            insert_offer(
                &tx,
                &hand_off.offer,
                instance,
                Some(&hand_off.dedupe_key),
                &hand_off.now,
            )?;
            HandOffOutcome::Offered(reason)
        } else {
            let run = &hand_off.claim.run;
            let identity = next_identity(&tx, instance, false)?;
            insert_step_run(&tx, run, instance, identity, Some(&hand_off.dedupe_key))?;
            settle_instance(&tx, instance, Settlement::HandedOff, at)?;
            let active = active_runs_outside(&tx, &run.command_id, &run.run_id, "")?;
            let facts = request_facts(&tx, &*self.keys, &mut self.lockdown, &run.run_id, active)?;
            let Some(decision) = decide(&facts) else {
                // Dropping the transaction rolls back the run and the settlement written above.
                return Ok(HandOffOutcome::FlowStopped);
            };
            let (state, rejection) =
                apply_request_decision(&tx, &run.run_id, run.requested_at, decision)?;
            change = Some(state_change(
                &run.run_id,
                &run.command_id,
                state,
                Some(run.requested_at),
                rejection,
            ));
            HandOffOutcome::HandedOff {
                state: state.to_owned(),
            }
        };
        stop_at(crash, FlowPoint::StepHandOffBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&instance.flow_run_id));
        self.run_changes.extend(change);
        stop_at(crash, FlowPoint::StepHandOffAfterCommit)?;
        Ok(outcome)
    }
}
