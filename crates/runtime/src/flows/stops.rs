//! What stops a flow (`spec/policy/flows.md`, the flow-run caller): the flow-run caller gate
//! holds for a step run while nothing has, and once something has, no later step of the flow
//! dispatches and the flow ends `cancelled`, or `timed_out` at its deadline
//! (`spec/results/flows.md`, the flow's state).
//!
//! Every reading here is of rows and the chain read inside the transaction that decides, and of
//! one reading of the flow's clock, so the coordinator decides from them alone (decision 0017).
//! [`requester_withdrawn_at`] and [`first_stop`] decide nothing: they say what `run.status`
//! reports of what stopped the flow.
//!
//! **A sub-flow** is requested by the flow-run caller of its parent ([`Requester::Parent`]). Its
//! parent's cancellation and deadline are written on its own rows, and its withdrawn requester is
//! its parent's, so each is its own stop, except that a sub-flow a clean-up step names has no
//! withdrawn requester, since its parent's leaves that step to run (`spec/policy/flows.md`, the
//! flow-run caller); every other stop of its parent, at any depth above it,
//! stops it through the flow-run caller, and only its parent reports it
//! (`spec/protocol/operations.md`, a flow's first stop).
//!
//! **A detached flow**, a sub-flow a `detach` step handed off, takes its requester from its parent
//! the same way, so its withdrawn requester is its parent's, and needs nothing else of its parent
//! once handed off: neither its parent's cancellation, deadline nor any other stop of a flow above
//! it reaches it (`spec/policy/flows.md`, the flow-run caller).

use overcoil_protocol::Time;
use overcoil_protocol::ops::{FlowStop, FlowStopCause};
use overcoil_protocol::time::parse_time;
use overcoil_store::chain::{ChainRecord, Integrity};
use overcoil_store::flows::{FlowClock, FlowRunRow, Reading, StoppedBy};
use overcoil_store::instant::to_time;
use overcoil_store::policy::{ChildPin, Payload, RevocationSubject, RunningFlowsFinish};
use overcoil_store::runs::RunRow;

use crate::chain::ChainView;
use crate::gates;

/// Who requested a flow, which the flow-run caller gate reads in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requester {
    Principal(String),
    Schedule(String),
    /// The flow-run caller of a sub-flow's parent, which holds while the parent's caller gate
    /// would hold for the step that names the sub-flow (`spec/policy/flows.md`, the flow-run
    /// caller).
    Parent(Box<ParentCaller>),
}

/// What a sub-flow's flow-run caller reads of the flow that started it: the parent's basis, its
/// deadline, and whether the step that names the sub-flow is one of its clean-up steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentCaller {
    /// The parent's run.
    pub run_id: String,
    pub basis: FlowBasis,
    /// The parent's deadline, as its row past its boundary holds it.
    pub deadline: Reading,
    /// Whether the parent's step that names the sub-flow is a clean-up step, which still runs
    /// after the parent's cancellation and its withdrawn requester.
    pub cleanup: bool,
    /// Whether the parent's step handed the flow off: then only the parent's requester reaches
    /// it.
    pub detached: bool,
}

impl Requester {
    /// The requester a flow's run records: its schedule, or else its principal.
    pub fn of(run: &RunRow) -> Self {
        match (&run.schedule_id, run.requester()) {
            (Some(schedule_id), _) => Self::Schedule(schedule_id.clone()),
            (None, principal) => Self::Principal(principal.unwrap_or_default().to_owned()),
        }
    }

    /// The parent's caller, for a sub-flow or a detached flow; none for a flow a principal or a
    /// schedule requested.
    pub fn parent(&self) -> Option<&ParentCaller> {
        match self {
            Self::Parent(parent) => Some(parent),
            _ => None,
        }
    }

    /// The parent's caller, for a sub-flow that wasn't handed off, whose parent's stops reach it
    /// and whose steps share its parent's scratch folder; none otherwise.
    pub fn attached_parent(&self) -> Option<&ParentCaller> {
        self.parent().filter(|parent| !parent.detached)
    }

    /// The principal or schedule that requested the flow at the top of a chain of sub-flows.
    pub fn origin(&self) -> &Self {
        match self {
            Self::Parent(parent) => parent.basis.requester.origin(),
            requester => requester,
        }
    }
}

/// What a flow's run rests on, read from its dispatch record once it passed its boundary: the
/// flow's command and admission generation, its pins, the chain head the dispatch verified, and
/// who requested it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowBasis {
    pub command_id: String,
    /// The flow's admission generation; none for a flow that runs without approval, which rests on
    /// no admission and pins nothing (`spec/policy/flows.md`, a flow without approval).
    pub generation: Option<u64>,
    /// The pins that matched their child at the boundary.
    pub pins: Vec<ChildPin>,
    /// The other children of a flow with an approval, by command ID: each changed since it and
    /// needed none, so its steps run without approval (`spec/policy/flows.md`, when a pin
    /// holds). Empty for a flow without approval.
    pub without_approval: Vec<String>,
    /// The chain and the sequence number of its head the flow's dispatch record names.
    pub chain_head: Option<(i64, u64)>,
    pub requester: Requester,
}

/// What has stopped the flow, if anything has, by the first of these that holds: its deadline,
/// committed or due on the flow's clock; a cancellation of its run; its run no longer running;
/// lockdown, in force or recorded on the flow's run; a recovery that replaced the chain the
/// flow's dispatch record names; a stop the chain recorded since that head, which is what
/// [`first_stop`] reads, so the flow stays stopped once one commits, whatever decision follows;
/// a new admission generation, or a revocation, of the flow or of a child it pins, or a disable
/// of either, in force; and a withdrawn requester that no decision since let the flow finish.
pub fn stopped(
    basis: &FlowBasis,
    run: &RunRow,
    flow: Option<&FlowRunRow>,
    records: &[ChainRecord],
    integrity: Integrity,
    clock: &FlowClock,
) -> Option<StoppedBy> {
    if let Some(flow) = flow
        && (flow.deadline_stopped_at.is_some() || clock.is_due(&flow.deadline))
    {
        return Some(StoppedBy::FlowDeadline);
    }
    if due_ancestor(basis, clock).is_some() {
        return Some(StoppedBy::FlowDeadline);
    }
    if run.cancel_requested_at.is_some() {
        return Some(StoppedBy::Cancellation);
    }
    let locked = integrity.lockdown().is_some()
        || flow.is_some_and(|flow| flow.lockdown_stopped_at.is_some());
    if run.state != "running" || flow.is_none() || locked || !on_its_chain(basis, records) {
        return Some(StoppedBy::FlowStopped);
    }
    (since_head(basis, records).any(|record| chain_stop(basis, &record.payload).is_some())
        || approval_changed(basis, records)
        || parent_stopped(basis, records)
        || !requester_in_force(basis, records))
    .then_some(StoppedBy::FlowStopped)
}

/// The run of the nearest flow above a sub-flow, at any depth up to the first flow that handed
/// one off, whose deadline is due on the flow's clock. Its stop is written on the sub-flow's rows
/// when it commits (`spec/storage/transactions.md`, flow.deadline); until then the sub-flow reads
/// it from its parents' rows, and the coordinator commits it before the sub-flow makes any other
/// move.
pub fn due_ancestor<'a>(basis: &'a FlowBasis, clock: &FlowClock) -> Option<&'a str> {
    let mut requester = &basis.requester;
    while let Some(parent) = requester.attached_parent() {
        if clock.is_due(&parent.deadline) {
            return Some(&parent.run_id);
        }
        requester = &parent.basis.requester;
    }
    None
}

/// Whether a stop of a sub-flow's parent that isn't written on the sub-flow's own rows stops it
/// through the flow-run caller, at any depth above it: a recovery that replaced the chain the
/// parent's dispatch record names, or a new admission generation, a revocation or a disable of
/// the parent or of a child it pins. Its cancellation, deadline and withdrawn requester are the
/// sub-flow's own stops. False for a flow with no parent, and for a detached flow, which needs
/// nothing of its parent but its requester.
fn parent_stopped(basis: &FlowBasis, records: &[ChainRecord]) -> bool {
    let Some(parent) = basis.requester.attached_parent() else {
        return false;
    };
    let parent_basis = &parent.basis;
    !on_its_chain(parent_basis, records)
        || since_head(parent_basis, records).any(|record| {
            chain_stop(parent_basis, &record.payload)
                .is_some_and(|(cause, _)| cause != FlowStopCause::RequesterWithdrawn)
        })
        || approval_changed(parent_basis, records)
        || parent_stopped(parent_basis, records)
}

/// What has stopped the flow for its clean-up steps (`spec/policy/flows.md`, clean-up steps after
/// a stop): [`stopped`] without its cancellation and its withdrawn requester, after which a
/// clean-up step still runs; every other stop keeps one from running.
pub fn stopped_for_cleanup(
    basis: &FlowBasis,
    run: &RunRow,
    flow: Option<&FlowRunRow>,
    records: &[ChainRecord],
    integrity: Integrity,
    clock: &FlowClock,
) -> Option<StoppedBy> {
    if let Some(flow) = flow
        && (flow.deadline_stopped_at.is_some() || clock.is_due(&flow.deadline))
    {
        return Some(StoppedBy::FlowDeadline);
    }
    if due_ancestor(basis, clock).is_some() {
        return Some(StoppedBy::FlowDeadline);
    }
    let locked = integrity.lockdown().is_some()
        || flow.is_some_and(|flow| flow.lockdown_stopped_at.is_some());
    if run.state != "running" || flow.is_none() || locked || !on_its_chain(basis, records) {
        return Some(StoppedBy::FlowStopped);
    }
    (since_head(basis, records).any(|record| {
        chain_stop(basis, &record.payload)
            .is_some_and(|(cause, _)| cause != FlowStopCause::RequesterWithdrawn)
    }) || approval_changed(basis, records)
        || parent_stopped(basis, records))
    .then_some(StoppedBy::FlowStopped)
}

/// Whether `records`, the current chain's, are of the chain the flow's dispatch record names. A
/// recovery replaces the chain and no admission survives it (`spec/policy/chain.md`, recovery),
/// so a flow whose boundary verified a replaced chain never goes on, whatever the person approves
/// in the new one, where generations start again at 1.
fn on_its_chain(basis: &FlowBasis, records: &[ChainRecord]) -> bool {
    basis.chain_head.is_some_and(|(chain_id, _)| {
        records
            .first()
            .is_some_and(|record| record.chain_id == chain_id)
    })
}

/// The records later in the chain than the head the flow's dispatch record names: none when it
/// names no head.
fn since_head<'a>(
    basis: &FlowBasis,
    records: &'a [ChainRecord],
) -> impl Iterator<Item = &'a ChainRecord> {
    let head = basis.chain_head;
    records.iter().filter(move |record| {
        head.is_some_and(|(chain_id, seq)| record.chain_id == chain_id && record.seq > seq)
    })
}

/// Whether the approval the flow rests on changed since its boundary: a new admission
/// generation, a revocation or a disable of the flow or of a child it pins. A flow that runs
/// without approval rests on none, so only a disable of the flow stops it. A child that ran
/// without approval at the boundary had no generation the flow rests on, so only its disable
/// shows here; [`first_stop`] reads the records since.
pub fn approval_changed(basis: &FlowBasis, records: &[ChainRecord]) -> bool {
    let chain = ChainView::new(records);
    let changed = |command_id: &str, generation: u64| {
        chain
            .admission(command_id)
            .is_none_or(|current| current.payload.generation != generation)
            || chain.admission_revoked(command_id, generation)
            || chain.disabled(command_id)
    };
    let Some(generation) = basis.generation else {
        return chain.disabled(&basis.command_id);
    };
    changed(&basis.command_id, generation)
        || basis
            .pins
            .iter()
            .any(|pin| changed(&pin.command_id, pin.generation))
        || basis
            .without_approval
            .iter()
            .any(|command_id| chain.disabled(command_id))
}

/// Whether the flow's requester is in force for it (`spec/policy/flows.md`, a withdrawn
/// requester). Once a decision withdrew it since the flow's boundary, later in the chain than the
/// head the flow's dispatch record names, only those decisions say: it is in force exactly when
/// every one of them let the flow finish, so a schedule resumed after a pause that stopped the
/// flow lets nothing of it go on. With no withdrawal since, it is in force while it would still
/// pass the caller gate, which reads no admission generation, so a new admission generation of
/// a flow above a detached flow is no stop of the detached flow.
pub fn requester_in_force(basis: &FlowBasis, records: &[ChainRecord]) -> bool {
    let withdrawals: Vec<Option<RunningFlowsFinish>> = since_head(basis, records)
        .filter_map(|record| withdrawal(&basis.requester, &record.payload))
        .collect();
    if !withdrawals.is_empty() {
        return withdrawals.iter().all(Option::is_some);
    }
    let chain = ChainView::new(records);
    match &basis.requester {
        Requester::Principal(principal_id) => gates::enrolled_caller(&chain, principal_id).is_ok(),
        Requester::Schedule(schedule_id) => {
            gates::schedule_caller(&chain, schedule_id, &basis.command_id).is_ok()
        }
        // A clean-up step of the parent still runs after its requester was withdrawn, and so
        // does the sub-flow it names; otherwise the parent's requester is the sub-flow's, and a
        // detached flow's.
        Requester::Parent(parent) => parent.cleanup || requester_in_force(&parent.basis, records),
    }
}

/// When the chain recorded the decision that stopped the flow by withdrawing its requester
/// (`spec/protocol/operations.md`, a flow's run), as [`requester_in_force`] reads the chain: the
/// first record later in the chain than the head the flow's dispatch record names, recorded
/// before the run's end when it ended, that withdrew the requester without letting the flow
/// finish, once any record since that head withdrew it. When none did, a flow the flow-run caller
/// requested reads the records since its parent's head the same way, and so on up to the flow a
/// principal or a schedule requested, so a detached flow that passed its boundary after its
/// parent's requester was withdrawn reports that withdrawal; a sub-flow a clean-up step names has
/// none. Both instants are milliseconds, so a record of the run's last millisecond counts as
/// recorded at its end, not before it. `records` are the chain's from [`earliest_head`] on, and a
/// record of another chain or at or before a flow's head is no withdrawal since its boundary.
pub fn requester_withdrawn_at(
    basis: &FlowBasis,
    records: &[ChainRecord],
    ended_at: Option<i64>,
) -> Option<Time> {
    let before_end = |record: &&ChainRecord| {
        ended_at.is_none_or(|ended_at| {
            parse_time(&record.recorded_at).is_some_and(|recorded_at| recorded_at < ended_at)
        })
    };
    let mut flow = basis;
    loop {
        let mut withdrawals = since_head(flow, records)
            .filter(before_end)
            .filter_map(|record| withdrawal(&flow.requester, &record.payload).map(|w| (record, w)))
            .peekable();
        if withdrawals.peek().is_some() {
            return withdrawals
                .find(|(_, finish)| finish.is_none())
                .map(|(record, _)| record.recorded_at.clone());
        }
        match &flow.requester {
            Requester::Parent(parent) if !parent.cleanup => flow = &parent.basis,
            _ => return None,
        }
    }
}

/// The earliest head on the chain the flow's dispatch record names that
/// [`requester_withdrawn_at`] reads records after: the flow's own, or the head of a flow above it
/// whose requester it takes; none when its dispatch record names no head.
pub fn earliest_head(basis: &FlowBasis) -> Option<(i64, u64)> {
    let (chain_id, mut earliest) = basis.chain_head?;
    let mut flow = basis;
    while let Requester::Parent(parent) = &flow.requester {
        if parent.cleanup {
            break;
        }
        flow = &parent.basis;
        if let Some((parent_chain, head)) = flow.chain_head
            && parent_chain == chain_id
        {
            earliest = earliest.min(head);
        }
    }
    Some((chain_id, earliest))
}

/// The stops a flow's run records in its own rows, each as the instant the store wrote it
/// (`spec/protocol/operations.md`, a flow's first stop).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedStops {
    /// When its cancellation was requested.
    pub cancelled_at: Option<i64>,
    /// When its deadline stop committed.
    pub deadline_stopped_at: Option<i64>,
    /// When a restart ended the earliest of its step runs settled `interrupted_unknown`.
    pub interrupted_at: Option<i64>,
    /// When the runtime observed the lockdown the coordinator, or a recovery, first found it in.
    pub lockdown_stopped_at: Option<i64>,
}

/// What stopped the flow first (`spec/protocol/operations.md`, a flow's first stop): the earliest
/// of the stops its rows record, of the first stop the chain records later than the head the
/// flow's dispatch record names and before the run ended, and of its withdrawn requester
/// ([`requester_withdrawn_at`]); at the same instant, the cause [`FlowStopCause::ALL`] lists
/// first. None while nothing has stopped it.
pub fn first_stop(
    basis: &FlowBasis,
    records: &[ChainRecord],
    ended_at: Option<i64>,
    recorded: &RecordedStops,
) -> Option<FlowStop> {
    let row = |cause: FlowStopCause, at: Option<i64>| {
        at.map(|at| {
            (
                at,
                FlowStop {
                    cause,
                    at: to_time(at),
                    command_id: None,
                },
            )
        })
    };
    let chain = since_head(basis, records).filter_map(|record| {
        let at = parse_time(&record.recorded_at)?;
        if ended_at.is_some_and(|ended_at| at >= ended_at) {
            return None;
        }
        let (cause, command_id) = chain_stop(basis, &record.payload)
            .filter(|(cause, _)| *cause != FlowStopCause::RequesterWithdrawn)?;
        Some((
            at,
            FlowStop {
                cause,
                at: record.recorded_at.clone(),
                command_id,
            },
        ))
    });
    let withdrawn = requester_withdrawn_at(basis, records, ended_at).and_then(|at| {
        Some((
            parse_time(&at)?,
            FlowStop {
                cause: FlowStopCause::RequesterWithdrawn,
                at,
                command_id: None,
            },
        ))
    });
    let rank = |cause: FlowStopCause| FlowStopCause::ALL.iter().position(|each| *each == cause);
    // Every chain stop is ranked, so of two the chain recorded in one millisecond the higher
    // cause is the first, and of two alike the earlier record.
    [
        row(FlowStopCause::Cancellation, recorded.cancelled_at),
        row(FlowStopCause::Deadline, recorded.deadline_stopped_at),
        row(FlowStopCause::Interrupted, recorded.interrupted_at),
        row(FlowStopCause::Lockdown, recorded.lockdown_stopped_at),
    ]
    .into_iter()
    .flatten()
    .chain(chain)
    .chain(withdrawn)
    .min_by_key(|(at, stop)| (*at, rank(stop.cause)))
    .map(|(_, stop)| stop)
}

/// The stop a chain record makes of the flow, with the command whose approval it changed: a new
/// admission generation, a revocation of the pinned generation or a disable of the flow or of a
/// child it pins, or a withdrawal of its requester that didn't let it finish. Any new generation or
/// revocation of a child that runs without approval in an approved flow stops the flow too.
fn chain_stop(basis: &FlowBasis, payload: &Payload) -> Option<(FlowStopCause, Option<String>)> {
    // The flow, and each child it pins, with the generation the run rests on: none for the flow
    // of a run without approval, which no admission or revocation stops and a disable does.
    let pinned = |command_id: &str| {
        if command_id == basis.command_id {
            return Some(basis.generation);
        }
        basis
            .pins
            .iter()
            .find(|pin| pin.command_id == command_id)
            .map(|pin| Some(pin.generation))
    };
    let unpinned = |command_id: &str| basis.without_approval.iter().any(|id| id == command_id);
    let changed =
        |cause: FlowStopCause, command_id: &str| Some((cause, Some(command_id.to_owned())));
    match payload {
        Payload::Admission(admission) if unpinned(&admission.command_id) => {
            changed(FlowStopCause::NewGeneration, &admission.command_id)
        }
        Payload::Admission(admission) => pinned(&admission.command_id)
            .flatten()
            .filter(|generation| *generation != admission.generation)
            .and_then(|_| changed(FlowStopCause::NewGeneration, &admission.command_id)),
        Payload::Revocation(revocation) if revocation.subject == RevocationSubject::Admission => {
            let command_id = revocation.command_id.as_deref()?;
            if unpinned(command_id) {
                return changed(FlowStopCause::Revocation, command_id);
            }
            pinned(command_id)
                .flatten()
                .filter(|generation| revocation.generation.is_none_or(|g| g == *generation))
                .and_then(|_| changed(FlowStopCause::Revocation, command_id))
        }
        Payload::CommandDisable(disable) if disable.disabled => pinned(&disable.command_id)
            .or_else(|| unpinned(&disable.command_id).then_some(None))
            .and_then(|_| changed(FlowStopCause::Disable, &disable.command_id)),
        payload => matches!(withdrawal(&basis.requester, payload), Some(None))
            .then_some((FlowStopCause::RequesterWithdrawn, None)),
    }
}

/// The choice a record that withdraws the requester carries for its running flows, or none when
/// the record doesn't withdraw it.
fn withdrawal(requester: &Requester, payload: &Payload) -> Option<Option<RunningFlowsFinish>> {
    match (requester, payload) {
        // A sub-flow's withdrawn requester is its parent's, unless it is a clean-up step of the
        // parent, which a withdrawn requester leaves to run.
        (Requester::Parent(parent), payload) => {
            if parent.cleanup {
                None
            } else {
                withdrawal(&parent.basis.requester, payload)
            }
        }
        (Requester::Principal(principal_id), Payload::Revocation(revocation))
            if revocation.subject == RevocationSubject::ClientEnrollment
                && revocation.principal_id.as_deref() == Some(principal_id) =>
        {
            Some(revocation.running_flows)
        }
        (Requester::Schedule(schedule_id), Payload::Revocation(revocation))
            if revocation.subject == RevocationSubject::ScheduleEnablement
                && revocation.schedule_id.as_deref() == Some(schedule_id) =>
        {
            Some(revocation.running_flows)
        }
        (Requester::Schedule(schedule_id), Payload::ScheduleEnablement(enablement))
            if !enablement.enabled && enablement.schedule_id == *schedule_id =>
        {
            Some(enablement.running_flows)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_protocol::ops::{Capability, ClientKind};
    use overcoil_store::instant::to_time;
    use overcoil_store::policy::{
        Admission, ClientEnrollment, CommandDisable, Revocation, RevocationSubject,
    };

    const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3";
    const CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    const PRINCIPAL: &str = "prn_01kd0000000000000000000001";

    fn admission(command_id: &str, generation: u64) -> Payload {
        let admission: Admission = serde_json::from_value(serde_json::json!({
            "command_id": command_id,
            "executable_digest": "e",
            "full_file_revision": "f",
            "generation": generation,
            "policy": "allow_scoped",
            "profiles": [],
            "root": "root",
            "schema_digest": "s",
            "scope": {"kind": "any_valid"},
            "secret_grants": [],
            "source": {"root": "fixtures", "path": "a.md"},
        }))
        .unwrap();
        Payload::Admission(admission)
    }

    fn revocation(subject: RevocationSubject) -> Revocation {
        Revocation {
            capability: None,
            command_id: None,
            generation: None,
            output_folder_id: None,
            principal_id: None,
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject,
        }
    }

    fn chain(payloads: Vec<Payload>) -> Vec<ChainRecord> {
        payloads
            .into_iter()
            .enumerate()
            .map(|(index, payload)| ChainRecord {
                chain_id: 1,
                seq: index as u64 + 1,
                recorded_at: to_time(1),
                payload,
            })
            .collect()
    }

    /// The flow, its child and its requester's enrollment, with the flow's boundary at the
    /// head they make.
    fn approved() -> Vec<Payload> {
        vec![
            Payload::ClientEnrollment(ClientEnrollment {
                capabilities: vec![Capability::RunsRequest],
                client_kind: ClientKind::Cli,
                enrollment_id: "enr_01kd0000000000000000000001".to_owned(),
                name: "agent".to_owned(),
                principal_id: PRINCIPAL.to_owned(),
                writable_roots: Vec::new(),
            }),
            admission(CHILD, 1),
            admission(FLOW, 1),
        ]
    }

    fn basis() -> FlowBasis {
        FlowBasis {
            command_id: FLOW.to_owned(),
            generation: Some(1),
            pins: vec![ChildPin {
                command_id: CHILD.to_owned(),
                executable_digest: "e".to_owned(),
                generation: 1,
            }],
            without_approval: Vec::new(),
            chain_head: Some((1, 3)),
            requester: Requester::Principal(PRINCIPAL.to_owned()),
        }
    }

    #[test]
    fn a_new_generation_revocation_or_disable_of_the_flow_or_a_pin_stops_it() {
        assert!(!approval_changed(&basis(), &chain(approved())));
        let revoked = |command_id: &str| {
            let mut revocation = revocation(RevocationSubject::Admission);
            revocation.command_id = Some(command_id.to_owned());
            Payload::Revocation(revocation)
        };
        let disabled = |command_id: &str| {
            Payload::CommandDisable(CommandDisable {
                command_id: command_id.to_owned(),
                disabled: true,
            })
        };
        for command_id in [FLOW, CHILD] {
            for change in [
                admission(command_id, 2),
                revoked(command_id),
                disabled(command_id),
            ] {
                let mut payloads = approved();
                payloads.push(change.clone());
                assert!(
                    approval_changed(&basis(), &chain(payloads)),
                    "{command_id}: {change:?}"
                );
            }
        }
    }

    #[test]
    fn a_withdrawn_requester_stays_in_force_only_where_every_withdrawal_let_the_flow_finish() {
        let revoke = |finish: bool| {
            let mut revocation = revocation(RevocationSubject::ClientEnrollment);
            revocation.principal_id = Some(PRINCIPAL.to_owned());
            revocation.running_flows = finish.then_some(RunningFlowsFinish::Finish);
            Payload::Revocation(revocation)
        };
        assert!(requester_in_force(&basis(), &chain(approved())));
        for (withdrawals, in_force) in [
            (vec![revoke(true)], true),
            (vec![revoke(false)], false),
            (vec![revoke(true), revoke(false)], false),
        ] {
            let mut payloads = approved();
            payloads.extend(withdrawals.clone());
            assert_eq!(
                requester_in_force(&basis(), &chain(payloads)),
                in_force,
                "{withdrawals:?}"
            );
        }
        // A withdrawal at or before the head the flow's dispatch verified isn't one since its
        // boundary: the flow never had that requester in force.
        let mut payloads = approved();
        payloads.push(revoke(true));
        let before = FlowBasis {
            without_approval: Vec::new(),
            chain_head: Some((1, 4)),
            ..basis()
        };
        assert!(!requester_in_force(&before, &chain(payloads)));
    }

    #[test]
    fn a_schedule_resumed_after_a_stop_lets_nothing_of_the_flow_go_on() {
        use overcoil_store::policy::ScheduleEnablement;

        const SCHEDULE: &str = "sch_01kd0000000000000000000001";
        let enablement = |enabled: bool, finish: bool| {
            Payload::ScheduleEnablement(ScheduleEnablement {
                command_id: FLOW.to_owned(),
                enabled,
                generation: Some(1),
                running_flows: finish.then_some(RunningFlowsFinish::Finish),
                schedule_id: SCHEDULE.to_owned(),
            })
        };
        let mut approved = approved();
        approved.push(enablement(true, false));
        // The flow's boundary verified the chain up to the enablement.
        let basis = FlowBasis {
            without_approval: Vec::new(),
            chain_head: Some((1, 4)),
            requester: Requester::Schedule(SCHEDULE.to_owned()),
            ..basis()
        };
        let with = |decisions: Vec<Payload>| {
            let mut payloads = approved.clone();
            payloads.extend(decisions);
            requester_in_force(&basis, &chain(payloads))
        };
        assert!(with(Vec::new()));
        // Paused with `stop` and resumed: the schedule passes the caller gate again, and the
        // flow stays stopped.
        assert!(!with(vec![
            enablement(false, false),
            enablement(true, false)
        ]));
        // Paused with `finish` and resumed: the flow goes on.
        assert!(with(vec![enablement(false, true), enablement(true, false)]));
        // Paused with `finish`, resumed and paused with `stop`: the later decision stops it.
        assert!(!with(vec![
            enablement(false, true),
            enablement(true, false),
            enablement(false, false),
        ]));
    }

    /// A schedule is in force for the flow it requested, its sub-flows and the detached flows it
    /// handed off until a pause withdraws it: the caller gate reads no admission generation, since
    /// the approval in force is the enablement of a schedule of the file, so a new admission
    /// generation of the flow is no withdrawal (it stops the flow itself as a new generation
    /// does). A revocation of its enablement, which a removal of a schedule kept from before
    /// schedules moved into the files appended, withdraws it too.
    #[test]
    fn a_schedule_stays_in_force_for_its_flows_until_a_pause() {
        use overcoil_store::policy::ScheduleEnablement;

        const SCHEDULE: &str = "sch_01kd0000000000000000000001";
        let enablement = |enabled: bool, generation: u64| {
            Payload::ScheduleEnablement(ScheduleEnablement {
                command_id: FLOW.to_owned(),
                enabled,
                generation: Some(generation),
                running_flows: None,
                schedule_id: SCHEDULE.to_owned(),
            })
        };
        let mut approved = approved();
        approved.push(enablement(true, 1));
        let scheduled = FlowBasis {
            without_approval: Vec::new(),
            chain_head: Some((1, 4)),
            requester: Requester::Schedule(SCHEDULE.to_owned()),
            ..basis()
        };
        let below = |detached: bool| FlowBasis {
            command_id: CHILD.to_owned(),
            generation: Some(1),
            pins: Vec::new(),
            without_approval: Vec::new(),
            chain_head: Some((1, 4)),
            requester: Requester::Parent(Box::new(ParentCaller {
                run_id: "run_parent".to_owned(),
                basis: scheduled.clone(),
                deadline: Reading {
                    boot: "boot".to_owned(),
                    continuous_ms: 60_000,
                    at: 60_000,
                },
                cleanup: false,
                detached,
            })),
        };
        // A sub-flow of the detached flow reads the schedule through it.
        let under_detached = FlowBasis {
            requester: Requester::Parent(Box::new(ParentCaller {
                run_id: "run_detached".to_owned(),
                basis: below(true),
                deadline: Reading {
                    boot: "boot".to_owned(),
                    continuous_ms: 60_000,
                    at: 60_000,
                },
                cleanup: false,
                detached: false,
            })),
            ..below(false)
        };
        let read = |payloads: Vec<Payload>| {
            let records = chain(payloads);
            [
                requester_in_force(&scheduled, &records),
                requester_in_force(&below(false), &records),
                requester_in_force(&below(true), &records),
                requester_in_force(&under_detached, &records),
            ]
        };
        let with = |decisions: Vec<Payload>| {
            let mut payloads = approved.clone();
            payloads.extend(decisions);
            read(payloads)
        };
        assert_eq!(with(Vec::new()), [true; 4]);
        // The flow approved again: the approval is its schedule's enablement.
        assert_eq!(with(vec![admission(FLOW, 2)]), [true; 4]);
        // And resumed against the new generation.
        assert_eq!(
            with(vec![admission(FLOW, 2), enablement(true, 2)]),
            [true; 4]
        );
        // Paused, with `stop`: every flow it requested stops.
        assert_eq!(
            with(vec![admission(FLOW, 2), enablement(false, 1)]),
            [false; 4]
        );
        // Its enablement revoked.
        let mut removed = revocation(RevocationSubject::ScheduleEnablement);
        removed.schedule_id = Some(SCHEDULE.to_owned());
        assert_eq!(with(vec![Payload::Revocation(removed)]), [false; 4]);
        // With no withdrawal since the boundaries, a schedule with no enablement record at the
        // head, as a schedule of the file has, is in force for all of them, and one whose
        // enablement there is turned off or names another command for none.
        let at_head = |enablement: Option<Payload>| {
            let mut payloads = approved[..3].to_vec();
            payloads.extend(enablement);
            read(payloads)
        };
        assert_eq!(at_head(None), [true; 4]);
        assert_eq!(at_head(Some(enablement(false, 1))), [false; 4]);
        let another = Payload::ScheduleEnablement(ScheduleEnablement {
            command_id: CHILD.to_owned(),
            enabled: true,
            generation: Some(1),
            running_flows: None,
            schedule_id: SCHEDULE.to_owned(),
        });
        assert_eq!(at_head(Some(another)), [false; 4]);
    }

    #[test]
    fn a_flow_reports_the_withdrawal_that_stopped_it_and_none_that_let_it_finish() {
        let revoke = |principal_id: &str, finish: bool| {
            let mut revocation = revocation(RevocationSubject::ClientEnrollment);
            revocation.principal_id = Some(principal_id.to_owned());
            revocation.running_flows = finish.then_some(RunningFlowsFinish::Finish);
            Payload::Revocation(revocation)
        };
        // Each record at a second of its own, so the one reported is told apart by its time.
        let timed = |withdrawals: Vec<Payload>| {
            let mut payloads = approved();
            payloads.extend(withdrawals);
            chain(payloads)
                .into_iter()
                .map(|record| ChainRecord {
                    recorded_at: to_time(record.seq as i64 * 1000),
                    ..record
                })
                .collect::<Vec<_>>()
        };
        let reported = |head: (i64, u64), records: &[ChainRecord], ended_at: Option<i64>| {
            let basis = FlowBasis {
                without_approval: Vec::new(),
                chain_head: Some(head),
                ..basis()
            };
            requester_withdrawn_at(&basis, records, ended_at)
        };
        let head = (1, 3);
        let at = |seq: i64| Some(to_time(seq * 1000));

        assert_eq!(reported(head, &timed(Vec::new()), None), None);
        assert_eq!(
            reported(head, &timed(vec![revoke(PRINCIPAL, true)]), None),
            None
        );
        assert_eq!(
            reported(head, &timed(vec![revoke(PRINCIPAL, false)]), None),
            at(4)
        );
        let finish_then_stop = timed(vec![revoke(PRINCIPAL, true), revoke(PRINCIPAL, false)]);
        assert_eq!(reported(head, &finish_then_stop, None), at(5));
        // Another principal's revocation withdraws nothing of this flow's.
        let other = "prn_01kd0000000000000000000002";
        assert_eq!(
            reported(head, &timed(vec![revoke(other, false)]), None),
            None
        );
        // A withdrawal recorded after the run ended, or as it ended, stopped nothing; one recorded
        // before it ended did.
        assert_eq!(reported(head, &finish_then_stop, Some(4_999)), None);
        assert_eq!(reported(head, &finish_then_stop, Some(5_000)), None);
        assert_eq!(reported(head, &finish_then_stop, Some(5_001)), at(5));
        // A record at or before the head the dispatch verified, or of another chain, isn't a
        // withdrawal since the flow's boundary.
        let stopped = timed(vec![revoke(PRINCIPAL, false)]);
        assert_eq!(reported((1, 4), &stopped, None), None);
        assert_eq!(reported((2, 3), &stopped, None), None);
    }

    /// The flow's approval and requester as [`approved`] records them, then `stops` one second
    /// apart from 4 s on, each record at the second of its sequence number.
    fn timed(stops: Vec<Payload>) -> Vec<ChainRecord> {
        let mut payloads = approved();
        payloads.extend(stops);
        chain(payloads)
            .into_iter()
            .map(|record| ChainRecord {
                recorded_at: to_time(record.seq as i64 * 1000),
                ..record
            })
            .collect()
    }

    fn stop(cause: FlowStopCause, at: i64, command_id: Option<&str>) -> Option<FlowStop> {
        Some(FlowStop {
            cause,
            at: to_time(at),
            command_id: command_id.map(str::to_owned),
        })
    }

    #[test]
    fn each_stop_the_rows_record_is_reported_at_its_own_instant() {
        let none = RecordedStops::default();
        assert_eq!(first_stop(&basis(), &timed(Vec::new()), None, &none), None);
        for (cause, recorded) in [
            (
                FlowStopCause::Cancellation,
                RecordedStops {
                    cancelled_at: Some(7_000),
                    ..none.clone()
                },
            ),
            (
                FlowStopCause::Deadline,
                RecordedStops {
                    deadline_stopped_at: Some(7_000),
                    ..none.clone()
                },
            ),
            (
                FlowStopCause::Interrupted,
                RecordedStops {
                    interrupted_at: Some(7_000),
                    ..none.clone()
                },
            ),
            (
                FlowStopCause::Lockdown,
                RecordedStops {
                    lockdown_stopped_at: Some(7_000),
                    ..none.clone()
                },
            ),
        ] {
            assert_eq!(
                first_stop(&basis(), &timed(Vec::new()), Some(9_000), &recorded),
                stop(cause, 7_000, None),
                "{cause:?}"
            );
        }
    }

    #[test]
    fn each_chain_stop_names_the_command_whose_approval_changed() {
        let revoked = |command_id: &str, generation: Option<u64>| {
            let mut revocation = revocation(RevocationSubject::Admission);
            revocation.command_id = Some(command_id.to_owned());
            revocation.generation = generation;
            Payload::Revocation(revocation)
        };
        let disabled = |command_id: &str, disabled: bool| {
            Payload::CommandDisable(CommandDisable {
                command_id: command_id.to_owned(),
                disabled,
            })
        };
        let withdrawn = |finish: bool| {
            let mut revocation = revocation(RevocationSubject::ClientEnrollment);
            revocation.principal_id = Some(PRINCIPAL.to_owned());
            revocation.running_flows = finish.then_some(RunningFlowsFinish::Finish);
            Payload::Revocation(revocation)
        };
        const OTHER: &str = "9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b";
        let none = RecordedStops::default();
        for (record, expected) in [
            (
                admission(FLOW, 2),
                stop(FlowStopCause::NewGeneration, 4_000, Some(FLOW)),
            ),
            (
                admission(CHILD, 2),
                stop(FlowStopCause::NewGeneration, 4_000, Some(CHILD)),
            ),
            (
                revoked(CHILD, Some(1)),
                stop(FlowStopCause::Revocation, 4_000, Some(CHILD)),
            ),
            (
                revoked(FLOW, None),
                stop(FlowStopCause::Revocation, 4_000, Some(FLOW)),
            ),
            (
                disabled(CHILD, true),
                stop(FlowStopCause::Disable, 4_000, Some(CHILD)),
            ),
            (
                withdrawn(false),
                stop(FlowStopCause::RequesterWithdrawn, 4_000, None),
            ),
            // None of these changes what the flow rests on.
            (revoked(CHILD, Some(2)), None),
            (admission(OTHER, 1), None),
            (disabled(OTHER, true), None),
            (disabled(CHILD, false), None),
            (withdrawn(true), None),
        ] {
            assert_eq!(
                first_stop(&basis(), &timed(vec![record.clone()]), None, &none),
                expected,
                "{record:?}"
            );
        }
    }

    #[test]
    fn the_first_stop_is_the_earliest_and_the_higher_cause_at_the_same_instant() {
        let disable = Payload::CommandDisable(CommandDisable {
            command_id: CHILD.to_owned(),
            disabled: true,
        });
        // The disable is recorded at 5 s, after a new generation of the flow at 4 s: the chain's
        // first stop is the one reported.
        let records = timed(vec![admission(FLOW, 2), disable]);
        let cancelled = |at: i64| RecordedStops {
            cancelled_at: Some(at),
            ..RecordedStops::default()
        };
        assert_eq!(
            first_stop(&basis(), &records, None, &cancelled(6_000)),
            stop(FlowStopCause::NewGeneration, 4_000, Some(FLOW))
        );
        assert_eq!(
            first_stop(&basis(), &records, None, &cancelled(3_000)),
            stop(FlowStopCause::Cancellation, 3_000, None)
        );
        assert_eq!(
            first_stop(&basis(), &records, None, &cancelled(4_000)),
            stop(FlowStopCause::Cancellation, 4_000, None)
        );
        let together = RecordedStops {
            deadline_stopped_at: Some(2_000),
            lockdown_stopped_at: Some(2_000),
            interrupted_at: Some(2_000),
            ..RecordedStops::default()
        };
        assert_eq!(
            first_stop(&basis(), &records, None, &together),
            stop(FlowStopCause::Deadline, 2_000, None)
        );
    }

    #[test]
    fn a_chain_record_stops_the_flow_only_after_its_boundary_and_before_its_end() {
        let records = timed(vec![admission(CHILD, 2)]);
        let none = RecordedStops::default();
        // Recorded at the run's last millisecond, or after it: it stopped nothing.
        assert_eq!(first_stop(&basis(), &records, Some(4_000), &none), None);
        assert_eq!(
            first_stop(&basis(), &records, Some(4_001), &none),
            stop(FlowStopCause::NewGeneration, 4_000, Some(CHILD))
        );
        // At or before the head the flow's dispatch verified, or in another chain.
        for chain_head in [Some((1, 4)), Some((2, 3)), None] {
            let basis = FlowBasis {
                chain_head,
                ..basis()
            };
            assert_eq!(
                first_stop(&basis, &records, None, &none),
                None,
                "{chain_head:?}"
            );
        }
    }

    /// The flow's run, running past its boundary with nothing recorded that stops it, and the
    /// reading of its clock: its deadline a minute on.
    fn running() -> (RunRow, FlowRunRow, FlowClock) {
        let run = RunRow {
            run_id: "run_01kd0000000000000000000001".to_owned(),
            command_id: FLOW.to_owned(),
            root_id: "root".to_owned(),
            path: "flow.md".to_owned(),
            name: "flow".to_owned(),
            title: None,
            requested_by: "principal".to_owned(),
            principal_id: Some(PRINCIPAL.to_owned()),
            schedule_id: None,
            verification_id: None,
            request_id: None,
            state: "running".to_owned(),
            requested_at: 0,
            started_at: Some(0),
            ended_at: None,
            full_file_revision: "f".to_owned(),
            executable_digest: "e".to_owned(),
            schema_digest: "s".to_owned(),
            inputs_json: "{}".to_owned(),
            exit_code: None,
            signal: None,
            spawn_error: None,
            duration_ms: None,
            stdout: None,
            stderr: None,
            result_file: None,
            result_status: None,
            rejection_json: None,
            cancel_requested_at: None,
            cancel_principal_id: None,
            cancel_before_dispatch: None,
            last_output_seq: 0,
            bash_version: None,
            payloads_expired_at: None,
            state_started_empty: None,
            verification_case: None,
            verification_repetition: None,
            verification_principal_id: None,
            verification_proposal: false,
            accepted_exit_codes: None,
            flow: true,
            outputs_accepted: None,
        };
        let flow = FlowRunRow {
            run_id: run.run_id.clone(),
            deadline: overcoil_store::flows::Reading {
                boot: "boot".to_owned(),
                continuous_ms: 60_000,
                at: 60_000,
            },
            deadline_stopped_at: None,
            lockdown_stopped_at: None,
            continued_past_failure: None,
        };
        let clock = FlowClock {
            boot: "boot".to_owned(),
            continuous_ms: 1_000,
            wall_ms: 1_000,
        };
        (run, flow, clock)
    }

    fn gate(basis: &FlowBasis, flow: &FlowRunRow, records: &[ChainRecord]) -> Option<StoppedBy> {
        let (run, _, clock) = running();
        stopped(
            basis,
            &run,
            Some(flow),
            records,
            Integrity::Verified,
            &clock,
        )
    }

    /// A clean-up step still runs after a cancellation or a withdrawn requester, and after no
    /// other stop.
    #[test]
    fn only_a_cancellation_or_a_withdrawn_requester_leaves_the_clean_up_steps_to_run() {
        let (run, flow, clock) = running();
        let cleanup = |run: &RunRow, flow: &FlowRunRow, payloads: Vec<Payload>| {
            let mut all = approved();
            all.extend(payloads);
            stopped_for_cleanup(
                &basis(),
                run,
                Some(flow),
                &chain(all),
                Integrity::Verified,
                &clock,
            )
        };
        let cancelled = RunRow {
            cancel_requested_at: Some(500),
            ..run.clone()
        };
        assert_eq!(
            gate(&basis(), &flow, &chain(approved())),
            None,
            "nothing stopped it"
        );
        assert_eq!(cleanup(&cancelled, &flow, Vec::new()), None);
        let mut revoked = revocation(RevocationSubject::ClientEnrollment);
        revoked.principal_id = Some(PRINCIPAL.to_owned());
        let withdrawn = vec![Payload::Revocation(revoked)];
        let mut stopped_by_withdrawal = approved();
        stopped_by_withdrawal.extend(withdrawn.clone());
        assert_eq!(
            gate(&basis(), &flow, &chain(stopped_by_withdrawal)),
            Some(StoppedBy::FlowStopped)
        );
        assert_eq!(cleanup(&cancelled, &flow, withdrawn), None);
        // A new generation of a child the flow pins, the deadline and a recorded lockdown each
        // keep the clean-up steps from running.
        assert_eq!(
            cleanup(&cancelled, &flow, vec![admission(CHILD, 2)]),
            Some(StoppedBy::FlowStopped)
        );
        let past = FlowRunRow {
            deadline_stopped_at: Some(900),
            ..flow.clone()
        };
        assert_eq!(
            cleanup(&run, &past, Vec::new()),
            Some(StoppedBy::FlowDeadline)
        );
        let locked = FlowRunRow {
            lockdown_stopped_at: Some(500),
            ..flow
        };
        assert_eq!(
            cleanup(&run, &locked, Vec::new()),
            Some(StoppedBy::FlowStopped)
        );
    }

    #[test]
    fn no_approval_given_after_a_lockdown_lets_the_flow_go_on() {
        let (_, flow, _) = running();
        assert_eq!(gate(&basis(), &flow, &chain(approved())), None);
        // The lockdown the coordinator recorded on the flow's run outlives it.
        let locked = FlowRunRow {
            lockdown_stopped_at: Some(500),
            ..flow.clone()
        };
        assert_eq!(
            gate(&basis(), &locked, &chain(approved())),
            Some(StoppedBy::FlowStopped)
        );
        // A recovery replaced the chain the flow's boundary verified, and the person approved
        // the flow and its child again in the new one, each at generation 1 as before: the flow
        // stays stopped, with no lockdown recorded on its run.
        let recovered: Vec<ChainRecord> = chain(approved())
            .into_iter()
            .map(|record| ChainRecord {
                chain_id: 2,
                ..record
            })
            .collect();
        assert_eq!(
            gate(&basis(), &flow, &recovered),
            Some(StoppedBy::FlowStopped)
        );
        let unknown = FlowBasis {
            without_approval: Vec::new(),
            chain_head: None,
            ..basis()
        };
        assert_eq!(
            gate(&unknown, &flow, &chain(approved())),
            Some(StoppedBy::FlowStopped)
        );
    }

    #[test]
    fn a_stop_the_chain_recorded_holds_whatever_decision_follows_it() {
        use overcoil_store::policy::ScheduleEnablement;

        let (_, flow, _) = running();
        let disabled = |disabled: bool| {
            Payload::CommandDisable(CommandDisable {
                command_id: CHILD.to_owned(),
                disabled,
            })
        };
        // The child turned off and on again: nothing is disabled now, and the flow is stopped
        // as `run.status` reports it.
        let records = timed(vec![disabled(true), disabled(false)]);
        assert!(!approval_changed(&basis(), &records));
        assert_eq!(
            gate(&basis(), &flow, &records),
            Some(StoppedBy::FlowStopped)
        );
        assert_eq!(
            first_stop(&basis(), &records, None, &RecordedStops::default()),
            stop(FlowStopCause::Disable, 4_000, Some(CHILD))
        );

        const SCHEDULE: &str = "sch_01kd0000000000000000000001";
        let enablement = |enabled: bool, finish: bool| {
            Payload::ScheduleEnablement(ScheduleEnablement {
                command_id: FLOW.to_owned(),
                enabled,
                generation: Some(1),
                running_flows: finish.then_some(RunningFlowsFinish::Finish),
                schedule_id: SCHEDULE.to_owned(),
            })
        };
        // The flow's boundary verified the chain up to its schedule's enablement.
        let scheduled = FlowBasis {
            without_approval: Vec::new(),
            chain_head: Some((1, 4)),
            requester: Requester::Schedule(SCHEDULE.to_owned()),
            ..basis()
        };
        let with = |decisions: Vec<Payload>| {
            let mut payloads = approved();
            payloads.push(enablement(true, false));
            payloads.extend(decisions);
            gate(&scheduled, &flow, &chain(payloads))
        };
        assert_eq!(with(Vec::new()), None);
        assert_eq!(
            with(vec![enablement(false, false), enablement(true, false)]),
            Some(StoppedBy::FlowStopped)
        );
        assert_eq!(
            with(vec![enablement(false, true), enablement(true, false)]),
            None
        );
    }

    #[test]
    fn two_chain_stops_at_one_instant_report_the_higher_cause() {
        let mut withdrawn = revocation(RevocationSubject::ClientEnrollment);
        withdrawn.principal_id = Some(PRINCIPAL.to_owned());
        // A new generation of the flow, then the requester's withdrawal, in one millisecond.
        let records: Vec<ChainRecord> =
            timed(vec![admission(FLOW, 2), Payload::Revocation(withdrawn)])
                .into_iter()
                .map(|record| ChainRecord {
                    recorded_at: to_time(record.seq.min(4) as i64 * 1000),
                    ..record
                })
                .collect();
        assert_eq!(
            first_stop(&basis(), &records, None, &RecordedStops::default()),
            stop(FlowStopCause::RequesterWithdrawn, 4_000, None)
        );
    }

    /// A sub-flow, the parent's pinned child `CHILD`, under the flow [`basis`] pins with a
    /// second child only the parent pins, both boundaries at the head [`approved`] and that
    /// child's admission make.
    fn sub_flow(cleanup: bool, deadline_ms: i64) -> (FlowBasis, FlowBasis, Vec<Payload>) {
        under_parent(cleanup, false, deadline_ms)
    }

    /// [`sub_flow`], or with `detached` the flow the parent's step handed off.
    fn under_parent(
        cleanup: bool,
        detached: bool,
        deadline_ms: i64,
    ) -> (FlowBasis, FlowBasis, Vec<Payload>) {
        const ONLY_PARENT: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e";
        let mut parent = basis();
        parent.pins.push(ChildPin {
            command_id: ONLY_PARENT.to_owned(),
            executable_digest: "e".to_owned(),
            generation: 1,
        });
        parent.chain_head = Some((1, 4));
        let sub = FlowBasis {
            command_id: CHILD.to_owned(),
            generation: Some(1),
            pins: Vec::new(),
            without_approval: Vec::new(),
            chain_head: Some((1, 4)),
            requester: Requester::Parent(Box::new(ParentCaller {
                run_id: "run_parent".to_owned(),
                basis: parent.clone(),
                deadline: Reading {
                    boot: "boot".to_owned(),
                    continuous_ms: deadline_ms,
                    at: deadline_ms,
                },
                cleanup,
                detached,
            })),
        };
        let mut payloads = approved();
        payloads.push(admission(ONLY_PARENT, 1));
        (parent, sub, payloads)
    }

    /// `spec/protocol/operations.md`, a flow's first stop: a sub-flow's withdrawn requester is
    /// its parent's and its own stop, unless the parent's step that names it is a clean-up step;
    /// any other stop of its parent, at any depth, stops it through the flow-run caller and only
    /// its parent reports it; and its parent's deadline, due on the flow's clock, stops it.
    #[test]
    fn a_sub_flow_reads_its_parents_stops_through_the_flow_run_caller() {
        let (_, flow, _) = running();
        let (parent, sub, approved) = sub_flow(false, 60_000);
        assert_eq!(gate(&sub, &flow, &chain(approved.clone())), None);
        assert_eq!(
            sub.requester.origin(),
            &Requester::Principal(PRINCIPAL.to_owned())
        );

        // A new generation of a child only the parent pins.
        let mut changed = approved.clone();
        changed.push(admission("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e", 2));
        let records = chain(changed);
        assert_eq!(gate(&sub, &flow, &records), Some(StoppedBy::FlowStopped));
        assert_eq!(gate(&parent, &flow, &records), Some(StoppedBy::FlowStopped));
        assert_eq!(
            first_stop(&sub, &records, None, &RecordedStops::default()),
            None
        );
        assert_eq!(
            first_stop(&parent, &records, None, &RecordedStops::default()).map(|stop| stop.cause),
            Some(FlowStopCause::NewGeneration)
        );
        // A clean-up step of the sub-flow is stopped by it too.
        let (run, _, clock) = running();
        assert_eq!(
            stopped_for_cleanup(
                &sub,
                &run,
                Some(&flow),
                &records,
                Integrity::Verified,
                &clock
            ),
            Some(StoppedBy::FlowStopped)
        );
        // And so is a sub-flow below it.
        let deeper = FlowBasis {
            command_id: FLOW.to_owned(),
            requester: Requester::Parent(Box::new(ParentCaller {
                run_id: "run_sub".to_owned(),
                basis: sub.clone(),
                deadline: Reading {
                    boot: "boot".to_owned(),
                    continuous_ms: 60_000,
                    at: 60_000,
                },
                cleanup: false,
                detached: false,
            })),
            ..basis()
        };
        assert_eq!(gate(&deeper, &flow, &records), Some(StoppedBy::FlowStopped));

        // The origin's withdrawal.
        let mut withdrawn = revocation(RevocationSubject::ClientEnrollment);
        withdrawn.principal_id = Some(PRINCIPAL.to_owned());
        let mut revoked = approved.clone();
        revoked.push(Payload::Revocation(withdrawn));
        let records = chain(revoked);
        assert_eq!(gate(&sub, &flow, &records), Some(StoppedBy::FlowStopped));
        assert_eq!(
            first_stop(&sub, &records, None, &RecordedStops::default()).map(|stop| stop.cause),
            Some(FlowStopCause::RequesterWithdrawn)
        );
        let (_, cleanup_sub, _) = sub_flow(true, 60_000);
        assert_eq!(gate(&cleanup_sub, &flow, &records), None);
        assert!(requester_in_force(&cleanup_sub, &records));

        // The parent's deadline, due before the sub-flow's own, names the parent to commit it;
        // a sub-flow below names the nearest flow whose deadline is due.
        let (_, due, _) = sub_flow(false, 500);
        assert_eq!(
            gate(&due, &flow, &chain(approved)),
            Some(StoppedBy::FlowDeadline)
        );
        let (_, _, clock) = running();
        assert_eq!(due_ancestor(&due, &clock), Some("run_parent"));
        assert_eq!(due_ancestor(&sub, &clock), None);
        let below_due = FlowBasis {
            requester: Requester::Parent(Box::new(ParentCaller {
                run_id: "run_sub".to_owned(),
                basis: due,
                deadline: Reading {
                    boot: "boot".to_owned(),
                    continuous_ms: 60_000,
                    at: 60_000,
                },
                cleanup: false,
                detached: false,
            })),
            ..basis()
        };
        assert_eq!(due_ancestor(&below_due, &clock), Some("run_parent"));
    }

    /// `spec/policy/flows.md`, the flow-run caller: a detached flow takes its requester from its
    /// parent, so the origin's withdrawal stops it and is its own first stop, one recorded before
    /// its own boundary included, and a withdrawal that let the parent finish lets it go on; no
    /// other stop of its parent reaches it, neither a new generation of a child only the parent
    /// pins nor the parent's deadline, and a sub-flow below it reads no deadline above it.
    #[test]
    fn a_detached_flow_reads_only_its_parents_requester() {
        let (_, flow, _) = running();
        let (_, detached, approved) = under_parent(false, true, 500);
        assert_eq!(gate(&detached, &flow, &chain(approved.clone())), None);
        assert_eq!(
            detached.requester.origin(),
            &Requester::Principal(PRINCIPAL.to_owned())
        );
        assert!(detached.requester.attached_parent().is_none());
        let (_, _, clock) = running();
        assert_eq!(due_ancestor(&detached, &clock), None);
        let below = FlowBasis {
            requester: Requester::Parent(Box::new(ParentCaller {
                run_id: "run_detached".to_owned(),
                basis: detached.clone(),
                deadline: Reading {
                    boot: "boot".to_owned(),
                    continuous_ms: 60_000,
                    at: 60_000,
                },
                cleanup: false,
                detached: false,
            })),
            ..basis()
        };
        assert_eq!(due_ancestor(&below, &clock), None);
        assert_eq!(gate(&below, &flow, &chain(approved.clone())), None);

        let mut changed = approved.clone();
        changed.push(admission("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e", 2));
        assert_eq!(gate(&detached, &flow, &chain(changed)), None);

        let withdraw = |finish: bool| {
            let mut withdrawn = revocation(RevocationSubject::ClientEnrollment);
            withdrawn.principal_id = Some(PRINCIPAL.to_owned());
            withdrawn.running_flows = finish.then_some(RunningFlowsFinish::Finish);
            let mut payloads = approved.clone();
            payloads.push(Payload::Revocation(withdrawn));
            chain(payloads)
        };
        let records = withdraw(false);
        assert_eq!(
            gate(&detached, &flow, &records),
            Some(StoppedBy::FlowStopped)
        );
        assert_eq!(gate(&below, &flow, &records), Some(StoppedBy::FlowStopped));
        assert_eq!(
            first_stop(&detached, &records, None, &RecordedStops::default()).map(|stop| stop.cause),
            Some(FlowStopCause::RequesterWithdrawn)
        );
        assert_eq!(gate(&detached, &flow, &withdraw(true)), None);

        // Its parent's requester withdrawn before it passed its boundary, as when it waited in
        // `queued` or for the person: the withdrawal stops it, and it reports that withdrawal,
        // read from the records since its parent's head; a `finish` since its own head decides
        // again and lets it go on.
        let revoke = |finish: bool| {
            let mut withdrawn = revocation(RevocationSubject::ClientEnrollment);
            withdrawn.principal_id = Some(PRINCIPAL.to_owned());
            withdrawn.running_flows = finish.then_some(RunningFlowsFinish::Finish);
            Payload::Revocation(withdrawn)
        };
        let timed = |payloads: Vec<Payload>| -> Vec<ChainRecord> {
            chain(payloads)
                .into_iter()
                .map(|record| ChainRecord {
                    recorded_at: to_time(record.seq as i64 * 1000),
                    ..record
                })
                .collect()
        };
        let late = FlowBasis {
            without_approval: Vec::new(),
            chain_head: Some((1, 5)),
            ..detached.clone()
        };
        assert_eq!(earliest_head(&late), Some((1, 4)));
        let mut before = approved.clone();
        before.push(revoke(false));
        let stopped_before = timed(before.clone());
        assert_eq!(
            gate(&late, &flow, &stopped_before),
            Some(StoppedBy::FlowStopped)
        );
        assert_eq!(
            requester_withdrawn_at(&late, &stopped_before, None),
            Some(to_time(5_000))
        );
        assert_eq!(
            first_stop(&late, &stopped_before, None, &RecordedStops::default()),
            stop(FlowStopCause::RequesterWithdrawn, 5_000, None)
        );
        assert_eq!(
            requester_withdrawn_at(&late, &stopped_before, Some(5_000)),
            None
        );
        before.push(revoke(true));
        let finished_since = timed(before);
        assert_eq!(gate(&late, &flow, &finished_since), None);
        assert_eq!(requester_withdrawn_at(&late, &finished_since, None), None);
        assert_eq!(
            first_stop(&late, &finished_since, None, &RecordedStops::default()),
            None
        );
        // A sub-flow a clean-up step names reads no withdrawal, so nothing before its own head.
        let (_, cleanup_sub, _) = sub_flow(true, 60_000);
        let cleanup_late = FlowBasis {
            without_approval: Vec::new(),
            chain_head: Some((1, 5)),
            ..cleanup_sub
        };
        assert_eq!(earliest_head(&cleanup_late), Some((1, 5)));
        assert_eq!(
            requester_withdrawn_at(&cleanup_late, &stopped_before, None),
            None
        );
    }
}
