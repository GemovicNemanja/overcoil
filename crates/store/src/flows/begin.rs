//! The transactions that write instances without a run of their own: `step.begin`,
//! `lease.take`, `park.end` and `step.settle`.

use rusqlite::{TransactionBehavior, params};

use super::offers::{NewOffer, insert_offer};
use super::{
    FlowClock, FlowPoint, Instance, InstanceRow, Lane, OfferReason, ParkedOn, Settlement,
    SkipReason, StoppedBy,
    end::{between_attempts_settlement, end_poll_between_attempts},
    select_instance, settle_instance, stamp_enclosing, stop_at,
};
use crate::chain::StoreError;
use crate::open::Store;

/// How an instance begins in the `step.begin` commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begin {
    /// To be claimed, handed off or given its leases; also the row of a step with `for_each` as
    /// a whole, and each of its items, once its list was read.
    Pending,
    /// A waiting step, parked on the person through `wait_ms` on the flow's clock.
    ParkedOnPerson { wait_ms: i64 },
    /// Settled with no run: skipped or refused. An offering instance begins as
    /// [`Begin::Offered`], and a hand-off settles by its own transaction.
    Settled(Settlement),
    /// A step with `person: offer`: settled `offered` with its open offer.
    Offered(NewOffer),
    /// A flow case's offering step: settled `offered` with no offer made
    /// (`spec/results/verification.md`, a flow case). Refused in any other flow's run, where an
    /// offering step begins as [`Begin::Offered`].
    PlayedOffer,
}

/// One instance `step.begin` inserts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewInstance {
    pub step: String,
    pub items: Vec<u16>,
    pub begin: Begin,
}

/// One lease name of a scope and the range its integers come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRange {
    pub name: String,
    pub low: u16,
    pub high: u16,
}

/// What `lease.take` did for an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseOutcome {
    /// The item is not pending; nothing was written.
    NotPending,
    /// A name had no free integer: the item waits, holding none, since `lease_wait_at`.
    Waiting { since: i64 },
    /// The item holds one integer per name, in the order the names were given.
    Taken(Vec<(String, u16)>),
}

/// Whether the flow's run is past its boundary and still `running`.
pub(crate) fn flow_is_running(
    tx: &rusqlite::Connection,
    flow_run_id: &str,
) -> Result<bool, StoreError> {
    let running: i64 = tx.query_row(
        "SELECT count(*) FROM runs r JOIN flow_runs f ON f.run_id = r.run_id
         WHERE r.run_id = ?1 AND r.state = 'running'",
        [flow_run_id],
        |row| row.get(0),
    )?;
    Ok(running == 1)
}

/// Whether the flow's run is a flow case's: a flow's own run a verification requested.
fn is_flow_case(tx: &rusqlite::Connection, flow_run_id: &str) -> Result<bool, StoreError> {
    let cases: i64 = tx.query_row(
        "SELECT count(*) FROM runs
         WHERE run_id = ?1 AND flow = 1 AND requested_by = 'verification'",
        [flow_run_id],
        |row| row.get(0),
    )?;
    Ok(cases == 1)
}

/// Refuses a settlement that needs rows of its own, which only its own transaction writes.
fn plain(settlement: Settlement) -> Result<Settlement, StoreError> {
    match settlement {
        Settlement::Offered(_) | Settlement::HandedOff => Err(StoreError::Invalid {
            what: format!(
                "a {} settlement without its offer or run",
                settlement.settled().as_str()
            ),
        }),
        other => Ok(other),
    }
}

/// Inserts an instance settled at `at`.
pub(crate) fn insert_settled(
    tx: &rusqlite::Connection,
    instance: &Instance,
    settlement: Settlement,
    at: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO flow_steps (flow_run_id, step, items_json, lane, settled, reason, failed,
            began_at, settled_at)
         VALUES (?1, ?2, ?3, 'settled', ?4, ?5, ?6, ?7, ?7)",
        params![
            instance.flow_run_id,
            instance.step,
            instance.items_json()?,
            settlement.settled().as_str(),
            settlement.reason(),
            i64::from(settlement.failed()),
            at,
        ],
    )?;
    Ok(())
}

/// The lowest integer of `range` no row holds under its name and `taken` doesn't name.
fn free_integer(
    tx: &rusqlite::Connection,
    range: &LeaseRange,
    taken: &[(String, u16)],
) -> Result<Option<u16>, StoreError> {
    let mut statement =
        tx.prepare("SELECT value FROM flow_leases WHERE name = ?1 AND value BETWEEN ?2 AND ?3")?;
    let mut held = statement
        .query_map(params![range.name, range.low, range.high], |row| {
            row.get::<_, i64>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    held.extend(
        taken
            .iter()
            .filter(|(name, _)| *name == range.name)
            .map(|(_, value)| i64::from(*value)),
    );
    held.sort_unstable();
    let mut candidate = i64::from(range.low);
    for value in held {
        if value == candidate {
            candidate += 1;
        } else if value > candidate {
            break;
        }
    }
    Ok(u16::try_from(candidate)
        .ok()
        .filter(|value| *value <= range.high))
}

/// The integers `leases` would take, one per name, besides `taken`; none when a name has none
/// free.
fn free_integers(
    tx: &rusqlite::Connection,
    leases: &[LeaseRange],
    taken: &[(String, u16)],
) -> Result<Option<Vec<(String, u16)>>, StoreError> {
    let mut free = Vec::with_capacity(leases.len());
    for lease in leases {
        match free_integer(tx, lease, taken)? {
            Some(value) => free.push((lease.name.clone(), value)),
            None => return Ok(None),
        }
    }
    Ok(Some(free))
}

impl Store {
    /// The `step.begin` transaction: every instance of a step taken up once the steps it follows
    /// settled, inserted in one commit, with `began_at` the commit's instant for each that leaves
    /// `pending` in it, an offering instance's open offer ending its `NewOffer::lifetime_ms` on,
    /// and a waiting step's park ending `wait_ms` on. When one leaves `pending`, each row of
    /// `enclosing` with no `began_at` takes the commit's instant: the scopes that hold the
    /// instances and, for the items of a step with `for_each`, its row as a whole, which this
    /// commit may insert. Answers false, writing nothing, when the flow's run isn't running past
    /// its boundary.
    pub fn begin_step(
        &mut self,
        flow_run_id: &str,
        instances: &[NewInstance],
        enclosing: &[Instance],
        now: &FlowClock,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !flow_is_running(&tx, flow_run_id)? {
            return Ok(false);
        }
        let at = now.wall_ms;
        for new in instances {
            let instance = Instance::new(flow_run_id, &new.step, &new.items);
            let items_json = instance.items_json()?;
            match &new.begin {
                Begin::Pending => {
                    tx.execute(
                        "INSERT INTO flow_steps (flow_run_id, step, items_json, lane)
                         VALUES (?1, ?2, ?3, 'pending')",
                        params![flow_run_id, new.step, items_json],
                    )?;
                }
                Begin::ParkedOnPerson { wait_ms } => {
                    let until = now.after(*wait_ms);
                    tx.execute(
                        "INSERT INTO flow_steps (flow_run_id, step, items_json, lane, parked_on,
                            parked_at, until_boot, until_continuous_ms, until_at, began_at)
                         VALUES (?1, ?2, ?3, 'parked', 'person', ?4, ?5, ?6, ?7, ?4)",
                        params![
                            flow_run_id,
                            new.step,
                            items_json,
                            at,
                            until.boot,
                            until.continuous_ms,
                            until.at
                        ],
                    )?;
                }
                Begin::Settled(settlement) => {
                    insert_settled(&tx, &instance, plain(*settlement)?, at)?;
                }
                Begin::Offered(offer) => {
                    insert_settled(
                        &tx,
                        &instance,
                        Settlement::Offered(OfferReason::PersonOffer),
                        at,
                    )?;
                    insert_offer(&tx, offer, &instance, None, now)?;
                }
                Begin::PlayedOffer => {
                    if !is_flow_case(&tx, flow_run_id)? {
                        return Err(StoreError::Invalid {
                            what: format!(
                                "an offering step {} settled with no offer outside a flow case",
                                new.step
                            ),
                        });
                    }
                    insert_settled(
                        &tx,
                        &instance,
                        Settlement::Offered(OfferReason::PersonOffer),
                        at,
                    )?;
                }
            }
        }
        if instances.iter().any(|new| new.begin != Begin::Pending) {
            stamp_enclosing(&tx, enclosing, at)?;
        }
        stop_at(crash, FlowPoint::StepBeginBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(super::steps_changed(flow_run_id));
        stop_at(crash, FlowPoint::StepBeginAfterCommit)?;
        Ok(true)
    }

    /// The `lease.take` transaction for a pending scope item: when every name has a free
    /// integer, one row per name holding the lowest integer of its range no row holds under that
    /// name, and the item's wait cleared; otherwise the wait recorded once, holding none. An item
    /// that already holds its leases answers them, writing nothing.
    ///
    /// `ahead` holds the leases of each item that began to wait before this one, in
    /// [`Store::lease_waiters`] order, so that items waiting for the same name take them in the
    /// order they began to wait: each, in turn, sets aside the integers it would take now when
    /// every one of its names has one free, and this item takes only from what they leave. A
    /// waiter short of a name sets aside nothing, so it holds back no item that needs none of
    /// what it lacks.
    pub fn take_leases(
        &mut self,
        item: &Instance,
        leases: &[LeaseRange],
        ahead: &[Vec<LeaseRange>],
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<LeaseOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(row) = select_instance(&tx, item)? else {
            return Ok(LeaseOutcome::NotPending);
        };
        if row.lane != Lane::Pending {
            return Ok(LeaseOutcome::NotPending);
        }
        let items_json = item.items_json()?;
        let held: Vec<(String, u16)> = {
            let mut statement = tx.prepare(
                "SELECT name, value FROM flow_leases
                 WHERE flow_run_id = ?1 AND scope = ?2 AND items_json = ?3",
            )?;
            statement
                .query_map(params![item.flow_run_id, item.step, items_json], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        if !held.is_empty() {
            let ordered = leases
                .iter()
                .filter_map(|lease| held.iter().find(|(name, _)| *name == lease.name).cloned())
                .collect();
            return Ok(LeaseOutcome::Taken(ordered));
        }
        let mut first = Vec::new();
        for waiter in ahead {
            if let Some(taken) = free_integers(&tx, waiter, &first)? {
                first.extend(taken);
            }
        }
        // An item that waits as it waited already changes no row.
        let mut changed = true;
        let outcome = if let Some(free) = free_integers(&tx, leases, &first)? {
            for (name, value) in &free {
                tx.execute(
                    "INSERT INTO flow_leases (name, value, flow_run_id, scope, items_json,
                        taken_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![name, value, item.flow_run_id, item.step, items_json, at],
                )?;
            }
            tx.execute(
                "UPDATE flow_steps SET lease_wait_at = NULL
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                params![item.flow_run_id, item.step, items_json],
            )?;
            LeaseOutcome::Taken(free)
        } else {
            let since = row.lease_wait_at.unwrap_or(at);
            changed = row.lease_wait_at.is_none();
            tx.execute(
                "UPDATE flow_steps SET lease_wait_at = ?4
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                params![item.flow_run_id, item.step, items_json, since],
            )?;
            LeaseOutcome::Waiting { since }
        };
        stop_at(crash, FlowPoint::LeaseTakeBeforeCommit)?;
        tx.commit()?;
        if changed {
            self.run_changes
                .push(super::steps_changed(&item.flow_run_id));
        }
        stop_at(crash, FlowPoint::LeaseTakeAfterCommit)?;
        Ok(outcome)
    }

    /// The `park.end` transaction for a flow's run: every parked instance whose end is due on
    /// the continuous clock, in one commit. One parked on `next_attempt` becomes `pending` at its
    /// end, its park cleared; one parked on the person stays parked through the instant its wait
    /// ends ([`FlowClock::has_passed`]) and then settles skipped with `wait_expired`. Answers
    /// each with what it was parked on; with none due, nothing is written.
    pub fn end_parks(
        &mut self,
        flow_run_id: &str,
        now: &FlowClock,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<Vec<(Instance, ParkedOn)>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let due: Vec<InstanceRow> = {
            let mut statement = tx.prepare(&format!(
                "SELECT {} FROM flow_steps
                 WHERE flow_run_id = ?1 AND lane = 'parked' AND until_boot = ?2
                   AND until_continuous_ms + (parked_on = 'person') <= ?3
                 ORDER BY rowid",
                super::INSTANCE_COLUMNS
            ))?;
            statement
                .query_map(
                    params![flow_run_id, now.boot, now.continuous_ms],
                    super::read_instance,
                )?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut ended = Vec::with_capacity(due.len());
        for row in due {
            let Some(parked_on) = row.parked_on else {
                continue;
            };
            match parked_on {
                ParkedOn::NextAttempt => {
                    tx.execute(
                        "UPDATE flow_steps SET lane = 'pending', parked_on = NULL,
                            parked_at = NULL, until_boot = NULL, until_continuous_ms = NULL,
                            until_at = NULL
                         WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                        params![
                            row.instance.flow_run_id,
                            row.instance.step,
                            row.instance.items_json()?
                        ],
                    )?;
                }
                ParkedOn::Person => {
                    settle_instance(
                        &tx,
                        &row.instance,
                        Settlement::Skipped(SkipReason::WaitExpired),
                        now.wall_ms,
                    )?;
                }
            }
            ended.push((row.instance, parked_on));
        }
        if ended.is_empty() {
            return Ok(ended);
        }
        stop_at(crash, FlowPoint::ParkEndBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(super::steps_changed(flow_run_id));
        stop_at(crash, FlowPoint::ParkEndAfterCommit)?;
        Ok(ended)
    }

    /// The `step.settle` transaction for one evaluation of a flow's run: each settlement, of an
    /// instance of this flow that is pending or parked, and `stopped_by` `scope_end` on each
    /// service run named in `scope_ends` that hasn't ended. Settling an instance releases the
    /// leases it held. An instance between a poll's or a retry's attempts, parked on
    /// `next_attempt` or pending again, is settled only by a stop of its flow, so it settles
    /// `ran`, failed, whatever settlement it was given, and a poll's run between its attempts,
    /// which has no process, ends `cancelled` with `stopped_by` `flow_stopped`. When one settles
    /// from `pending`, each row of `enclosing` with no `began_at` takes `at`. An instance already
    /// settled is left as it is. Answers how many instances settled.
    ///
    /// A flow case's detached step settles `handed_off` here, having handed nothing off and taken
    /// no key (`spec/results/verification.md`, a flow case); in any other flow's run a hand-off
    /// settles only by its own transaction, and `handed_off` is refused as `StoreError::Invalid`.
    pub fn settle_steps(
        &mut self,
        flow_run_id: &str,
        settlements: &[(Instance, Settlement)],
        enclosing: &[Instance],
        scope_ends: &[String],
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changes = Vec::new();
        let mut settled = 0;
        let mut from_pending = false;
        for (instance, settlement) in settlements {
            if instance.flow_run_id != flow_run_id {
                return Err(StoreError::Invalid {
                    what: format!(
                        "an instance of {} settled in its parent",
                        instance.flow_run_id
                    ),
                });
            }
            let mut settlement = match settlement {
                Settlement::HandedOff if is_flow_case(&tx, flow_run_id)? => Settlement::HandedOff,
                other => plain(*other)?,
            };
            let Some(row) = select_instance(&tx, instance)? else {
                return Err(StoreError::Invalid {
                    what: format!("no instance of {} to settle", instance.step),
                });
            };
            match row.lane {
                Lane::Settled => continue,
                Lane::Active => {
                    return Err(StoreError::Invalid {
                        what: format!("{} has a run in flight, which settles it", instance.step),
                    });
                }
                Lane::Parked if row.parked_on == Some(ParkedOn::Person) => {}
                Lane::Pending | Lane::Parked => {
                    from_pending |= row.lane == Lane::Pending;
                    let ended = end_poll_between_attempts(
                        &tx,
                        instance,
                        "cancelled",
                        StoppedBy::FlowStopped,
                        at,
                    )?;
                    let between = between_attempts_settlement(
                        &tx,
                        &row,
                        ended,
                        &mut changes,
                        SkipReason::FlowStopped,
                    )?;
                    if between.failed() {
                        settlement = between;
                    }
                }
            }
            if settle_instance(&tx, instance, settlement, at)? {
                settled += 1;
            }
        }
        for run_id in scope_ends {
            tx.execute(
                "UPDATE flow_step_runs SET stopped_by = coalesce(stopped_by, 'scope_end')
                 WHERE run_id = ?1 AND flow_run_id = ?2
                   AND run_id IN (SELECT run_id FROM runs
                                  WHERE state IN ('starting', 'running'))",
                params![run_id, flow_run_id],
            )?;
        }
        if from_pending {
            stamp_enclosing(&tx, enclosing, at)?;
        }
        stop_at(crash, FlowPoint::StepSettleBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(super::steps_changed(flow_run_id));
        self.run_changes.extend(changes);
        stop_at(crash, FlowPoint::StepSettleAfterCommit)?;
        Ok(settled)
    }
}
