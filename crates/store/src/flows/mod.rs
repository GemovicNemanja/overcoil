//! The flow transactions of `spec/storage/transactions.md` (flows) and the reads of the flow
//! tables: a flow's run past its boundary with its captures, the step instances, every step
//! run's parentage, a poll's attempt records, offers and leases.
//!
//! A flow's coordinator decides from rows, never from memory (decision 0017). Each transaction is
//! one `BEGIN IMMEDIATE` on the writing connection: it re-reads the rows its move depends on and
//! writes, before the commit, what the runtime decided from facts read inside it, or what the
//! rows themselves decide (an instance's next attempt and claim, the free lease integers, the
//! parks and offers whose end is due, who holds a hand-off's key and how many hand-offs count
//! against its caps). Each takes a `crash` argument asked at its points in
//! `spec/storage/crash-points.json` ([`FlowPoint`]); when it answers true the transaction stops
//! there with [`StoreError::FlowCrashed`], as a killed process would. The runtime always passes
//! [`never`].
//!
//! The store holds no sensitive value a flow binds: a step run's inputs arrive masked, and an
//! offer's as commitments, as for any run.

mod begin;
mod claim;
mod dispatch;
mod end;
mod offers;
pub(crate) mod recover;

pub use begin::{Begin, LeaseOutcome, LeaseRange, NewInstance};
pub use claim::{ClaimOutcome, HandOff, HandOffOutcome, NewStepRun, StepClaim};
pub(crate) use dispatch::other_runs_ahead;
pub use dispatch::{
    Beside, CallerFacts, FlowDispatch, FlowDispatchDecision, FlowDispatchFacts, RunAhead,
    StepDispatchDecision, StepDispatchFacts,
};
pub use end::{
    AttemptEnd, CancelledStep, CleanupSkipOutcome, ComposedFlow, DeadlineOutcome,
    FlowCancelOutcome, FlowEnd, FlowSettleOutcome, KeptArtifact, LockdownOutcome, PollNext,
    StepNext,
};
pub use offers::{NewOffer, TakeOutcome};
pub use recover::{EndingFlow, FlowRecovery};

pub(crate) use recover::recover_flows;

use rusqlite::{OptionalExtension, params};

use overcoil_format::string_enum;

use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::{RUN_COLUMNS, RunChange, RunRow, read_run};

/// How long a key a hand-off requested a run with, or a taken offer of the step, stays held:
/// 7 days on the wall clock (`spec/protocol/operations.md`, detached runs).
pub const KEY_HOLD_MS: i64 = 7 * 24 * 60 * 60 * 1000;

string_enum! {
    /// Where an instance is: the protocol's step row `lane`.
    pub enum Lane {
        Pending = "pending",
        Parked = "parked",
        Active = "active",
        Settled = "settled",
    }
}

string_enum! {
    /// What a parked instance waits on.
    pub enum ParkedOn {
        Person = "person",
        NextAttempt = "next_attempt",
    }
}

string_enum! {
    /// How a step settled: the flow result's `settled`.
    pub enum Settled {
        Ran = "ran",
        Skipped = "skipped",
        Offered = "offered",
        HandedOff = "handed_off",
        Refused = "refused",
    }
}

string_enum! {
    /// Why a step settled as skipped: the protocol's `skip_reason`.
    pub enum SkipReason {
        Condition = "condition",
        InputUnavailable = "input_unavailable",
        StoppedByFailure = "stopped_by_failure",
        FlowStopped = "flow_stopped",
        FlowDeadline = "flow_deadline",
        FlowInterrupted = "flow_interrupted",
        WaitExpired = "wait_expired",
        PersonSkipped = "person_skipped",
        Unattended = "unattended",
        Deduplicated = "deduplicated",
        ServiceNotReady = "service_not_ready",
    }
}

string_enum! {
    /// Why a step made an offer: the protocol's `offer_reason`.
    pub enum OfferReason {
        PersonOffer = "person_offer",
        LiveCap = "live_cap",
        DailyCap = "daily_cap",
    }
}

string_enum! {
    /// Why a step settled as refused: the protocol's `refusal_reason`.
    pub enum RefusalReason {
        InvalidBinding = "invalid_binding",
        TooManyItems = "too_many_items",
    }
}

string_enum! {
    /// What stopped a step run, or kept it from its boundary: the protocol's `stopped_by`.
    pub enum StoppedBy {
        Cancellation = "cancellation",
        Timeout = "timeout",
        ReadinessTimeout = "readiness_timeout",
        FlowDeadline = "flow_deadline",
        ScopeEnd = "scope_end",
        FlowStopped = "flow_stopped",
        Restart = "restart",
    }
}

string_enum! {
    /// Whether an offer is open, or how it closed: the protocol's `offer_state`.
    pub enum OfferState {
        Open = "open",
        Taken = "taken",
        Dismissed = "dismissed",
        Expired = "expired",
        ChildChanged = "child_changed",
    }
}

/// How one instance settled, with its reason and whether it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    Ran { failed: bool },
    Skipped(SkipReason),
    Offered(OfferReason),
    HandedOff,
    Refused(RefusalReason),
}

impl Settlement {
    pub const fn settled(self) -> Settled {
        match self {
            Self::Ran { .. } => Settled::Ran,
            Self::Skipped(_) => Settled::Skipped,
            Self::Offered(_) => Settled::Offered,
            Self::HandedOff => Settled::HandedOff,
            Self::Refused(_) => Settled::Refused,
        }
    }

    /// The reason the row records; `ran` and `handed_off` carry none.
    pub const fn reason(self) -> Option<&'static str> {
        match self {
            Self::Ran { .. } | Self::HandedOff => None,
            Self::Skipped(reason) => Some(reason.as_str()),
            Self::Offered(reason) => Some(reason.as_str()),
            Self::Refused(reason) => Some(reason.as_str()),
        }
    }

    /// Whether the step failed: a refused step always did, a skipped, offered or handed-off one
    /// never did.
    pub const fn failed(self) -> bool {
        match self {
            Self::Ran { failed } => failed,
            Self::Refused(_) => true,
            Self::Skipped(_) | Self::Offered(_) | Self::HandedOff => false,
        }
    }

    fn from_columns(settled: &str, reason: Option<&str>, failed: bool) -> Result<Self, StoreError> {
        let reason = || {
            reason.ok_or_else(|| StoreError::Invalid {
                what: format!("a step settled {settled} with no reason"),
            })
        };
        Ok(match settled {
            "ran" => Self::Ran { failed },
            "handed_off" => Self::HandedOff,
            "skipped" => Self::Skipped(known(SkipReason::ALL, SkipReason::as_str, reason()?)?),
            "offered" => Self::Offered(known(OfferReason::ALL, OfferReason::as_str, reason()?)?),
            "refused" => {
                Self::Refused(known(RefusalReason::ALL, RefusalReason::as_str, reason()?)?)
            }
            other => {
                return Err(StoreError::Invalid {
                    what: format!("a step settled {other}"),
                });
            }
        })
    }
}

/// One reading of the flow's clock, taken at the commit that sets a deadline, a park's end or an
/// offer's end: the boot session, the continuous clock in milliseconds, which alone decides when
/// it is due within the session, and the wall-clock instant the protocol reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub boot: String,
    pub continuous_ms: i64,
    pub at: i64,
}

/// The flow's clock now (decision 0017, point 5): the boot session, the continuous clock and the
/// wall clock, read together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowClock {
    pub boot: String,
    pub continuous_ms: i64,
    pub wall_ms: i64,
}

impl FlowClock {
    /// The readings of the instant `ms` after this one.
    pub fn after(&self, ms: i64) -> Reading {
        Reading {
            boot: self.boot.clone(),
            continuous_ms: self.continuous_ms.saturating_add(ms),
            at: self.wall_ms.saturating_add(ms),
        }
    }

    /// Whether `reading` is due: it was taken in this boot session and its continuous reading is
    /// not after this one. A reading of another session is due only once the recover transaction
    /// has re-anchored it.
    pub fn is_due(&self, reading: &Reading) -> bool {
        reading.boot == self.boot && reading.continuous_ms <= self.continuous_ms
    }

    /// Whether `reading` has passed: it was taken in this boot session and its continuous
    /// reading is before this one. An offer is open, and a waiting step parked on the person,
    /// through the instant its end names (`spec/policy/flows.md`, person steps), so each ends
    /// once that instant has passed.
    pub fn has_passed(&self, reading: &Reading) -> bool {
        reading.boot == self.boot && reading.continuous_ms < self.continuous_ms
    }
}

/// One instance of a step, service or scope of a flow's run: its flow run, its step and its
/// items path, the fan-out indexes outermost first, empty for an instance of no fan-out.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Instance {
    pub flow_run_id: String,
    pub step: String,
    pub items: Vec<u16>,
}

impl Instance {
    pub fn new(flow_run_id: &str, step: &str, items: &[u16]) -> Self {
        Self {
            flow_run_id: flow_run_id.to_owned(),
            step: step.to_owned(),
            items: items.to_vec(),
        }
    }

    /// The items path as the rows hold it, one spelling for every row of the instance.
    pub(crate) fn items_json(&self) -> Result<String, StoreError> {
        Ok(serde_json::to_string(&self.items)?)
    }

    fn from_columns(
        flow_run_id: String,
        step: String,
        items_json: &str,
    ) -> Result<Self, StoreError> {
        let items: Vec<u16> = serde_json::from_str(items_json)?;
        Ok(Self {
            flow_run_id,
            step,
            items,
        })
    }
}

/// A `flow_runs` row: a flow's run past its boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowRunRow {
    pub run_id: String,
    pub deadline: Reading,
    /// When the deadline stop committed.
    pub deadline_stopped_at: Option<i64>,
    /// When the runtime observed the lockdown the coordinator, or a recovery, first found the run in.
    pub lockdown_stopped_at: Option<i64>,
    /// Whether the flow went on past a failed step, written when it ends.
    pub continued_past_failure: Option<bool>,
}

/// A `flow_captures` row: the revision of a pinned child the flow's boundary captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub command_id: String,
    pub full_file_revision: String,
}

/// A `flow_steps` row: one instance and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRow {
    pub instance: Instance,
    pub lane: Lane,
    pub parked_on: Option<ParkedOn>,
    pub parked_at: Option<i64>,
    /// When the park ends; it stays while a waiting step's opened run is in flight.
    pub until: Option<Reading>,
    pub active_run_id: Option<String>,
    pub lease_wait_at: Option<i64>,
    pub settlement: Option<Settlement>,
    pub duplicate_of_run_id: Option<String>,
    pub duplicate_of_offer_id: Option<String>,
    pub began_at: Option<i64>,
    pub settled_at: Option<i64>,
}

/// A `flow_step_runs` row: a step run's parentage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRunRow {
    pub run_id: String,
    pub instance: Instance,
    pub attempt: u32,
    pub claim: u64,
    /// The key of a detached hand-off; none for a step run that isn't detached.
    pub dedupe_key: Option<String>,
    pub stopped_by: Option<StoppedBy>,
    pub ready_at: Option<i64>,
    /// A service's readiness value, as JSON.
    pub ready_json: Option<String>,
    /// The accepted outputs the run reported for its flow, as JSON, until its flow's run ends;
    /// none when it has none.
    pub outputs_json: Option<String>,
    /// The deliverables the run reported for its flow, as a JSON array, until its flow's run
    /// ends; none before its result was read.
    pub deliverables_json: Option<String>,
}

impl StepRunRow {
    pub const fn detached(&self) -> bool {
        self.dedupe_key.is_some()
    }
}

/// A `poll_attempts` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptRow {
    pub run_id: String,
    pub attempt: u32,
    pub claim: u64,
    /// The dispatch record the attempt's dispatch commit wrote, by its number.
    pub dispatch: Option<u32>,
    pub state: String,
    pub rejection_json: Option<String>,
    pub claimed_at: i64,
    pub started_at: Option<i64>,
    /// The boot session and the continuous clock read with `started_at`; none for an attempt
    /// that never started, or one recorded before the store kept them.
    pub started_boot: Option<String>,
    pub started_continuous_ms: Option<i64>,
    pub ended_at: Option<i64>,
    pub until_held: Option<bool>,
}

/// An `offers` row, with its reason, which its instance records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferRow {
    pub offer_id: String,
    pub instance: Instance,
    pub reason: OfferReason,
    pub command_id: String,
    /// The generation the flow pinned; none for an offer of a flow without approval, which pins
    /// none and rests on the revision its boundary captured of the child
    /// (`spec/policy/flows.md`, a flow without approval).
    pub generation: Option<u64>,
    /// The bound inputs, each sensitive one as a commitment.
    pub inputs_json: String,
    pub dedupe_key: Option<String>,
    pub state: OfferState,
    pub made_at: i64,
    pub expires: Reading,
    pub closed_at: Option<i64>,
    pub taken_run_id: Option<String>,
}

/// A `flow_leases` row: an integer a scope item holds under one lease name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRow {
    pub name: String,
    pub value: u16,
    pub item: Instance,
    pub taken_at: i64,
}

/// The run or the offer that holds a hand-off's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyHolder {
    Run(String),
    Offer(String),
}

/// What a hand-off decides from, read from the rows (`spec/storage/transactions.md`,
/// step.hand_off).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOffFacts {
    /// The run holding the key, or, when no run holds it, the offer that does.
    pub holder: Option<KeyHolder>,
    /// The step's hand-offs, from any run of the flow's command, that aren't terminal.
    pub live: u64,
    /// The step's hand-offs requested since the start of the day.
    pub today: u64,
}

/// The crash points of the flow transactions, in `spec/storage/crash-points.json`'s words and
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowPoint {
    FlowDispatchAfterCapture,
    FlowDispatchBeforeCommit,
    FlowDispatchAfterCommit,
    StepBeginBeforeCommit,
    StepBeginAfterCommit,
    LeaseTakeBeforeCommit,
    LeaseTakeAfterCommit,
    StepClaimBeforeCommit,
    StepClaimAfterCommit,
    StepDispatchAfterGateReads,
    StepDispatchBeforeCommit,
    StepDispatchBlockedAfterCommit,
    StepDispatchAfterCommit,
    StepReadyBeforeCommit,
    StepReadyAfterCommit,
    StepFinishBeforeCommit,
    StepFinishAfterCommit,
    StepSettleBeforeCommit,
    StepSettleAfterCommit,
    ParkEndBeforeCommit,
    ParkEndAfterCommit,
    StepHandOffBeforeCommit,
    StepHandOffAfterCommit,
    WaitAnswerBeforeCommit,
    WaitAnswerAfterCommit,
    OfferCloseBeforeCommit,
    OfferCloseAfterCommit,
    OfferTakeBeforeCommit,
    OfferTakeAfterCommit,
    OfferDismissBeforeCommit,
    OfferDismissAfterCommit,
    FlowCancelBeforeCommit,
    FlowCancelAfterCommit,
    FlowDeadlineBeforeCommit,
    FlowDeadlineAfterCommit,
    FlowLockdownBeforeCommit,
    FlowLockdownAfterCommit,
    CleanupSkipBeforeCommit,
    CleanupSkipAfterCommit,
    FlowSettleBeforeCommit,
    FlowSettleAfterCommit,
}

impl FlowPoint {
    pub const ALL: [Self; 41] = [
        Self::FlowDispatchAfterCapture,
        Self::FlowDispatchBeforeCommit,
        Self::FlowDispatchAfterCommit,
        Self::StepBeginBeforeCommit,
        Self::StepBeginAfterCommit,
        Self::LeaseTakeBeforeCommit,
        Self::LeaseTakeAfterCommit,
        Self::StepClaimBeforeCommit,
        Self::StepClaimAfterCommit,
        Self::StepDispatchAfterGateReads,
        Self::StepDispatchBeforeCommit,
        Self::StepDispatchBlockedAfterCommit,
        Self::StepDispatchAfterCommit,
        Self::StepReadyBeforeCommit,
        Self::StepReadyAfterCommit,
        Self::StepFinishBeforeCommit,
        Self::StepFinishAfterCommit,
        Self::StepSettleBeforeCommit,
        Self::StepSettleAfterCommit,
        Self::ParkEndBeforeCommit,
        Self::ParkEndAfterCommit,
        Self::StepHandOffBeforeCommit,
        Self::StepHandOffAfterCommit,
        Self::WaitAnswerBeforeCommit,
        Self::WaitAnswerAfterCommit,
        Self::OfferCloseBeforeCommit,
        Self::OfferCloseAfterCommit,
        Self::OfferTakeBeforeCommit,
        Self::OfferTakeAfterCommit,
        Self::OfferDismissBeforeCommit,
        Self::OfferDismissAfterCommit,
        Self::FlowCancelBeforeCommit,
        Self::FlowCancelAfterCommit,
        Self::FlowDeadlineBeforeCommit,
        Self::FlowDeadlineAfterCommit,
        Self::FlowLockdownBeforeCommit,
        Self::FlowLockdownAfterCommit,
        Self::CleanupSkipBeforeCommit,
        Self::CleanupSkipAfterCommit,
        Self::FlowSettleBeforeCommit,
        Self::FlowSettleAfterCommit,
    ];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FlowDispatchAfterCapture => "flow.dispatch.after_capture",
            Self::FlowDispatchBeforeCommit => "flow.dispatch.before_commit",
            Self::FlowDispatchAfterCommit => "flow.dispatch.after_commit",
            Self::StepBeginBeforeCommit => "step.begin.before_commit",
            Self::StepBeginAfterCommit => "step.begin.after_commit",
            Self::LeaseTakeBeforeCommit => "lease.take.before_commit",
            Self::LeaseTakeAfterCommit => "lease.take.after_commit",
            Self::StepClaimBeforeCommit => "step.claim.before_commit",
            Self::StepClaimAfterCommit => "step.claim.after_commit",
            Self::StepDispatchAfterGateReads => "step.dispatch.after_gate_reads",
            Self::StepDispatchBeforeCommit => "step.dispatch.before_commit",
            Self::StepDispatchBlockedAfterCommit => "step.dispatch.blocked_after_commit",
            Self::StepDispatchAfterCommit => "step.dispatch.after_commit",
            Self::StepReadyBeforeCommit => "step.ready.before_commit",
            Self::StepReadyAfterCommit => "step.ready.after_commit",
            Self::StepFinishBeforeCommit => "step.finish.before_commit",
            Self::StepFinishAfterCommit => "step.finish.after_commit",
            Self::StepSettleBeforeCommit => "step.settle.before_commit",
            Self::StepSettleAfterCommit => "step.settle.after_commit",
            Self::ParkEndBeforeCommit => "park.end.before_commit",
            Self::ParkEndAfterCommit => "park.end.after_commit",
            Self::StepHandOffBeforeCommit => "step.hand_off.before_commit",
            Self::StepHandOffAfterCommit => "step.hand_off.after_commit",
            Self::WaitAnswerBeforeCommit => "wait.answer.before_commit",
            Self::WaitAnswerAfterCommit => "wait.answer.after_commit",
            Self::OfferCloseBeforeCommit => "offer.close.before_commit",
            Self::OfferCloseAfterCommit => "offer.close.after_commit",
            Self::OfferTakeBeforeCommit => "offer.take.before_commit",
            Self::OfferTakeAfterCommit => "offer.take.after_commit",
            Self::OfferDismissBeforeCommit => "offer.dismiss.before_commit",
            Self::OfferDismissAfterCommit => "offer.dismiss.after_commit",
            Self::FlowCancelBeforeCommit => "flow.cancel.before_commit",
            Self::FlowCancelAfterCommit => "flow.cancel.after_commit",
            Self::FlowDeadlineBeforeCommit => "flow.deadline.before_commit",
            Self::FlowDeadlineAfterCommit => "flow.deadline.after_commit",
            Self::FlowLockdownBeforeCommit => "flow.lockdown.before_commit",
            Self::FlowLockdownAfterCommit => "flow.lockdown.after_commit",
            Self::CleanupSkipBeforeCommit => "cleanup.skip.before_commit",
            Self::CleanupSkipAfterCommit => "cleanup.skip.after_commit",
            Self::FlowSettleBeforeCommit => "flow.settle.before_commit",
            Self::FlowSettleAfterCommit => "flow.settle.after_commit",
        }
    }
}

/// The change a flow transaction records for the flow's run whose step rows it changed.
pub(crate) fn steps_changed(flow_run_id: &str) -> RunChange {
    RunChange::Steps {
        flow_run_id: flow_run_id.to_owned(),
    }
}

/// The changes a flow transaction records for the flows' runs `flows` whose step rows it
/// changed, each once, in the order first named.
pub(crate) fn steps_changed_in<'a>(flows: impl IntoIterator<Item = &'a str>) -> Vec<RunChange> {
    let mut named: Vec<&str> = Vec::new();
    for flow_run_id in flows {
        if !named.contains(&flow_run_id) {
            named.push(flow_run_id);
        }
    }
    named.into_iter().map(steps_changed).collect()
}

/// The `crash` argument that never stops a transaction, which is what the runtime passes.
pub fn never(_: FlowPoint) -> bool {
    false
}

/// Stops the transaction at `point` when `crash` asks for it.
pub(crate) fn stop_at(
    crash: &mut dyn FnMut(FlowPoint) -> bool,
    point: FlowPoint,
) -> Result<(), StoreError> {
    if crash(point) {
        Err(StoreError::FlowCrashed(point))
    } else {
        Ok(())
    }
}

fn natural<T: TryFrom<i64>>(value: i64, what: &str) -> Result<T, StoreError> {
    T::try_from(value).map_err(|_| StoreError::Invalid {
        what: format!("{what} {value}"),
    })
}

/// Lifts a crate error into the row-reading error rusqlite expects.
fn convert<T>(result: Result<T, StoreError>) -> rusqlite::Result<T> {
    result.map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn known<T: Copy>(
    all: &[T],
    name: impl Fn(T) -> &'static str,
    text: &str,
) -> Result<T, StoreError> {
    all.iter()
        .copied()
        .find(|value| name(*value) == text)
        .ok_or_else(|| StoreError::Invalid {
            what: format!("the value {text}"),
        })
}

fn reading(boot: Option<String>, continuous_ms: Option<i64>, at: Option<i64>) -> Option<Reading> {
    match (boot, continuous_ms, at) {
        (Some(boot), Some(continuous_ms), Some(at)) => Some(Reading {
            boot,
            continuous_ms,
            at,
        }),
        _ => None,
    }
}

pub(crate) const FLOW_RUN_COLUMNS: &str = "run_id, deadline_boot, deadline_continuous_ms, \
     deadline_at, deadline_stopped_at, continued_past_failure, lockdown_stopped_at";

pub(crate) fn read_flow_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<FlowRunRow> {
    Ok(FlowRunRow {
        run_id: row.get(0)?,
        deadline: Reading {
            boot: row.get(1)?,
            continuous_ms: row.get(2)?,
            at: row.get(3)?,
        },
        deadline_stopped_at: row.get(4)?,
        continued_past_failure: row.get::<_, Option<i64>>(5)?.map(|flag| flag != 0),
        lockdown_stopped_at: row.get(6)?,
    })
}

pub(crate) fn select_flow_run(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<FlowRunRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!("SELECT {FLOW_RUN_COLUMNS} FROM flow_runs WHERE run_id = ?1"),
            [run_id],
            read_flow_run,
        )
        .optional()?)
}

pub(crate) const INSTANCE_COLUMNS: &str = "flow_run_id, step, items_json, lane, parked_on, \
     parked_at, until_boot, until_continuous_ms, until_at, active_run_id, lease_wait_at, \
     settled, reason, failed, duplicate_of_run_id, duplicate_of_offer_id, began_at, settled_at";

pub(crate) fn read_instance(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstanceRow> {
    let items_json: String = row.get(2)?;
    let lane: String = row.get(3)?;
    let parked_on: Option<String> = row.get(4)?;
    let settled: Option<String> = row.get(11)?;
    let reason: Option<String> = row.get(12)?;
    let failed: Option<i64> = row.get(13)?;
    Ok(InstanceRow {
        instance: convert(Instance::from_columns(
            row.get(0)?,
            row.get(1)?,
            &items_json,
        ))?,
        lane: convert(known(Lane::ALL, Lane::as_str, &lane))?,
        parked_on: parked_on
            .map(|text| convert(known(ParkedOn::ALL, ParkedOn::as_str, &text)))
            .transpose()?,
        parked_at: row.get(5)?,
        until: reading(row.get(6)?, row.get(7)?, row.get(8)?),
        active_run_id: row.get(9)?,
        lease_wait_at: row.get(10)?,
        settlement: settled
            .map(|text| {
                convert(Settlement::from_columns(
                    &text,
                    reason.as_deref(),
                    failed == Some(1),
                ))
            })
            .transpose()?,
        duplicate_of_run_id: row.get(14)?,
        duplicate_of_offer_id: row.get(15)?,
        began_at: row.get(16)?,
        settled_at: row.get(17)?,
    })
}

pub(crate) fn select_instance(
    tx: &rusqlite::Connection,
    instance: &Instance,
) -> Result<Option<InstanceRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!(
                "SELECT {INSTANCE_COLUMNS} FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3"
            ),
            params![instance.flow_run_id, instance.step, instance.items_json()?],
            read_instance,
        )
        .optional()?)
}

/// The instance that holds `run_id` in flight.
pub(crate) fn instance_holding(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<InstanceRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!("SELECT {INSTANCE_COLUMNS} FROM flow_steps WHERE active_run_id = ?1"),
            [run_id],
            read_instance,
        )
        .optional()?)
}

pub(crate) const STEP_RUN_COLUMNS: &str = "run_id, flow_run_id, step, items_json, attempt, claim, dedupe_key, stopped_by, ready_at, \
     ready_json, outputs_json, deliverables_json";

pub(crate) fn read_step_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<StepRunRow> {
    let items_json: String = row.get(3)?;
    let stopped_by: Option<String> = row.get(7)?;
    Ok(StepRunRow {
        run_id: row.get(0)?,
        instance: convert(Instance::from_columns(
            row.get(1)?,
            row.get(2)?,
            &items_json,
        ))?,
        attempt: convert(natural(row.get(4)?, "attempt"))?,
        claim: convert(natural(row.get(5)?, "claim"))?,
        dedupe_key: row.get(6)?,
        stopped_by: stopped_by
            .map(|text| convert(known(StoppedBy::ALL, StoppedBy::as_str, &text)))
            .transpose()?,
        ready_at: row.get(8)?,
        ready_json: row.get(9)?,
        outputs_json: row.get(10)?,
        deliverables_json: row.get(11)?,
    })
}

pub(crate) fn select_step_run(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<StepRunRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!("SELECT {STEP_RUN_COLUMNS} FROM flow_step_runs WHERE run_id = ?1"),
            [run_id],
            read_step_run,
        )
        .optional()?)
}

/// The instance's step runs, in the order they were claimed.
pub(crate) fn runs_of_instance(
    tx: &rusqlite::Connection,
    instance: &Instance,
) -> Result<Vec<StepRunRow>, StoreError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {STEP_RUN_COLUMNS} FROM flow_step_runs
         WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3
         ORDER BY attempt, claim"
    ))?;
    let rows = statement
        .query_map(
            params![instance.flow_run_id, instance.step, instance.items_json()?],
            read_step_run,
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(crate) const ATTEMPT_COLUMNS: &str = "run_id, attempt, claim, dispatch, state, rejection_json, \
     claimed_at, started_at, ended_at, until_held, started_boot, started_continuous_ms";

pub(crate) fn read_attempt(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttemptRow> {
    Ok(AttemptRow {
        run_id: row.get(0)?,
        attempt: convert(natural(row.get(1)?, "attempt"))?,
        claim: convert(natural(row.get(2)?, "claim"))?,
        dispatch: row
            .get::<_, Option<i64>>(3)?
            .map(|number| convert(natural(number, "dispatch")))
            .transpose()?,
        state: row.get(4)?,
        rejection_json: row.get(5)?,
        claimed_at: row.get(6)?,
        started_at: row.get(7)?,
        ended_at: row.get(8)?,
        until_held: row.get::<_, Option<i64>>(9)?.map(|flag| flag != 0),
        started_boot: row.get(10)?,
        started_continuous_ms: row.get(11)?,
    })
}

/// A poll's attempt records, in attempt and claim order.
pub(crate) fn attempts_of(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Vec<AttemptRow>, StoreError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {ATTEMPT_COLUMNS} FROM poll_attempts WHERE run_id = ?1 ORDER BY attempt, claim"
    ))?;
    let rows = statement
        .query_map([run_id], read_attempt)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The poll's attempt record in `queued`, `starting` or `running`, of which there is at most one.
pub(crate) fn attempt_in_flight(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<AttemptRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!(
                "SELECT {ATTEMPT_COLUMNS} FROM poll_attempts
                 WHERE run_id = ?1 AND state IN ('queued', 'starting', 'running')"
            ),
            [run_id],
            read_attempt,
        )
        .optional()?)
}

/// An offer's columns. It rests on no generation when its flow's dispatch record has none, or its
/// evidence says the offer's child runs without approval.
pub(crate) const OFFER_COLUMNS: &str = "o.offer_id, o.flow_run_id, o.step, o.items_json, \
     s.reason, o.command_id, \
     CASE WHEN EXISTS (SELECT 1 FROM dispatch_records d WHERE d.run_id = o.flow_run_id \
       AND (json_extract(d.invocation_json, '$.generation') IS NULL \
         OR EXISTS (SELECT 1 FROM json_each(d.invocation_json, '$.basis.eligibility') e \
           WHERE json_extract(e.value, '$.command_id') = o.command_id \
             AND json_extract(e.value, '$.basis') = 'ordinary'))) \
     THEN NULL ELSE o.generation END, o.inputs_json, o.dedupe_key, o.state, o.made_at, \
     o.expires_boot, o.expires_continuous_ms, o.expires_at, o.closed_at, o.taken_run_id";

/// The offers table joined to the instance that records each offer's reason.
pub(crate) const OFFERS_FROM: &str = "offers o JOIN flow_steps s \
     ON s.flow_run_id = o.flow_run_id AND s.step = o.step AND s.items_json = o.items_json";

pub(crate) fn read_offer(row: &rusqlite::Row<'_>) -> rusqlite::Result<OfferRow> {
    let items_json: String = row.get(3)?;
    let reason: Option<String> = row.get(4)?;
    let state: String = row.get(9)?;
    Ok(OfferRow {
        offer_id: row.get(0)?,
        instance: convert(Instance::from_columns(
            row.get(1)?,
            row.get(2)?,
            &items_json,
        ))?,
        reason: convert(known(
            OfferReason::ALL,
            OfferReason::as_str,
            reason.as_deref().unwrap_or_default(),
        ))?,
        command_id: row.get(5)?,
        generation: row
            .get::<_, Option<i64>>(6)?
            .map(|generation| convert(natural(generation, "generation")))
            .transpose()?,
        inputs_json: row.get(7)?,
        dedupe_key: row.get(8)?,
        state: convert(known(OfferState::ALL, OfferState::as_str, &state))?,
        made_at: row.get(10)?,
        expires: Reading {
            boot: row.get(11)?,
            continuous_ms: row.get(12)?,
            at: row.get(13)?,
        },
        closed_at: row.get(14)?,
        taken_run_id: row.get(15)?,
    })
}

pub(crate) fn select_offer(
    tx: &rusqlite::Connection,
    offer_id: &str,
) -> Result<Option<OfferRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!("SELECT {OFFER_COLUMNS} FROM {OFFERS_FROM} WHERE o.offer_id = ?1"),
            [offer_id],
            read_offer,
        )
        .optional()?)
}

/// Settles an instance not yet settled at `at`: no run in flight, no park, and the leases a
/// scope item held released. Answers whether it was unsettled.
pub(crate) fn settle_instance(
    tx: &rusqlite::Connection,
    instance: &Instance,
    settlement: Settlement,
    at: i64,
) -> Result<bool, StoreError> {
    let items_json = instance.items_json()?;
    let changed = tx.execute(
        "UPDATE flow_steps SET lane = 'settled', settled = ?4, reason = ?5, failed = ?6,
            settled_at = ?7, began_at = coalesce(began_at, ?7), active_run_id = NULL,
            parked_on = NULL, lease_wait_at = NULL
         WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3 AND lane <> 'settled'",
        params![
            instance.flow_run_id,
            instance.step,
            items_json,
            settlement.settled().as_str(),
            settlement.reason(),
            i64::from(settlement.failed()),
            at,
        ],
    )?;
    tx.execute(
        "DELETE FROM flow_leases WHERE flow_run_id = ?1 AND scope = ?2 AND items_json = ?3",
        params![instance.flow_run_id, instance.step, items_json],
    )?;
    Ok(changed == 1)
}

/// Gives each row of `enclosing` that has no `began_at` the instant `at`: the rows of the scopes,
/// and of the steps with `for_each` as a whole, that hold an instance the commit first moves out
/// of `pending` (`spec/storage/transactions.md`, flows). A row named that doesn't exist is
/// refused.
pub(crate) fn stamp_enclosing(
    tx: &rusqlite::Connection,
    enclosing: &[Instance],
    at: i64,
) -> Result<(), StoreError> {
    for row in enclosing {
        let changed = tx.execute(
            "UPDATE flow_steps SET began_at = coalesce(began_at, ?4)
             WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
            params![row.flow_run_id, row.step, row.items_json()?, at],
        )?;
        if changed == 0 {
            return Err(StoreError::Invalid {
                what: format!("no row of {} encloses the step", row.step),
            });
        }
    }
    Ok(())
}

/// Takes an active instance's run out of flight: it parks on the person again, with the park it
/// had, when the person's opening of a waiting step requested the run, which left the park on
/// the row; otherwise it is pending again.
fn reopen_instance(tx: &rusqlite::Connection, row: &InstanceRow) -> Result<(), StoreError> {
    let instance = &row.instance;
    let lane = if row.parked_at.is_some() {
        "parked"
    } else {
        "pending"
    };
    tx.execute(
        "UPDATE flow_steps SET lane = ?4, active_run_id = NULL,
            parked_on = CASE ?4 WHEN 'parked' THEN 'person' END
         WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
        params![
            instance.flow_run_id,
            instance.step,
            instance.items_json()?,
            lane
        ],
    )?;
    Ok(())
}

/// What became of a step run that ended before it settled its instance by its own outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunEnded {
    /// A refusal, a decline or a cancellation: the instance settles `ran`, failed.
    Failed,
    /// Its confirmation ended without a dispatch: a waiting step the person opened parks on the
    /// person again; any other instance settles `ran`, failed.
    ConfirmationEnded,
    /// A restart ended it before its boundary: the instance is pending again, or parked on the
    /// person again when the person had opened it.
    Restarted,
}

/// Gives the instance holding `run_id` in flight its next state once the run ended as `how`
/// says. A run no instance holds, a detached one included, changes nothing.
pub(crate) fn after_run_ended(
    tx: &rusqlite::Connection,
    run_id: &str,
    how: RunEnded,
    at: i64,
) -> Result<(), StoreError> {
    let Some(row) = instance_holding(tx, run_id)? else {
        return Ok(());
    };
    match how {
        RunEnded::Failed => {
            settle_instance(tx, &row.instance, Settlement::Ran { failed: true }, at)?;
        }
        RunEnded::ConfirmationEnded if row.parked_at.is_none() => {
            settle_instance(tx, &row.instance, Settlement::Ran { failed: true }, at)?;
        }
        RunEnded::ConfirmationEnded | RunEnded::Restarted => reopen_instance(tx, &row)?,
    }
    Ok(())
}

/// Records what stopped a step run, keeping a cause already recorded.
pub(crate) fn stopped_by(
    tx: &rusqlite::Connection,
    run_id: &str,
    by: StoppedBy,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE flow_step_runs SET stopped_by = coalesce(stopped_by, ?2) WHERE run_id = ?1",
        params![run_id, by.as_str()],
    )?;
    Ok(())
}

/// The command a run is of, read inside the transaction that changes it.
pub(crate) fn command_of(tx: &rusqlite::Connection, run_id: &str) -> Result<String, StoreError> {
    Ok(tx.query_row(
        "SELECT command_id FROM runs WHERE run_id = ?1",
        [run_id],
        |row| row.get(0),
    )?)
}

/// The facts a hand-off decides from (`spec/protocol/operations.md`, detached runs), read from
/// the step's detached runs and its offers with a key, under every run of the flow's command.
pub(crate) fn hand_off_facts(
    tx: &rusqlite::Connection,
    flow_command_id: &str,
    step: &str,
    key: &str,
    now_ms: i64,
    day_started_at: i64,
) -> Result<HandOffFacts, StoreError> {
    let since = now_ms.saturating_sub(KEY_HOLD_MS);
    let run: Option<String> = tx
        .query_row(
            "SELECT d.run_id FROM flow_step_runs d
             JOIN runs r ON r.run_id = d.run_id
             JOIN runs f ON f.run_id = d.flow_run_id
             WHERE d.detached = 1 AND d.step = ?2 AND d.dedupe_key = ?3 AND f.command_id = ?1
               AND r.requested_at > ?4
             ORDER BY r.requested_at DESC, r.rowid DESC LIMIT 1",
            params![flow_command_id, step, key, since],
            |row| row.get(0),
        )
        .optional()?;
    let offer: Option<String> = tx
        .query_row(
            "SELECT o.offer_id FROM offers o
             JOIN runs f ON f.run_id = o.flow_run_id
             WHERE o.step = ?2 AND o.dedupe_key = ?3 AND f.command_id = ?1
               AND (o.state = 'open' OR (o.state = 'taken' AND o.closed_at > ?4))
             ORDER BY o.made_at DESC, o.rowid DESC LIMIT 1",
            params![flow_command_id, step, key, since],
            |row| row.get(0),
        )
        .optional()?;
    let live: i64 = tx.query_row(
        "SELECT count(*) FROM flow_step_runs d
         JOIN runs r ON r.run_id = d.run_id
         JOIN runs f ON f.run_id = d.flow_run_id
         WHERE d.detached = 1 AND d.step = ?2 AND f.command_id = ?1
           AND r.state NOT IN ('succeeded', 'failed', 'cancelled', 'timed_out',
             'interrupted_unknown', 'rejected')",
        params![flow_command_id, step],
        |row| row.get(0),
    )?;
    let today: i64 = tx.query_row(
        "SELECT count(*) FROM flow_step_runs d
         JOIN runs r ON r.run_id = d.run_id
         JOIN runs f ON f.run_id = d.flow_run_id
         WHERE d.detached = 1 AND d.step = ?2 AND f.command_id = ?1 AND r.requested_at >= ?3",
        params![flow_command_id, step, day_started_at],
        |row| row.get(0),
    )?;
    Ok(HandOffFacts {
        holder: run.map(KeyHolder::Run).or(offer.map(KeyHolder::Offer)),
        live: natural(live, "a count")?,
        today: natural(today, "a count")?,
    })
}

impl Store {
    /// The `flow_runs` row of a flow's run past its boundary.
    pub fn flow_run(&self, run_id: &str) -> Result<Option<FlowRunRow>, StoreError> {
        select_flow_run(&self.conn, run_id)
    }

    /// The chain and the sequence number of its head that a run's first dispatch record names,
    /// which the flow-run caller gate compares a withdrawal of the flow's requester with.
    pub fn dispatch_head(&self, run_id: &str) -> Result<Option<(i64, u64)>, StoreError> {
        dispatch::dispatch_head(&self.conn, run_id)
    }

    /// The revisions a flow's boundary captured, by command ID.
    pub fn flow_captures(&self, run_id: &str) -> Result<Vec<Capture>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, full_file_revision FROM flow_captures
             WHERE flow_run_id = ?1 ORDER BY command_id",
        )?;
        let rows = statement
            .query_map([run_id], |row| {
                Ok(Capture {
                    command_id: row.get(0)?,
                    full_file_revision: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every instance of a flow's run, in the order they began.
    pub fn flow_instances(&self, flow_run_id: &str) -> Result<Vec<InstanceRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {INSTANCE_COLUMNS} FROM flow_steps WHERE flow_run_id = ?1 ORDER BY rowid"
        ))?;
        let rows = statement
            .query_map([flow_run_id], read_instance)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One instance.
    pub fn flow_instance(&self, instance: &Instance) -> Result<Option<InstanceRow>, StoreError> {
        select_instance(&self.conn, instance)
    }

    /// Every step run of a flow's run, detached ones included, in the order they were claimed.
    pub fn flow_step_runs(&self, flow_run_id: &str) -> Result<Vec<StepRunRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {STEP_RUN_COLUMNS} FROM flow_step_runs WHERE flow_run_id = ?1 ORDER BY rowid"
        ))?;
        let rows = statement
            .query_map([flow_run_id], read_step_run)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The `runs` row of every step run of a flow's run, detached ones included, in the order
    /// they were recorded: the rows of the runs [`Store::flow_step_runs`] names, in one read
    /// instead of one [`Store::run`] each.
    pub fn flow_step_run_rows(&self, flow_run_id: &str) -> Result<Vec<RunRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM runs
             WHERE run_id IN (SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1)
             ORDER BY rowid"
        ))?;
        let rows = statement
            .query_map([flow_run_id], read_run)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// A run's parentage, for a step run or a detached run: `run.status`'s `parent`.
    pub fn step_parent(&self, run_id: &str) -> Result<Option<StepRunRow>, StoreError> {
        select_step_run(&self.conn, run_id)
    }

    /// A poll's attempt records, in attempt and claim order.
    pub fn poll_attempts(&self, run_id: &str) -> Result<Vec<AttemptRow>, StoreError> {
        attempts_of(&self.conn, run_id)
    }

    /// The runs of polls past their first dispatch whose next attempt record is `queued`, which
    /// the step dispatch transaction takes, in the order the attempts were claimed.
    pub fn queued_poll_attempts(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.run_id FROM poll_attempts p JOIN runs r ON r.run_id = p.run_id
             WHERE p.state = 'queued' AND r.state = 'running'
             ORDER BY p.claimed_at, p.rowid",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    /// The detached runs in `queued`, which the step dispatch transaction takes whether or not
    /// the flow that handed them off is still running, in the order they were requested.
    pub fn queued_detached_runs(&self) -> Result<Vec<StepRunRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {STEP_RUN_COLUMNS} FROM flow_step_runs
             WHERE detached = 1 AND run_id IN (SELECT run_id FROM runs WHERE state = 'queued')
             ORDER BY (SELECT requested_at FROM runs r WHERE r.run_id = flow_step_runs.run_id),
               rowid"
        ))?;
        let rows = statement
            .query_map([], read_step_run)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every offer a flow's run made, in the order they were made.
    pub fn flow_offers(&self, flow_run_id: &str) -> Result<Vec<OfferRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {OFFER_COLUMNS} FROM {OFFERS_FROM} WHERE o.flow_run_id = ?1 ORDER BY o.rowid"
        ))?;
        let rows = statement
            .query_map([flow_run_id], read_offer)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One offer.
    pub fn offer(&self, offer_id: &str) -> Result<Option<OfferRow>, StoreError> {
        select_offer(&self.conn, offer_id)
    }

    /// Every open offer, newest `made_at` first, then by flow run ID, then in the order the flow
    /// made them.
    pub fn open_offers(&self) -> Result<Vec<OfferRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {OFFER_COLUMNS} FROM {OFFERS_FROM} WHERE o.state = 'open'
             ORDER BY o.made_at DESC, o.flow_run_id, o.rowid"
        ))?;
        let rows = statement
            .query_map([], read_offer)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The offer a run was taken from: `run.status`'s `offer`.
    pub fn offer_taken_by(&self, run_id: &str) -> Result<Option<OfferRow>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {OFFER_COLUMNS} FROM {OFFERS_FROM} WHERE o.taken_run_id = ?1"),
                [run_id],
                read_offer,
            )
            .optional()?)
    }

    /// Every instance parked on the person, newest park first, then by flow run ID, then in the
    /// order they began.
    pub fn waiting_steps(&self) -> Result<Vec<InstanceRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {INSTANCE_COLUMNS} FROM flow_steps
             WHERE lane = 'parked' AND parked_on = 'person'
             ORDER BY parked_at DESC, flow_run_id, rowid"
        ))?;
        let rows = statement
            .query_map([], read_instance)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The flow runs a step run of which, a detached one before its boundary included, waits for
    /// the person's confirmation, each once, in the order their step runs were requested.
    pub fn flows_awaiting_confirmation(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT s.flow_run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
             WHERE r.state = 'awaiting_confirmation'
             GROUP BY s.flow_run_id ORDER BY min(r.rowid)",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    /// The flow runs a step run of which has a `pending` confirmation, in `awaiting_confirmation`
    /// or, once the person confirmed it, `queued`, each once, in the order their step runs were
    /// requested: the runs the expire transaction judges again, whose flows it reads, a detached
    /// run's flow that ended included.
    pub fn flows_with_pending_confirmation(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT s.flow_run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
             JOIN confirmations c ON c.run_id = r.run_id
             WHERE c.state = 'pending' AND r.state IN ('awaiting_confirmation', 'queued')
             GROUP BY s.flow_run_id ORDER BY min(r.rowid)",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    /// The leases a flow's live items hold, by name and integer.
    pub fn flow_leases(&self, flow_run_id: &str) -> Result<Vec<LeaseRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT name, value, flow_run_id, scope, items_json, taken_at FROM flow_leases
             WHERE flow_run_id = ?1 ORDER BY name, value",
        )?;
        let rows = statement
            .query_map([flow_run_id], |row| {
                let items_json: String = row.get(4)?;
                Ok(LeaseRow {
                    name: row.get(0)?,
                    value: convert(natural(row.get(1)?, "lease value"))?,
                    item: convert(Instance::from_columns(
                        row.get(2)?,
                        row.get(3)?,
                        &items_json,
                    ))?,
                    taken_at: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every item waiting for its leases, of every flow, in the order they began to wait, which
    /// is the order they take them in.
    pub fn lease_waiters(&self) -> Result<Vec<InstanceRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {INSTANCE_COLUMNS} FROM flow_steps WHERE lease_wait_at IS NOT NULL
             ORDER BY lease_wait_at, rowid"
        ))?;
        let rows = statement
            .query_map([], read_instance)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every flow's run past its boundary that is still `running`, which the coordinator
    /// evaluates, in the order they were recorded.
    pub fn running_flows(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.run_id FROM runs r JOIN flow_runs f ON f.run_id = r.run_id
             WHERE r.state = 'running' ORDER BY r.requested_at, r.rowid",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    /// The earliest continuous reading in the boot session `boot` after `after` at which
    /// something of a flow is due: a running flow's deadline not yet stopped, the end of a park on
    /// `next_attempt`, or the first instant after a wait on the person or an open offer, each of
    /// which lasts through its end ([`FlowClock::has_passed`]). None when nothing is waiting on
    /// the flow's clock after it; what is due already is the coordinator's to settle.
    pub fn next_flow_wake(&self, boot: &str, after: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT min(due) FROM (
               SELECT f.deadline_continuous_ms AS due FROM flow_runs f
               JOIN runs r ON r.run_id = f.run_id
               WHERE r.state = 'running' AND f.deadline_stopped_at IS NULL
                 AND f.deadline_boot = ?1
               UNION ALL
               SELECT until_continuous_ms + (parked_on = 'person') FROM flow_steps
               WHERE lane = 'parked' AND until_boot = ?1
               UNION ALL
               SELECT expires_continuous_ms + 1 FROM offers
               WHERE state = 'open' AND expires_boot = ?1)
             WHERE due > ?2",
            params![boot, after],
            |row| row.get(0),
        )?)
    }

    /// What a hand-off of `step` of the flow `flow_command_id` with `key` would decide from now,
    /// with `day_started_at` the start of the current day in the time zone the runtime's clock is
    /// set to. The hand-off transaction reads the same inside its commit.
    pub fn hand_off_facts(
        &self,
        flow_command_id: &str,
        step: &str,
        key: &str,
        now_ms: i64,
        day_started_at: i64,
    ) -> Result<HandOffFacts, StoreError> {
        hand_off_facts(
            &self.conn,
            flow_command_id,
            step,
            key,
            now_ms,
            day_started_at,
        )
    }
}
