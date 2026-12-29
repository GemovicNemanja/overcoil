//! The flow coordinator (`ARCHITECTURE.md` §3.10, §4.9 and §5.5; decisions 0013, 0017 and 0018): it
//! takes a flow's run through its boundary, which captures the flow and every child it pins,
//! and then requests each step's run itself, as the flow-run caller no socket can present, so
//! every step run passes every gate at its own boundary and executes the source the flow's
//! boundary captured.
//!
//! **Decided from rows.** Each evaluation reads the flow's run, its row past the boundary, the
//! source it captured, its instances and step runs, the chain and one reading of the flow's
//! clock, and makes one move through one of the store's flow transactions; then it reads again.
//! Nothing it decides lives only in memory, so a restart that the recover transaction settled
//! resumes where the rows say (`spec/storage/transactions.md`, flows). The flow's own inputs are
//! the one exception the contract makes: a sensitive one is held only in memory, and a restart
//! loses it (`spec/format/flows.md`, when an input isn't available). A reading makes the same
//! reads of the store however many step runs the flow made, and the plan it reads from the
//! captured source is parsed again only from bytes no earlier reading found ([`parsed`]), which
//! keeps nothing the rows don't hold.
//!
//! **What it runs.** A flow's command steps, each of a version 1 command or a version 2 work
//! command whose step grant covers the inputs it binds from literals, the flow's own inputs,
//! earlier steps' outputs, collected outputs and deliverables, its fan-out's item, and its
//! scope's readiness values and leases; and its `flow` steps, each a sub-flow that runs as a
//! flow's run of its own under the flow's run ([`sub_flows`]), to the depth composition admits. A
//! step's turn comes once the steps it follows by `needs` or by default settled, and a clean-up
//! step's once every other step of its list did too ([`control`]); its `when` decides whether it
//! runs; a failure under `on_failure: stop` keeps the rest of its list but its clean-up steps
//! from starting, and a cancellation or a withdrawn requester keeps nothing but its clean-up
//! steps from starting; a fan-out runs one step run per item of a list no longer than its
//! `max_items`; a poll runs its child again until its `until` holds, and a retry after a run
//! ended in a state it lists, each parked between its attempts with nothing in flight
//! ([`attempts`]); a detached step hands its child off as a run of its own, a sub-flow as a flow
//! of its own, deduplicated by its key and within its caps, or makes an offer over a cap
//! ([`detach`]). Each item of a scope, its
//! one item when it doesn't fan out and one per element of its list when it does, takes its
//! leases, starts its services and runs its inner steps once they reported ready, binding the
//! item's readiness values, leases and element, and stops its services once its inner steps
//! settled ([`services`]). `result` names the step whose report the flow takes, `outputs` what
//! the flow reports of its steps' outputs, and `keep` the steps whose deliverables outlive it. A
//! flow that uses any other member is refused at its valid-definition gate ([`plan`]). A flow
//! case's run, which a verification requests, plays its steps against the case's stubs instead
//! of requesting their runs ([`play`]).
//!
//! **What waits for the person.** In a flow started by hand, a flow's own run and a step run no
//! grant or scope covers wait in `awaiting_confirmation` for the person's answer in the app, as
//! any run does (`spec/policy/flows.md`, gates); the flow holds no slot meanwhile. A step run of
//! an unattended flow run raises none and is refused with `confirmation_expired`.
//!
//! **Person steps** (`spec/policy/flows.md`, person steps; [`person`]). Once its condition holds
//! and its inputs bind, a step with `person: offer` makes its offer and settles at once (decision
//! 0018); one with `person: wait` parks on the person, with no run, until the person opens it in
//! the app, skips it, or the instant `wait_seconds` after it parked passes on the flow's clock;
//! one with `person: skip` runs as any step in a flow started by hand and settles skipped in an
//! unattended flow run. What a flow leaves for the person posts one attention item per origin
//! flow run ([`attention`]).
//!
//! **What holds no slot.** A flow's own run takes no place in the running limit, and neither
//! does a service's run, which never waits for one; every other step run takes one while it is
//! past its boundary. The coordinator claims a pending instance only while fewer than the flow's
//! `max_parallel` step runs are live, each fan-out item counted and services left out, and for
//! an item while fewer than its fan-out's `max_parallel` are. A step run waits in `queued` behind
//! a run of its command outside its flow instead of failing with `already_running`, though not
//! one inside another run of a flow the person allows several runs ([`runs_waited_for`]), and behind
//! any other run sharing one of its `exclusive` names, of its own command too ([`exclusive`];
//! `spec/policy/flows.md`, conflicts and `exclusive`).

pub(crate) mod attempts;
pub(crate) mod attention;
pub(crate) mod boundary;
pub(crate) mod cleanup;
pub(crate) mod compose;
mod control;
pub(crate) mod detach;
pub(crate) mod exclusive;
pub(crate) mod graph;
pub(crate) mod inputs;
pub(crate) mod parsed;
pub(crate) mod person;
pub(crate) mod plan;
pub(crate) mod play;
pub(crate) mod preview;
pub(crate) mod request;
pub(crate) mod services;
pub(crate) mod steps;
pub(crate) mod stops;
mod sub_flows;

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use serde_json::{Value, json};
use tokio::sync::watch;

use overcoil_catalogue::{Catalogue, Composition, Entry, MAX_FLOW_DEPTH};
use overcoil_engine::bind::{Bound, BoundVersion2};
use overcoil_engine::deliverable::{self, Resolution};
use overcoil_engine::example::ChildOutputs;
use overcoil_engine::flow_result::Stop;
use overcoil_engine::paths;
use overcoil_engine::scratch;
use overcoil_format::v2::{self, Kind, Person};
use overcoil_format::{Document, parse_document};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_store::artifacts::MarkedArtifact;
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::{ChainRecord, Integrity, StoreError};
use overcoil_store::flows::{
    Begin, Beside, Capture, ClaimOutcome, ComposedFlow, DeadlineOutcome, EndingFlow,
    FlowCancelOutcome, FlowClock, FlowDispatch, FlowDispatchDecision, FlowDispatchFacts, FlowEnd,
    FlowRecovery, FlowRunRow, FlowSettleOutcome, HandOff, HandOffOutcome, Instance, InstanceRow,
    Lane, LeaseRow, LockdownOutcome, NewInstance, NewOffer, NewStepRun, ParkedOn, Reading,
    RefusalReason, Settlement, SkipReason, StepClaim, StepDispatchDecision, StepDispatchFacts,
    StepNext, StepRunRow, StoppedBy, never,
};
use overcoil_store::invocation::{ConfirmationPolicy, ConfirmationState, EligibilityBasis};
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, Policy, StepGrant, Target};
use overcoil_store::runs::{
    self, Dispatch, DispatchOutcome, NewConfirmation, RequestDecision, RequestFacts, RunRow,
};

use crate::chain::ChainView;
use crate::error;
use crate::executor::{self, Places};
use crate::gates::{self, Facts, Prepared, StepFacts};
use crate::server::Shared;
use boundary::{FlowFacts, FlowPrepared};
use inputs::{ChildParams, FlowInputs, Products, StepInputs};
use plan::{Plan, PlanKind, PlanStep};
use stops::{FlowBasis, ParentCaller, Requester};

/// The most moves one evaluation of a flow makes before it lets the executor's loop go on: as
/// many as the largest flow block the format accepts needs, each of its 64 steps beginning and
/// each of its up to 1,000 items being claimed, dispatched and settled, so only a defect that
/// keeps moving reaches it, and the executor goes on.
const MOVES_PER_EVALUATION: usize = 64 * (1 + 1_000 * 3);

/// The inputs each flow's request bound, held from the request for the flow's life, which no
/// restart keeps: a sensitive one is never stored (`spec/storage/layout.md`, never persisted).
pub(crate) type HeldInputs = std::sync::Mutex<HashMap<String, BoundVersion2>>;

/// The flow's catalogue entry: the present file that claims the ID with a flow block, an
/// identity conflict's included, which the flow's own gates refuse.
pub(crate) fn flow_entry<'a>(catalogue: &'a Catalogue, flow_id: &str) -> Option<&'a Entry> {
    catalogue
        .by_id(flow_id)
        .into_iter()
        .find(|entry| entry.is_present() && entry.flow().is_some())
}

pub(super) fn rejection(error: &ProtocolError, run_id: &str) -> String {
    let mut error = error.clone();
    error
        .details
        .insert("run_id".to_owned(), Value::String(run_id.to_owned()));
    serde_json::to_string(&error).unwrap_or_default()
}

/// The refusal of a step run of an unattended flow run that no grant or scope covers, which
/// raises no confirmation, as a scheduled run doesn't (`spec/policy/flows.md`, at each step's
/// boundary).
pub(super) fn no_confirmation() -> Box<ProtocolError> {
    error::simple(
        "confirmation_expired",
        "No grant or scope covers this step of an unattended flow, which asks nobody.",
    )
}

/// Whether a flow's run is unattended: a schedule requested it, or the flow at the top of its
/// chain of sub-flows, so nobody is asked about it (`spec/policy/flows.md`, terms).
pub(super) fn unattended(basis: &FlowBasis) -> bool {
    matches!(basis.requester.origin(), Requester::Schedule(_))
}

/// Where a step run's invocation gate leaves it when it is claimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtClaim {
    /// A grant or scope covers it: it queues for its boundary.
    Queue,
    /// Nothing covers it in a flow started by hand: it waits for the person's confirmation.
    Ask,
    /// Nothing covers it in an unattended flow run, which asks nobody: it is refused.
    Refuse,
}

/// Where a claimed step run goes from whether a grant or scope covers it and whether its flow's
/// run is unattended (`spec/storage/transactions.md`, step.claim).
fn at_claim(covered: bool, unattended: bool) -> AtClaim {
    match (covered, unattended) {
        (true, _) => AtClaim::Queue,
        (false, false) => AtClaim::Ask,
        (false, true) => AtClaim::Refuse,
    }
}

/// The confirmation a flow's run or a step run raises when nothing covers it: it binds the
/// preparation's fingerprint under its policy and target, for `lifetime` milliseconds, the
/// settings file's `confirmations.lifetime_seconds` in force for the run
/// (`crate::presence_settings::lifetime_for`).
pub(crate) fn raise(
    confirmation_id: String,
    fingerprint: &str,
    policy: Policy,
    target: Option<&Target>,
    now: i64,
    lifetime: i64,
) -> NewConfirmation {
    NewConfirmation {
        confirmation_id,
        fingerprint: fingerprint.to_owned(),
        policy: if policy == Policy::ConfirmTarget {
            ConfirmationPolicy::ConfirmTarget
        } else {
            ConfirmationPolicy::Confirm
        },
        target_json: serde_json::to_string(&target).unwrap_or_else(|_| "null".to_owned()),
        created_at: now,
        expires_at: now.saturating_add(lifetime),
    }
}

/// Of the runs of `child` ahead of a step run outside its flow run, `active_runs`, those the step
/// run waits for (`spec/policy/flows.md`, conflicts and `exclusive`): none while the person
/// allows the child several runs, and otherwise all but those inside another run of a flow the
/// step run sits inside too, `beside`, while the person allows that flow several runs.
pub(super) fn runs_waited_for<'a>(
    records: &[ChainRecord],
    child: &str,
    active_runs: &'a [String],
    beside: &Beside,
) -> Vec<&'a String> {
    let chain = ChainView::new(records);
    if active_runs.is_empty() || chain.parallel_runs(child) {
        return Vec::new();
    }
    active_runs
        .iter()
        .filter(|run| {
            !beside
                .get(*run)
                .is_some_and(|flows| flows.iter().any(|flow| chain.parallel_runs(flow)))
        })
        .collect()
}

/// The checks a flow's own run passes after its gates: no other run of the flow is ahead of it,
/// unless the person allows parallel runs, and, when it is requested, the queue holding `queued`
/// other runs has room. Its boundary passes none, since the queue already accepted the run.
pub(super) fn flow_checks(
    shared: &Shared,
    records: &[ChainRecord],
    active_runs: &[String],
    queued: Option<u64>,
    flow_id: &str,
) -> Result<(), Box<ProtocolError>> {
    if let Some(active) = active_runs
        .first()
        .filter(|_| !ChainView::new(records).parallel_runs(flow_id))
    {
        return Err(error::error(
            "already_running",
            "The flow already has an active run.",
            None,
            json!({"active_run_id": active}),
        ));
    }
    queued.map_or(Ok(()), |queued| {
        gates::queue_room(queued, shared.limits.queued())
    })
}

/// Whether a queued run is a flow's run this runtime requested: its inputs are held.
pub(crate) fn is_requested_flow(shared: &Shared, run_id: &str) -> bool {
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(run_id)
}

/// The `flow.dispatch` transaction for a queued flow's run: every gate again from the facts it
/// reads, then the capture of the flow and of every child it pins, its dispatch record and its
/// deadline in one commit. Once that commit returns, the flow's scratch folder is created.
pub(crate) async fn dispatch_flow(
    shared: &Arc<Shared>,
    run_id: &str,
) -> Result<DispatchOutcome, String> {
    let Some(bound) = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .cloned()
    else {
        return Ok(DispatchOutcome::NotQueued);
    };
    let decide_with = Arc::clone(shared);
    let id = run_id.to_owned();
    let clock = shared.clock.flow_clock();
    let outcome = shared
        .with_store(move |store| {
            let outcome = store.dispatch_flow(
                &id,
                &clock,
                |facts| decide_flow(&decide_with, facts, &bound, clock.wall_ms),
                &mut never,
            );
            if matches!(
                outcome,
                Ok(DispatchOutcome::Refused
                    | DispatchOutcome::Cancelled
                    | DispatchOutcome::Blocked)
            ) {
                executor::notify_ended(&decide_with, store, &id);
            }
            outcome.map_err(|e| e.to_string())
        })
        .await??;
    match outcome {
        DispatchOutcome::Dispatched => {
            // The flow's deadline is a new wake: the scheduler's waiter waits for it again.
            shared.waiter.nudge();
            if let Some(folder) = scratch::folder(&shared.paths.support, run_id)
                && let Err(error) = scratch::create(&folder)
            {
                eprintln!(
                    "overcoil-runtime: creating the scratch folder of flow {run_id} failed: {error}"
                );
            }
        }
        DispatchOutcome::Waiting | DispatchOutcome::NotQueued => {}
        _ => {
            shared
                .flow_inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(run_id);
        }
    }
    Ok(outcome)
}

/// The wall-clock instant at which something of a flow is next due on the flow's clock: a
/// deadline, a park's end or an offer's end (decision 0017, point 5). The scheduler's waiter
/// waits for the earlier of it and the next due occurrence; the evaluation it wakes reads the
/// clock and decides what is due.
pub(crate) async fn next_wake(shared: &Arc<Shared>) -> Result<Option<i64>, String> {
    let clock = shared.clock.flow_clock();
    let (boot, now) = (clock.boot.clone(), clock.continuous_ms);
    let due = shared
        .with_store(move |store| store.next_flow_wake(&boot, now))
        .await?
        .map_err(|e| e.to_string())?;
    Ok(due.map(|due| wall_instant(&clock, due)))
}

/// The wall-clock instant of the continuous reading `due` taken in `clock`'s boot session: as far
/// after the wall-clock reading as `due` is after the continuous one.
fn wall_instant(clock: &FlowClock, due: i64) -> i64 {
    clock
        .wall_ms
        .saturating_add(due.saturating_sub(clock.continuous_ms))
}

/// Decides a flow's boundary from the facts its transaction read.
fn decide_flow(
    shared: &Shared,
    facts: &FlowDispatchFacts,
    bound: &BoundVersion2,
    now: i64,
) -> FlowDispatchDecision {
    // A drain answered while the pass was under way leaves the run queued (`executor::decide`).
    if shared.is_draining() {
        return FlowDispatchDecision::Wait;
    }
    let run = &facts.boundary.run;
    let catalogue = shared.catalogue();
    let composition = Composition::from_catalogue(&catalogue);
    let refuse = |error: Box<ProtocolError>, confirmation| FlowDispatchDecision::Refuse {
        error_json: serde_json::to_string(&error).unwrap_or_default(),
        confirmation,
        stopped_by: None,
    };
    let Some(entry) = flow_entry(&catalogue, &run.command_id) else {
        return refuse(
            error::error(
                "command_unavailable",
                "The flow\u{2019}s file is no longer there.",
                None,
                json!({"reason": "missing"}),
            ),
            ConfirmationState::Invalidated,
        );
    };
    // A scheduled run's own facts come before every gate (`spec/scheduling/occurrences.md`): a
    // flow's run is ahead of its next occurrence for as long as it runs, parked included.
    if let Some(occurrence) = &facts.boundary.occurrence
        && let Some((reason, cause)) = crate::scheduler::boundary_block(
            shared,
            occurrence,
            &facts.boundary,
            !facts.boundary.active_runs.is_empty()
                && !ChainView::new(&facts.boundary.records).parallel_runs(&run.command_id),
            now,
        )
    {
        return FlowDispatchDecision::Block { reason, cause };
    }
    let principal_id = run.requester().unwrap_or_default();
    let flow_facts = FlowFacts {
        entry,
        catalogue: &catalogue,
        composition: &composition,
        records: &facts.boundary.records,
        integrity: facts.boundary.integrity,
        profiles: &facts.boundary.profiles,
        principal_id,
        schedule_id: run.schedule_id.as_deref(),
        inputs: bound,
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        full_disk_access: shared.access.check(),
        captured_digest: Some(&run.executable_digest),
        step: None,
        unattended: run.schedule_id.is_some(),
        basis: executor::held_basis(shared, &run.run_id),
        unapproved: executor::unapproved(
            shared,
            &facts.boundary.exported,
            &facts.boundary.keyed,
            &facts.boundary.declined,
        ),
    };
    let prepared = match boundary::evaluate(&flow_facts) {
        Ok(prepared) => prepared,
        // The caller gate cancels a scheduled run whose enablement no longer names the current
        // generation, and its occurrence needs review, as for any scheduled run.
        Err(error)
            if facts.boundary.occurrence.is_some()
                && gates::cancels_at_boundary(&error, &facts.boundary.records, principal_id) =>
        {
            return FlowDispatchDecision::Block {
                reason: "needs_review".to_owned(),
                cause: Some("admission_superseded".to_owned()),
            };
        }
        Err(error) if gates::cancels_at_boundary(&error, &facts.boundary.records, principal_id) => {
            return FlowDispatchDecision::Cancel { stopped_by: None };
        }
        Err(error) => {
            if facts.boundary.occurrence.is_some()
                && let Some((reason, cause)) =
                    crate::scheduler::changed_file_block(shared, &run.run_id, &error)
            {
                return FlowDispatchDecision::Block { reason, cause };
            }
            return refuse(error, ConfirmationState::Invalidated);
        }
    };
    let confirmation_id = if prepared.covered {
        None
    } else {
        match gates::confirmation(
            facts.boundary.confirmation.as_ref(),
            &run.run_id,
            &prepared.fingerprint,
            now,
        ) {
            Ok(id) => Some(id),
            Err(refusal) => return refuse(refusal.error, refusal.end),
        }
    };
    if let Err(error) = flow_checks(
        shared,
        &facts.boundary.records,
        &facts.boundary.active_runs,
        None,
        &run.command_id,
    ) {
        return refuse(error, ConfirmationState::Invalidated);
    }
    FlowDispatchDecision::Dispatch(flow_dispatch(prepared, confirmation_id, now))
}

/// What a flow's dispatch commits from its preparation: the dispatch record, the capture of
/// every pinned child, the sources it read, and its timeout.
fn flow_dispatch(
    prepared: FlowPrepared,
    confirmation_id: Option<String>,
    now: i64,
) -> FlowDispatch {
    let command_id = prepared.invocation.command.id.clone();
    let mut sources = vec![NewRevision {
        command_id: command_id.clone(),
        full_file_revision: prepared.full_file_revision.clone(),
        origin: RevisionOrigin::External,
        written_by: None,
        first_observed_at: now,
        source: prepared.bytes.clone(),
    }];
    let mut captures = Vec::with_capacity(prepared.children.len());
    for child in prepared.children {
        captures.push(Capture {
            command_id: child.command_id.clone(),
            full_file_revision: child.full_file_revision.clone(),
        });
        sources.push(NewRevision {
            command_id: child.command_id,
            full_file_revision: child.full_file_revision,
            origin: RevisionOrigin::External,
            written_by: None,
            first_observed_at: now,
            source: child.bytes,
        });
    }
    FlowDispatch {
        dispatch: Dispatch {
            fingerprint: prepared.fingerprint,
            decided_at: now,
            basis_json: serde_json::to_string(&prepared.invocation.basis).unwrap_or_default(),
            confirmation_id,
            invocation_json: serde_json::to_string(&prepared.invocation).unwrap_or_default(),
        },
        captures,
        sources,
        timeout_ms: i64::from(prepared.timeout_seconds) * 1_000,
    }
}

/// A flow's run past its boundary as one evaluation reads it.
struct View {
    run: RunRow,
    flow: FlowRunRow,
    basis: FlowBasis,
    /// The flow's admission, which holds the step grants: its sequence number and its grants.
    flow_admission: Option<(u64, Vec<StepGrant>)>,
    /// The plan of the source the flow's boundary captured, as this reading found its bytes
    /// ([`parsed`]).
    plan: Option<Arc<Plan>>,
    params: Arc<Vec<v2::Parameter>>,
    instances: Vec<InstanceRow>,
    step_runs: Vec<StepRunRow>,
    /// The source the flow's boundary captured of each child, by command ID.
    captured: HashMap<String, Vec<u8>>,
    records: Vec<ChainRecord>,
    integrity: Integrity,
    /// The step runs' rows, by run ID.
    runs: HashMap<String, RunRow>,
    /// The step runs of polls whose next attempt record is `queued` for its boundary.
    queued_attempts: Vec<String>,
    /// The leases the flow's scopes hold.
    leases: Vec<LeaseRow>,
    /// For a flow case's run, the case it plays; none for any other run, or when the case
    /// can't be read.
    play: Option<play::Play>,
    /// For a flow case's run, what each played run reported, by the ID it goes by among
    /// `step_runs` ([`play::run_id_of`]).
    played: HashMap<String, compose::RunFacts>,
}

impl View {
    /// Whether the step run waits at its boundary: it is `queued`, or it is a poll's run whose
    /// next attempt record is.
    fn at_boundary(&self, run: &RunRow) -> bool {
        run.state == "queued"
            || (run.state == "running" && self.queued_attempts.contains(&run.run_id))
    }

    /// Whether a deadline the flow's coordinator has yet to record stops it: its own, or that of
    /// a flow above it, due on `clock`.
    fn deadline_unrecorded(&self, clock: &FlowClock) -> bool {
        self.flow.deadline_stopped_at.is_none()
            && (clock.is_due(&self.flow.deadline)
                || stops::due_ancestor(&self.basis, clock).is_some())
    }

    /// The row of `step` as a whole: its one instance, or a fan-out step's whole list.
    fn instance(&self, step: &str) -> Option<&InstanceRow> {
        control::row_of(&self.instances, step)
    }

    /// The rows of `step` that hold runs, in item order: a fan-out's items, its instance in each
    /// item of the fan-out scope around it, or its one instance.
    fn rows_of(&self, plan: &Plan, step: &PlanStep) -> Vec<&InstanceRow> {
        let depth = plan.depth(step);
        let mut rows: Vec<&InstanceRow> = self
            .instances
            .iter()
            .filter(|row| row.instance.step == step.name && row.instance.items.len() == depth)
            .collect();
        rows.sort_by(|a, b| a.instance.items.cmp(&b.instance.items));
        rows
    }

    /// Whether every instance `step` will have was begun: its one instance, or, inside a fan-out
    /// scope, its instance in each of the scope's items.
    fn accounted(&self, plan: &Plan, step: &PlanStep) -> bool {
        match plan.scope_of(step).filter(|scope| scope.for_each.is_some()) {
            Some(scope) => control::scope_items(&self.instances, scope)
                .iter()
                .all(|at| control::row_at(&self.instances, &step.name, at).is_some()),
            None => self.instance(&step.name).is_some(),
        }
    }

    /// The row, when it settled `ran`.
    fn ran<'a>(&self, row: &'a InstanceRow) -> Option<&'a InstanceRow> {
        matches!(row.settlement, Some(Settlement::Ran { .. })).then_some(row)
    }

    /// The runs of an instance that aren't detached, in the order they were requested.
    fn runs_of(&self, instance: &Instance) -> Vec<&StepRunRow> {
        self.step_runs
            .iter()
            .filter(|run| run.instance == *instance && !run.detached())
            .collect()
    }

    /// The latest run of an instance that isn't detached.
    fn latest_run(&self, instance: &Instance) -> Option<&StepRunRow> {
        self.runs_of(instance).last().copied()
    }

    /// What a condition of a step in the scope item `at` reads of `step`: its latest run there,
    /// once its row settled `ran`, with the state it ended in, its task outcome's status and its
    /// accepted outputs; none for a step that didn't run. A flow case's played run reads as a run.
    fn read_run(
        &self,
        plan: &Plan,
        step: &str,
        at: &[u16],
        products: &Products,
    ) -> Option<control::RunRead> {
        let at = plan
            .step(step)
            .map_or(&[][..], |named| plan.at_for(named, at));
        let row = self.ran(control::row_at(&self.instances, step, at)?)?;
        let run_id = &self.latest_run(&row.instance)?.run_id;
        let (state, task_status) = match (self.runs.get(run_id), self.played.get(run_id)) {
            (Some(run), _) => (run.state.clone(), run.result_status.clone()),
            (None, Some(played)) => (played.state.clone(), played.result_status.clone()),
            (None, None) => return None,
        };
        Some(control::RunRead {
            state: Some(state),
            task_status,
            outputs: products.outputs.get(step).cloned(),
        })
    }

    /// Attaches the case a flow case's run plays: each instance it settled `ran` reads as a run
    /// that reported what its stub says.
    fn attach(&mut self, play: play::Play, plan: &Plan) {
        for row in &self.instances {
            let Some(step) = plan.step(&row.instance.step) else {
                continue;
            };
            if !matches!(row.settlement, Some(Settlement::Ran { .. }))
                || !step.runs_a_child()
                || row.instance.items.len() != plan.depth(step)
                || !self.runs_of(&row.instance).is_empty()
            {
                continue;
            }
            let outputs = played_outputs(self, &play, step);
            let Some(played) = play::index_of(plan, &self.instances, step, &row.instance.items)
                .and_then(|index| play::played(&play.example, &step.name, index, &outputs))
            else {
                continue;
            };
            let ready = play::declared_ready(child_document(self, &step.child).as_ref());
            let (step_run, facts) = play::as_step_run(row, &played, ready.as_ref());
            self.played.insert(step_run.run_id.clone(), facts);
            self.step_runs.push(step_run);
        }
        self.play = Some(play);
    }

    /// What has stopped the flow, read from `records` and `integrity` with the flow's rows: for
    /// a clean-up step, leaving out a cancellation and a withdrawn requester, after which it still
    /// runs (`spec/policy/flows.md`, clean-up steps after a stop).
    fn stopped(
        &self,
        records: &[ChainRecord],
        integrity: Integrity,
        clock: &FlowClock,
        cleanup: bool,
    ) -> Option<StoppedBy> {
        let read: StopReading = if cleanup {
            stops::stopped_for_cleanup
        } else {
            stops::stopped
        };
        read(
            &self.basis,
            &self.run,
            Some(&self.flow),
            records,
            integrity,
            clock,
        )
    }

    fn inputs(&self, held: Option<&BoundVersion2>) -> FlowInputs {
        match held {
            Some(bound) => inputs::from_bound(bound),
            None => inputs::from_record(&self.params, &self.run.inputs_json),
        }
    }
}

/// The plan of a flow's captured source, with its parameters.
pub(crate) fn parse_plan(bytes: &[u8]) -> Option<(Plan, Vec<v2::Parameter>)> {
    match parse_document(bytes).document {
        Some(Document::V2(flow)) if flow.kind == Kind::Flow => {
            let plan = plan::plan(&flow).ok()?;
            Some((plan, flow.frontmatter.params.clone().unwrap_or_default()))
        }
        _ => None,
    }
}

/// The flow run whose scratch folder the steps of `flow_run_id` use: the run itself, or for a
/// sub-flow the flow that started its chain of sub-flows (`spec/results/run-directories.md`, a
/// flow's scratch folder).
pub(crate) fn scratch_owner(store: &Store, flow_run_id: &str) -> Result<String, StoreError> {
    let mut owner = flow_run_id.to_owned();
    for _ in 0..PARENTS_MAX {
        match store.step_parent(&owner)? {
            Some(step) if !step.detached() => owner = step.instance.flow_run_id,
            _ => break,
        }
    }
    Ok(owner)
}

/// The most flows above a sub-flow: as many as composition admits below a flow
/// (`spec/format/composition.md`, sub-flows).
pub(super) const PARENTS_MAX: usize = MAX_FLOW_DEPTH as usize;

/// What a flow's run rests on, from its dispatch record and the chain head it names, with the
/// sequence number of its admission and the revision its boundary captured.
pub(crate) fn basis_of(
    store: &Store,
    run: &RunRow,
) -> Result<Option<(FlowBasis, Option<u64>, String)>, StoreError> {
    basis_within(&Reads::new(store), run, PARENTS_MAX)
}

/// [`basis_of`], reading at most `parents` flows above the run.
fn basis_within(
    reads: &Reads<'_>,
    run: &RunRow,
    parents: usize,
) -> Result<Option<(FlowBasis, Option<u64>, String)>, StoreError> {
    let Some(recorded) = reads.of(|store| store.dispatch_record(&run.run_id))? else {
        return Ok(None);
    };
    let invocation = recorded.invocation;
    // The children an approved flow's boundary found to run without approval: each captured one
    // whose evidence says so.
    let ordinary: Vec<&str> = invocation
        .basis
        .eligibility
        .iter()
        .flatten()
        .filter(|evidence| evidence.basis == EligibilityBasis::Ordinary)
        .map(|evidence| evidence.command_id.as_str())
        .collect();
    let without_approval = if invocation.generation.is_none() || ordinary.is_empty() {
        Vec::new()
    } else {
        reads
            .of(|store| store.flow_captures(&run.run_id))?
            .into_iter()
            .map(|capture| capture.command_id)
            .filter(|command_id| ordinary.contains(&command_id.as_str()))
            .collect()
    };
    let basis = FlowBasis {
        command_id: run.command_id.clone(),
        generation: invocation.generation,
        pins: invocation.children.clone().unwrap_or_default(),
        without_approval,
        chain_head: reads.of(|store| store.dispatch_head(&run.run_id))?,
        requester: requester_of(reads, run, parents)?,
    };
    Ok(Some((
        basis,
        invocation.basis.admission,
        invocation.command.full_file_revision,
    )))
}

/// The source of each child the flow's boundary captured, by command ID, leaving out one whose
/// bytes can't be read back.
fn captured_sources(
    reads: &Reads<'_>,
    flow_run_id: &str,
) -> Result<HashMap<String, Vec<u8>>, StoreError> {
    let mut captured = HashMap::new();
    for capture in reads.of(|store| store.flow_captures(flow_run_id))? {
        if let Some(Some(bytes)) = reads
            .of(|store| store.revision_source(&capture.command_id, &capture.full_file_revision))?
        {
            captured.insert(capture.command_id, bytes);
        }
    }
    Ok(captured)
}

/// Who requested a flow's run: its principal or its schedule, or for a sub-flow or a detached
/// flow the flow-run caller of its parent, read from the parent's basis and deadline and the step
/// that names it. A parent that can't be read, or one above more flows than composition admits,
/// is a caller that never holds, so nothing more of the sub-flow starts.
fn requester_of(reads: &Reads<'_>, run: &RunRow, parents: usize) -> Result<Requester, StoreError> {
    if run.requested_by != "flow" {
        return Ok(Requester::of(run));
    }
    let Some(step) = reads.of(|store| store.step_parent(&run.run_id))? else {
        return Ok(Requester::of(run));
    };
    let detached = step.detached();
    let lost = || {
        Requester::Parent(Box::new(ParentCaller {
            run_id: String::new(),
            basis: FlowBasis {
                command_id: String::new(),
                generation: Some(0),
                pins: Vec::new(),
                without_approval: Vec::new(),
                chain_head: None,
                requester: Requester::Principal(String::new()),
            },
            deadline: Reading {
                boot: String::new(),
                continuous_ms: 0,
                at: 0,
            },
            cleanup: false,
            detached,
        }))
    };
    let parent_id = &step.instance.flow_run_id;
    let (Some(parent_run), Some(parent_flow)) = (
        reads.of(|store| store.run(parent_id))?,
        reads.of(|store| store.flow_run(parent_id))?,
    ) else {
        return Ok(lost());
    };
    let Some(parents) = parents.checked_sub(1) else {
        return Ok(lost());
    };
    let Some((basis, _, revision)) = basis_within(reads, &parent_run, parents)? else {
        return Ok(lost());
    };
    // A detached flow's hand-off read every stop of its parent, so no withdrawn requester leaves
    // it to run as a clean-up step's sub-flow.
    let cleanup = !detached
        && reads
            .of(|store| store.revision_source(&parent_run.command_id, &revision))?
            .flatten()
            .and_then(|bytes| parse_plan(&bytes))
            .and_then(|(plan, _)| {
                plan.step(&step.instance.step)
                    .map(|named| plan.cleanup(named))
            })
            .unwrap_or(false);
    Ok(Requester::Parent(Box::new(ParentCaller {
        run_id: parent_id.clone(),
        basis,
        deadline: parent_flow.deadline,
        cleanup,
        detached,
    })))
}

/// The store as one reading of a flow's view reads it: each read of its database goes through
/// [`Reads::of`], which counts it, so a debug build can tell how many reads a reading made
/// ([`parsed::FlowPlans`]).
struct Reads<'a> {
    store: &'a Store,
    made: Cell<u64>,
}

impl<'a> Reads<'a> {
    const fn new(store: &'a Store) -> Self {
        Self {
            store,
            made: Cell::new(0),
        }
    }

    /// One read of the store.
    fn of<T>(
        &self,
        read: impl FnOnce(&'a Store) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.made.set(self.made.get().saturating_add(1));
        read(self.store)
    }
}

/// A running flow's run as one evaluation reads it; none once it isn't running.
fn read_view(
    shared: &Shared,
    store: &Store,
    flow_run_id: &str,
) -> Result<Option<View>, StoreError> {
    Ok(read_view_any(shared, store, flow_run_id)?.filter(|view| view.run.state == "running"))
}

/// A flow's run past its boundary as one evaluation reads it, whether or not it still runs, which
/// a detached run its flow handed off is decided from. However many step runs the flow has
/// made, a reading makes the same reads of the store, and parses the flow's plan only from bytes
/// no earlier reading of it found ([`parsed`]).
fn read_view_any(
    shared: &Shared,
    store: &Store,
    flow_run_id: &str,
) -> Result<Option<View>, StoreError> {
    let reads = Reads::new(store);
    let view = view_of(shared, &reads, flow_run_id);
    #[cfg(debug_assertions)]
    shared
        .flow_plans
        .count_reading(flow_run_id, reads.made.get());
    view
}

/// [`read_view_any`], through `reads`.
fn view_of(
    shared: &Shared,
    reads: &Reads<'_>,
    flow_run_id: &str,
) -> Result<Option<View>, StoreError> {
    let (Some(run), Some(flow)) = (
        reads.of(|store| store.run(flow_run_id))?,
        reads.of(|store| store.flow_run(flow_run_id))?,
    ) else {
        return Ok(None);
    };
    let Some((basis, admission_seq, revision)) = basis_within(reads, &run, PARENTS_MAX)? else {
        return Ok(None);
    };
    let records = reads.of(Store::records)?;
    let flow_admission = records.iter().find_map(|record| match &record.payload {
        Payload::Admission(admission) if Some(record.seq) == admission_seq => Some((
            record.seq,
            admission
                .flow
                .as_ref()
                .map(|flow| flow.step_grants.clone())
                .unwrap_or_default(),
        )),
        _ => None,
    });
    // The bytes are read at every reading; only their parse is kept, for exactly these bytes.
    let parsed = match reads
        .of(|store| store.revision_source(&run.command_id, &revision))?
        .flatten()
    {
        Some(source) => shared.flow_plans.of(flow_run_id, source),
        None => parsed::Parsed::default(),
    };
    let captured = captured_sources(reads, flow_run_id)?;
    let step_runs = reads.of(|store| store.flow_step_runs(flow_run_id))?;
    let runs = reads
        .of(|store| store.flow_step_run_rows(flow_run_id))?
        .into_iter()
        .map(|row| (row.run_id.clone(), row))
        .collect();
    Ok(Some(View {
        instances: reads.of(|store| store.flow_instances(flow_run_id))?,
        integrity: reads.store.integrity(),
        run,
        flow,
        basis,
        flow_admission,
        plan: parsed.plan,
        params: parsed.params,
        step_runs,
        captured,
        records,
        runs,
        queued_attempts: reads.of(Store::queued_poll_attempts)?,
        leases: reads.of(|store| store.flow_leases(flow_run_id))?,
        play: None,
        played: HashMap::new(),
    }))
}

/// Evaluates every flow's run past its boundary that is still running, each until it makes no
/// further move. The executor's loop calls it with the scheduler held, so no two evaluations
/// interleave, and with its attempt's `places`, so a step run takes no place a run recorded
/// before it waits for.
pub(crate) async fn evaluate(shared: &Arc<Shared>, places: &mut Places) {
    // Offers past their lifetime, or whose child changed, close first: they outlive their flows,
    // so they are judged whether any flow runs or not.
    let clock = shared.clock.flow_clock();
    let held = Arc::clone(shared);
    if let Ok(Err(error)) = shared
        .with_store(move |store| person::close_offers(&held, store, &clock))
        .await
    {
        eprintln!("overcoil-runtime: closing the offers that ended failed: {error}");
        shared.log.failed(crate::runtime_log::Failure::Housekeeping(
            crate::runtime_log::Housekeeping::EndedOffers,
        ));
    }
    evaluate_running(shared, places).await;
    // The runs the flows handed off, which no evaluation of a flow takes to its boundary. A
    // drained runtime takes none to it, as a later pass doesn't.
    if !shared.is_draining() {
        detach::dispatch_queued(shared, places).await;
    }
    // What the flows leave for the person, as the rows now say it.
    attention::reconcile(shared).await;
}

/// The flows one attempt of the executor reads to take queued step runs to their boundaries in
/// the order the runs were recorded, each read once until a run of it moves, as the coordinator
/// reads its flow again after a move.
#[derive(Default)]
pub(crate) struct Views(HashMap<String, Option<View>>);

impl Views {
    /// The flow's run as one evaluation reads it, whether or not it still runs; none when it
    /// can't be read back.
    async fn of(
        &mut self,
        shared: &Arc<Shared>,
        flow_run_id: &str,
    ) -> Result<Option<&View>, String> {
        if !self.0.contains_key(flow_run_id) {
            let id = flow_run_id.to_owned();
            let held = Arc::clone(shared);
            let view = shared
                .with_store(move |store| read_view_any(&held, store, &id))
                .await?
                .map_err(|e| e.to_string())?;
            self.0.insert(flow_run_id.to_owned(), view);
        }
        Ok(self.0.get(flow_run_id).and_then(Option::as_ref))
    }

    /// The flow's run changed, so the next of its runs reads it again.
    fn moved(&mut self, flow_run_id: &str) {
        self.0.remove(flow_run_id);
    }
}

/// Takes a queued step run to its boundary at its turn among every queued run, in the order the
/// runs were recorded and a poll's later attempt by when it was claimed
/// (`executor::attempt_queued`): a detached run whether or not its flow still runs, as
/// [`detach::dispatch_queued`] does, and any other while its flow runs and its row is active, as
/// the coordinator's own move does. A stop its flow's coordinator has yet to record,
/// a lockdown or a deadline, ends the run here as it would there: the step's own transaction
/// reads it, so a due deadline cancels the run with `stopped_by` `flow_deadline` and lockdown's
/// integrity gate refuses it, and the coordinator records the flow's stop after this pass. A
/// poll's later attempt is left to the coordinator while such a deadline is due, as [`turn_of`]
/// says, and so is one whose own transaction finds the deadline due after [`turn_of`] found it
/// not, as [`at_caller_stop`] says.
pub(crate) async fn dispatch_in_order(
    shared: &Arc<Shared>,
    step_run: &StepRunRow,
    views: &mut Views,
    places: &mut Places,
) {
    let flow_run_id = step_run.instance.flow_run_id.as_str();
    let run_id = step_run.run_id.as_str();
    let moved = match views.of(shared, flow_run_id).await {
        Ok(view) if step_run.detached() => {
            detach::dispatch_one(shared, view, step_run, places).await
        }
        Ok(Some(view)) => match turn_of(view, run_id, &shared.clock.flow_clock()) {
            Some(step) if step.sub_flow => sub_flows::dispatch(shared, view, &step, run_id).await,
            Some(step) => {
                ensure_scratch(shared, view);
                dispatch_step(shared, view, &step, run_id, places).await
            }
            None => Ok(false),
        },
        Ok(None) => Ok(false),
        Err(error) => Err(error),
    };
    match moved {
        Ok(true) => views.moved(flow_run_id),
        Ok(false) => {}
        Err(error) => {
            eprintln!("overcoil-runtime: dispatching step run {run_id} failed: {error}");
            shared.log.failed(crate::runtime_log::Failure::Dispatch(
                crate::runtime_log::DispatchWork::StepRun,
            ));
        }
    }
}

/// The step of a queued step run, or of a poll's run whose next attempt is queued, whose flow's
/// coordinator would take it to its boundary: the flow runs, and the run is its row's active run.
/// A poll's run past its first dispatch has none while a deadline the coordinator has yet to
/// record is due: the coordinator records that deadline before any boundary, and its
/// `flow.deadline` transaction ends the poll's run `timed_out`, as a run that dispatched, where
/// cancelling it before dispatch would treat it as one that never did. The step's own
/// transaction, which reads the clock again, leaves it in `queued` for the same deadline
/// ([`at_caller_stop`]).
fn turn_of(view: &View, run_id: &str, clock: &FlowClock) -> Option<PlanStep> {
    if view.run.state != "running" {
        return None;
    }
    let run = view.runs.get(run_id).filter(|run| view.at_boundary(run))?;
    if run.state == "running" && view.deadline_unrecorded(clock) {
        return None;
    }
    let row = view
        .instances
        .iter()
        .find(|row| row.lane == Lane::Active && row.active_run_id.as_deref() == Some(run_id))?;
    view.plan.as_ref()?.step(&row.instance.step).cloned()
}

/// Creates the scratch folder of a flow that resumed after a restart before a step of it begins
/// or passes its boundary; a sub-flow owns none, since its steps use the folder of the flow that
/// started it, while a detached flow owns its own.
fn ensure_scratch(shared: &Shared, view: &View) {
    let flow_run_id = &view.run.run_id;
    if view.basis.requester.attached_parent().is_none()
        && let Some(folder) = scratch::folder(&shared.paths.support, flow_run_id)
        && !folder.exists()
        && let Err(error) = scratch::create(&folder)
    {
        eprintln!(
            "overcoil-runtime: creating the scratch folder of flow {flow_run_id} failed: {error}"
        );
    }
}

/// Moves each running flow on until it makes no further move. A drain answered while it is
/// under way ends it at the next move, so a drained runtime moves no flow on, as a later pass
/// doesn't; a claim already under way meets the drain in its transaction (`claim`).
async fn evaluate_running(shared: &Arc<Shared>, places: &mut Places) {
    let Ok(Ok(running)) = shared.with_store(|store| store.running_flows()).await else {
        return;
    };
    // The plan of a flow that no longer runs is dropped; one read again is parsed again.
    shared.flow_plans.keep_only(&running);
    for flow_run_id in running {
        for _ in 0..MOVES_PER_EVALUATION {
            if shared.is_draining() {
                return;
            }
            match step_once(shared, &flow_run_id, places).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    eprintln!("overcoil-runtime: evaluating flow {flow_run_id} failed: {error}");
                    shared.log.failed(crate::runtime_log::Failure::Dispatch(
                        crate::runtime_log::DispatchWork::FlowEvaluation,
                    ));
                    break;
                }
            }
        }
    }
}

/// One move of the flow's coordinator, answering whether it made one: the settlements that need
/// no run, then the next step whose turn has come, then a queued step run's boundary, then the
/// claim of a pending instance, and once every step settled, the flow's end.
async fn step_once(
    shared: &Arc<Shared>,
    flow_run_id: &str,
    places: &mut Places,
) -> Result<bool, String> {
    let id = flow_run_id.to_owned();
    let held = Arc::clone(shared);
    let Some(view) = shared
        .with_store(move |store| read_view(&held, store, &id))
        .await?
        .map_err(|e| e.to_string())?
    else {
        return Ok(false);
    };
    let clock = shared.clock.flow_clock();
    ensure_scratch(shared, &view);
    // Lockdown is recorded on the flow's run when the coordinator first finds it there, from when
    // the runtime observed it, since nothing else outlives the lockdown to report the stop.
    if view.integrity.lockdown().is_some() && view.flow.lockdown_stopped_at.is_none() {
        let observed_at = shared.lockdown().map_or(clock.wall_ms, |(_, since)| since);
        let id = flow_run_id.to_owned();
        let outcome = shared
            .with_store(move |store| store.record_flow_lockdown(&id, observed_at, &mut never))
            .await?
            .map_err(|e| e.to_string())?;
        return Ok(outcome == LockdownOutcome::Recorded);
    }
    if view.flow.deadline_stopped_at.is_none() && clock.is_due(&view.flow.deadline) {
        return stop_at_deadline(shared, flow_run_id, clock).await;
    }
    // A due deadline of a flow above a sub-flow commits before the sub-flow makes any other move,
    // since its commit writes the stop on the sub-flow's rows too: otherwise a sub-flow read after
    // the deadline passed and before its parent's commit could end with no stop of its own.
    if view.flow.deadline_stopped_at.is_none()
        && let Some(ancestor) = stops::due_ancestor(&view.basis, &clock)
        && stop_at_deadline(shared, ancestor, clock.clone()).await?
    {
        return Ok(true);
    }
    let stopped = view.stopped(&view.records, view.integrity, &clock, false);
    let for_cleanup = view.stopped(&view.records, view.integrity, &clock, true);
    let Some(plan) = view.plan.clone() else {
        // The source the flow's boundary captured can't be read back: nothing more of it
        // dispatches, and it ends cancelled.
        return end_unreadable(shared, &view, clock).await;
    };
    let mut view = view;
    if play::is_flow_case(&view.run) {
        match crate::verification::case_of(shared, &view.run).await {
            Some(case) => view.attach(case, &plan),
            // After a restart, a case its folder no longer holds as the verification read it
            // stops its run, as a cancellation does.
            None if view.run.cancel_requested_at.is_none() => {
                return cancel_play(shared, &view, clock.wall_ms).await;
            }
            None => {}
        }
    }
    let stop_of = |step: &PlanStep| {
        if plan.reads_stops_as_cleanup(step) {
            for_cleanup
        } else {
            stopped
        }
    };
    let between = |instance: &Instance| view.between_attempts(instance);
    let stages = |scope: &PlanStep, at: &[u16]| view.stage(&plan, scope, at);
    let ready = |service: &str, at: &[u16]| view.ready(service, at);
    let (settlements, enclosing) = control::settlements(
        &view.instances,
        &plan,
        stopped,
        &stop_of,
        &between,
        &stages,
        &ready,
    );
    if !settlements.is_empty() {
        // A scope that settles releases the leases it held, which another flow's item may wait
        // for.
        let releases = settlements.iter().any(|(instance, _)| {
            plan.step(&instance.step)
                .is_some_and(|step| !step.leases.is_empty())
        });
        let id = flow_run_id.to_owned();
        let at = clock.wall_ms;
        shared
            .with_store(move |store| {
                store.settle_steps(&id, &settlements, &enclosing, &[], at, &mut never)
            })
            .await?
            .map_err(|e| e.to_string())?;
        if releases {
            shared.executor.notify_one();
        }
        return Ok(true);
    }
    // A scope whose inner steps all settled stops the services it still runs.
    if services::end_scopes(shared, &view, &plan, &clock).await? {
        return Ok(true);
    }
    // A park whose end is due: a poll's or a retry's next attempt is pending again, and a
    // waiting step whose wait has passed settles skipped (`spec/storage/transactions.md`,
    // park.end). A park on the person lasts through the instant its end names, so at that
    // instant nothing may end, and the evaluation goes on.
    if attempts::parks_due(&view.instances, &clock)
        && attempts::end_parks(shared, flow_run_id, clock.clone()).await?
    {
        return Ok(true);
    }
    let held = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(flow_run_id)
        .cloned();
    let flow_inputs = view.inputs(held.as_ref());
    // A scope item that has its place takes its leases before its services begin.
    if services::take_leases(shared, &view, &plan, &stop_of, &clock).await? {
        return Ok(true);
    }
    // The next step whose turn has come, at no item or in one item of the fan-out scope around
    // it, in written order and item order.
    let next = plan.steps.iter().find_map(|step| {
        let ats = match plan.scope_of(step).filter(|scope| scope.for_each.is_some()) {
            Some(scope) => control::scope_items(&view.instances, scope),
            None => vec![Vec::new()],
        };
        ats.into_iter()
            .find(|at| {
                control::row_at(&view.instances, &step.name, at).is_none()
                    && view.member_turn(&plan, step, at)
            })
            .map(|at| (step, at))
    });
    if let Some((step, at)) = next {
        let begin = begin_of(shared, &view, &plan, step, &at, stop_of(step), &flow_inputs)?;
        // Instances that leave `pending` as they begin take their fan-out's row, and their
        // scope's, out of it too.
        let mut enclosing: Vec<Instance> = Vec::new();
        for row in begin.iter().filter(|row| row.begin != Begin::Pending) {
            let instance = Instance::new(flow_run_id, &row.step, &row.items);
            for whole in control::enclosing_rows(&plan, &instance) {
                if whole != instance && !enclosing.contains(&whole) {
                    enclosing.push(whole);
                }
            }
        }
        let id = flow_run_id.to_owned();
        let clock = clock.clone();
        shared
            .with_store(move |store| store.begin_step(&id, &begin, &enclosing, &clock, &mut never))
            .await?
            .map_err(|e| e.to_string())?;
        return Ok(true);
    }
    // A queued step run, or a poll's queued attempt, passes its boundary, in written order and
    // item order; one that waits leaves the next to try.
    for step in &plan.steps {
        for row in view.rows_of(&plan, step) {
            let queued = row
                .active_run_id
                .as_deref()
                .and_then(|run_id| view.runs.get(run_id))
                .filter(|run| row.lane == Lane::Active && view.at_boundary(run));
            let Some(run) = queued else {
                continue;
            };
            let moved = if step.sub_flow {
                sub_flows::dispatch(shared, &view, step, &run.run_id).await?
            } else {
                dispatch_step(shared, &view, step, &run.run_id, places).await?
            };
            if moved {
                return Ok(true);
            }
        }
    }
    for row in control::claimable(&view.instances, &plan, &stop_of) {
        let Some(step) = plan.step(&row.instance.step) else {
            continue;
        };
        let sources = sources_of(
            shared,
            &view,
            &plan,
            step,
            &row.instance.items,
            &flow_inputs,
        );
        let claimed = claim_of(
            shared,
            &view,
            step,
            row,
            &sources,
            clock.clone(),
            ClaimFrom::Pending,
        )
        .await?;
        match claimed {
            Claimed::Nothing => {}
            // A drained runtime moves no flow on.
            Claimed::Drained => return Ok(false),
            Claimed::Settled | Claimed::Run { .. } => return Ok(true),
        }
    }
    let ended = plan.steps.iter().all(|step| view.accounted(&plan, step))
        && view.instances.iter().all(|row| row.lane == Lane::Settled);
    if ended {
        let played = played_inputs(shared, &view, &plan, &flow_inputs);
        return settle(shared, &view, &plan, stopped, clock, played).await;
    }
    Ok(false)
}

/// The cancellation of a flow case's run that can't be played on: no principal asked for it,
/// and it reaches no step run, since a flow case's run has none.
async fn cancel_play(shared: &Arc<Shared>, view: &View, at: i64) -> Result<bool, String> {
    let id = view.run.run_id.clone();
    shared
        .with_store(move |store| store.cancel_flow(&id, None, None, at, &mut never))
        .await?
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// What composing a flow case's end reads of each played run, with the inputs its step bound,
/// read again from what the steps before it reported, as they were when it played.
fn played_inputs(
    shared: &Shared,
    view: &View,
    plan: &Plan,
    flow_inputs: &FlowInputs,
) -> HashMap<String, compose::RunFacts> {
    let mut played = view.played.clone();
    for row in &view.instances {
        let Some(step) = plan.step(&row.instance.step) else {
            continue;
        };
        // An offering step and a detached one bound their inputs too, and requested no run of
        // them.
        let key = play::run_id_of(row);
        if matches!(
            row.settlement,
            Some(Settlement::Offered(_) | Settlement::HandedOff)
        ) {
            played.entry(key.clone()).or_insert_with(play::offered);
        }
        let Some(facts) = played.get_mut(&key) else {
            continue;
        };
        let sources = sources_of(shared, view, plan, step, &row.instance.items, flow_inputs);
        if let Some(items) = &sources.items
            && let Some(StepInputs::Bound(bound)) =
                step_inputs(shared, view, step, flow_inputs, &sources.products, items)
        {
            facts.inputs_json =
                serde_json::to_string(&gates::masked_inputs(&bound)).unwrap_or_default();
        }
    }
    played
}

/// The outputs a played run of `step` is read against: what its child declares in the source the
/// flow's boundary captured, or for a `flow` step its sub-flow's outputs type as `case` holds it
/// from when the case's stubs were checked against it (`spec/results/examples.md`, flow cases).
fn played_outputs(view: &View, case: &play::Play, step: &PlanStep) -> ChildOutputs {
    if step.sub_flow {
        return case.sub_flow_outputs(&step.child);
    }
    play::declared_outputs(child_document(view, &step.child).as_ref())
}

/// A flow case's pending instance played instead of claimed: it settles as its stub's run would
/// end, and no step run is requested. A run the case has no stub for stops the flow as a
/// cancellation does; once it has stopped, a clean-up step with no stub settles skipped.
async fn play_step(
    shared: &Arc<Shared>,
    view: &View,
    step: &PlanStep,
    row: &InstanceRow,
    at: i64,
) -> Result<Claimed, String> {
    // A detached step, which takes no stub, settles handed off once its inputs and key bound,
    // handing nothing off and taking no key, in each item of a fan-out scope as outside one.
    if step.detach.is_some() {
        return settle_unbound(
            shared,
            view,
            row.instance.clone(),
            Settlement::HandedOff,
            at,
            ClaimFrom::Pending,
        )
        .await;
    }
    let Some(plan) = &view.plan else {
        return Ok(Claimed::Nothing);
    };
    // An item of an inner fan-out of a fan-out scope plays once the stub it takes is known: its
    // scope's earlier items' lists were read.
    let Some(index) = play::index_of(plan, &view.instances, step, &row.instance.items) else {
        return Ok(Claimed::Nothing);
    };
    let played = view.play.as_ref().and_then(|case| {
        let outputs = played_outputs(view, case, step);
        play::played(&case.example, &step.name, index, &outputs)
    });
    let settlement = match played {
        Some(played) => played.settlement(step.poll.as_ref().map(|poll| &poll.until)),
        None if view.run.cancel_requested_at.is_none() => {
            cancel_play(shared, view, at).await?;
            return Ok(Claimed::Settled);
        }
        None => Settlement::Skipped(SkipReason::FlowStopped),
    };
    settle_unbound(
        shared,
        view,
        row.instance.clone(),
        settlement,
        at,
        ClaimFrom::Pending,
    )
    .await
}

/// The instances a step begins with once its turn has come in the scope item `at`, at no item
/// outside a fan-out scope: one settled with no run when its scope item settled without running,
/// its flow stopped, a failure stopped the list it isn't a clean-up step of, its condition
/// doesn't hold, it has `person: skip` in an unattended flow run, its fan-out's list isn't
/// available or is longer than `max_items`, an input it reads isn't available or is invalid for
/// its child's declaration, or, in a flow case, the key of its offering detached step doesn't
/// bind ([`played_key`]); otherwise one for itself, or, for a fan-out, a scope's included, its
/// row as a whole, pending, with one for each item of its list. Each of those is pending, or
/// begins as its person step does ([`person_begin`]): an offer made, or a park on the person.
fn begin_of(
    shared: &Shared,
    view: &View,
    plan: &Plan,
    step: &PlanStep,
    at: &[u16],
    stop: Option<StoppedBy>,
    flow_inputs: &FlowInputs,
) -> Result<Vec<NewInstance>, String> {
    let row = |items: Vec<u16>, begin: Begin| NewInstance {
        step: step.name.clone(),
        items,
        begin,
    };
    let settled = |settlement: Settlement| vec![row(at.to_vec(), Begin::Settled(settlement))];
    // A scope item that never started settles what it holds as it settled.
    if let Some(settlement) = plan
        .scope_of(step)
        .and_then(|scope| view.scope_settled_without_running(scope, at))
    {
        return Ok(settled(settlement));
    }
    if let Some(by) = stop {
        return Ok(settled(control::skipped_by(by)));
    }
    if step.kind == PlanKind::Call
        && plan
            .scope_of(step)
            .is_some_and(|scope| view.stage(plan, scope, at) == control::Stage::NotReady)
    {
        return Ok(settled(Settlement::Skipped(SkipReason::ServiceNotReady)));
    }
    if step.kind != PlanKind::Service
        && !step.always
        && control::list_failed(&view.instances, plan, step.scope.as_deref(), at)
    {
        return Ok(settled(Settlement::Skipped(SkipReason::StoppedByFailure)));
    }
    let sources = sources_of(shared, view, plan, step, at, flow_inputs);
    let products = &sources.products;
    if let Some(when) = &step.when
        && !control::holds(
            when,
            &|name| view.read_run(plan, name, at, products),
            &|name| flow_inputs.get(name).and_then(|input| input.value.clone()),
        )
    {
        return Ok(settled(Settlement::Skipped(SkipReason::Condition)));
    }
    if let Some(settlement) = settled_by_person(step.person, unattended(&view.basis)) {
        return Ok(settled(settlement));
    }
    // A scope runs no child: its leases, services and inner steps follow its item.
    if step.kind == PlanKind::Scope && step.for_each.is_none() {
        return Ok(vec![row(at.to_vec(), Begin::Pending)]);
    }
    // The item of the fan-out scope around it, whose list a restart may have lost.
    let Some(context) = &sources.items else {
        return Ok(settled(Settlement::Skipped(SkipReason::InputUnavailable)));
    };
    let Some(fan) = &step.for_each else {
        let inputs = step_inputs(shared, view, step, flow_inputs, products, context);
        let unbound = inputs
            .as_ref()
            .and_then(unbound)
            .or_else(|| played_key(view, step, flow_inputs, products, context));
        return Ok(match unbound {
            Some(settlement) => settled(settlement),
            None => vec![row(
                at.to_vec(),
                person_begin(shared, view, step, inputs.as_ref())?,
            )],
        });
    };
    let list = match inputs::resolve(&fan.over, flow_inputs, products, context) {
        None => return Ok(settled(Settlement::Skipped(SkipReason::InputUnavailable))),
        Some(Value::Array(list)) => list,
        // Composition checks `over` reads a list; a value that isn't one binds nothing.
        Some(_) => return Ok(settled(Settlement::Refused(RefusalReason::InvalidBinding))),
    };
    // A list longer than `max_items` fails the step without running any item; it is never
    // truncated (`ARCHITECTURE.md` §10.2).
    let Some(count) = u16::try_from(list.len())
        .ok()
        .filter(|count| u32::from(*count) <= fan.max_items)
    else {
        return Ok(settled(Settlement::Refused(RefusalReason::TooManyItems)));
    };
    let mut rows = vec![row(at.to_vec(), Begin::Pending)];
    for index in 0..count {
        // A hand-off's offer is made when the hand-off is, but a flow case hands nothing off, so
        // its detached step with `person: offer` begins as any offering step does once its key
        // binds.
        let begin = match step.person {
            Some(Person::Offer | Person::Wait)
                if step.detach.is_none() || play::is_flow_case(&view.run) =>
            {
                let mut items = context.clone();
                if let Some(element) = list.get(usize::from(index)) {
                    items.push((fan.item.clone(), element.clone()));
                }
                let inputs = step_inputs(shared, view, step, flow_inputs, products, &items);
                let unbound = inputs
                    .as_ref()
                    .and_then(unbound)
                    .or_else(|| played_key(view, step, flow_inputs, products, &items));
                match unbound {
                    Some(settlement) => Begin::Settled(settlement),
                    None => person_begin(shared, view, step, inputs.as_ref())?,
                }
            }
            _ => Begin::Pending,
        };
        let mut items = at.to_vec();
        items.push(index);
        rows.push(row(items, begin));
    }
    Ok(rows)
}

/// How a flow case's detached step with `person: offer` settles when its key doesn't bind, as its
/// hand-off would settle it in a run before making its offer: a flow case begins such a step as an
/// offering step, so its key binds when it begins (`spec/results/verification.md`, a flow case).
fn played_key(
    view: &View,
    step: &PlanStep,
    flow_inputs: &FlowInputs,
    products: &Products,
    items: &inputs::Items,
) -> Option<Settlement> {
    let detach = step.detach.as_ref()?;
    if step.person != Some(Person::Offer) || !play::is_flow_case(&view.run) {
        return None;
    }
    detach::key_of(detach, flow_inputs, products, items).err()
}

/// How the person in front of a step settles it before it would start: a step with
/// `person: skip` runs only in a flow started by hand, so in an unattended flow run it settles
/// skipped and offers nothing (`spec/policy/flows.md`, person steps).
fn settled_by_person(person: Option<Person>, unattended: bool) -> Option<Settlement> {
    (person == Some(Person::Skip) && unattended)
        .then_some(Settlement::Skipped(SkipReason::Unattended))
}

/// How an instance whose inputs bound begins, by the person in front of its child: with
/// `person: offer` and no `detach`, its offer made with the bound inputs, each sensitive one as a
/// commitment under the child's ID, and the generation the flow pinned, none for a child that
/// runs without approval; with `person: wait`, parked on the
/// person through `wait_seconds`; otherwise pending, to be claimed, a detached step's hand-off
/// making its offer. Its inputs are none only when the captured source can't be read back, so an
/// offer then holds none.
fn person_begin(
    shared: &Shared,
    view: &View,
    step: &PlanStep,
    inputs: Option<&StepInputs>,
) -> Result<Begin, String> {
    // A flow case's offering step settles offered and makes no offer, and its waiting step is
    // opened by its stub, or without one its wait ends (`spec/results/verification.md`).
    if play::is_flow_case(&view.run) {
        let stubbed = view
            .play
            .as_ref()
            .is_some_and(|case| case.example.stub(&step.name).is_some());
        return Ok(match step.person {
            Some(Person::Offer) => Begin::PlayedOffer,
            Some(Person::Wait) if !stubbed => {
                Begin::Settled(Settlement::Skipped(SkipReason::WaitExpired))
            }
            _ => Begin::Pending,
        });
    }
    Ok(match step.person {
        // A detached step's offer is the hand-off's, which deduplicates it first.
        Some(Person::Offer) if step.detach.is_none() => {
            let bound = match inputs {
                Some(StepInputs::Bound(bound)) => bound.clone(),
                _ => Bound::new(),
            };
            Begin::Offered(new_offer(shared, view, step, &bound)?)
        }
        Some(Person::Wait) => Begin::ParkedOnPerson {
            wait_ms: i64::from(step.wait_seconds.unwrap_or(0)) * 1_000,
        },
        Some(Person::Offer | Person::Skip) | None => Begin::Pending,
    })
}

/// The offer a step makes of its child with the inputs it bound, each sensitive one as a
/// commitment under the child's ID, the generation the flow pinned, none for a child that runs
/// without approval, whose captured source it rests on, and the step's lifetime for it (`spec/policy/flows.md`, offers).
fn new_offer(
    shared: &Shared,
    view: &View,
    step: &PlanStep,
    bound: &Bound,
) -> Result<NewOffer, String> {
    let generation = view
        .basis
        .pins
        .iter()
        .find(|pin| pin.command_id == step.child)
        .map(|pin| pin.generation);
    Ok(NewOffer {
        offer_id: crate::ops::new_id(shared, "ofr_").map_err(|e| e.message.clone())?,
        command_id: step.child.clone(),
        generation,
        inputs_json: serde_json::to_string(&gates::committed_inputs(
            bound,
            &step.child,
            &shared.commitment_key(),
        ))
        .map_err(|e| e.to_string())?,
        lifetime_ms: i64::from(step.offer_seconds) * 1_000,
    })
}

/// How a step whose inputs don't bind settles instead of running: skipped when a flow input it
/// reads isn't available, refused for a value its child's declaration refuses; none when they
/// bind (`spec/format/flows.md`, when an input isn't available).
fn unbound(inputs: &StepInputs) -> Option<Settlement> {
    match inputs {
        StepInputs::Bound(_) => None,
        StepInputs::Unavailable => Some(Settlement::Skipped(SkipReason::InputUnavailable)),
        StepInputs::Invalid(_) => Some(Settlement::Refused(RefusalReason::InvalidBinding)),
    }
}

/// The fan-out scope item a reader sits in, by its scope's name and the item's items path; none
/// for a reader outside a fan-out scope.
type Within<'a> = Option<(&'a str, &'a [u16])>;

/// The fan-out scope item an instance of `step` at `items` sits in.
fn within<'a>(plan: &'a Plan, step: &PlanStep, items: &'a [u16]) -> Within<'a> {
    let at = plan.at_of(step, items);
    plan.scope_of(step)
        .filter(|scope| scope.for_each.is_some())
        .map(|scope| (scope.name.as_str(), at))
}

/// The label of each fan-out item of a flow's run whose value can be read, by the step whose
/// fan-out it is, a scope's included, and the item's items path ([`steps::label_of`]).
pub(crate) type ItemLabels = HashMap<(String, Vec<u16>), String>;

/// The labels of the fan-out items of the flow's run `flow_run_id`, each read from its item's
/// value as an evaluation would bind it now: from what its list reads, which a step's report
/// no longer holds once the flow's run ended, and in a flow case's run from what the case's
/// stubs report (`spec/protocol/operations.md`, step rows). None for a run with no fan-out item,
/// or whose plan can't be read back.
pub(crate) async fn item_labels(shared: &Arc<Shared>, flow_run_id: &str) -> ItemLabels {
    let held = Arc::clone(shared);
    let id = flow_run_id.to_owned();
    let Ok(Ok(Some(mut view))) = shared
        .with_store(move |store| read_view_any(&held, store, &id))
        .await
    else {
        return ItemLabels::new();
    };
    let Some(plan) = view.plan.clone() else {
        return ItemLabels::new();
    };
    let is_item = |row: &InstanceRow| {
        plan.step(&row.instance.step).is_some_and(|step| {
            step.for_each.is_some() && row.instance.items.len() == plan.depth(step)
        })
    };
    if !view.instances.iter().any(is_item) {
        return ItemLabels::new();
    }
    if play::is_flow_case(&view.run)
        && let Some(case) = crate::verification::case_of(shared, &view.run).await
    {
        view.attach(case, &plan);
    }
    let inputs = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(flow_run_id)
        .cloned();
    let flow_inputs = view.inputs(inputs.as_ref());
    // The items of one fan-out read the same products, so each scope item's are read once.
    let mut read: HashMap<Option<(String, Vec<u16>)>, Products> = HashMap::new();
    let mut labels = ItemLabels::new();
    for row in view.instances.iter().filter(|row| is_item(row)) {
        let Some(step) = plan.step(&row.instance.step) else {
            continue;
        };
        let at = &row.instance.items;
        let place = within(&plan, step, at);
        let products = read
            .entry(place.map(|(scope, at)| (scope.to_owned(), at.to_vec())))
            .or_insert_with(|| products(shared, &view, &plan, place));
        let label = current_items(&plan, step, at, &flow_inputs, products)
            .and_then(|current| current.last().and_then(|(_, value)| steps::label_of(value)));
        if let Some(label) = label {
            labels.insert((step.name.clone(), at.clone()), label);
        }
    }
    labels
}

/// What an instance binds against: the flow's own inputs, what the steps it can read produced,
/// and its current items, the item of the fan-out scope around it and then its own fan-out's,
/// none when a list one of them is read from isn't available.
pub(super) struct Sources<'a> {
    pub flow: &'a FlowInputs,
    pub products: Products,
    pub items: Option<Vec<(String, Value)>>,
}

/// What the instance of `step` at `items` binds against.
fn sources_of<'a>(
    shared: &Shared,
    view: &View,
    plan: &Plan,
    step: &PlanStep,
    items: &[u16],
    flow: &'a FlowInputs,
) -> Sources<'a> {
    let products = products(shared, view, plan, within(plan, step, items));
    let current = current_items(plan, step, items, flow, &products);
    Sources {
        flow,
        products,
        items: current,
    }
}

/// The current items of the instance of `step` at `items`, each by the name its fan-out gives it:
/// the element of the fan-out scope's list at the scope's index, then, for an item of the step's
/// own fan-out, the element of its list at its own index, each read again from what its list
/// reads, which a restart may have lost; none when either isn't there.
fn current_items(
    plan: &Plan,
    step: &PlanStep,
    items: &[u16],
    flow: &FlowInputs,
    products: &Products,
) -> Option<Vec<(String, Value)>> {
    let element =
        |fan: &plan::FanOut, index: u16, current: &[(String, Value)]| match inputs::resolve(
            &fan.over, flow, products, current,
        ) {
            Some(Value::Array(list)) => list.get(usize::from(index)).cloned(),
            _ => None,
        };
    let mut current = Vec::new();
    let mut indexes = items.iter();
    if let Some(fan) = plan
        .scope_of(step)
        .and_then(|scope| scope.for_each.as_ref())
    {
        let value = element(fan, *indexes.next()?, &current)?;
        current.push((fan.item.clone(), value));
    }
    if let Some(fan) = &step.for_each
        && items.len() == plan.depth(step)
    {
        let value = element(fan, *indexes.next()?, &current)?;
        current.push((fan.item.clone(), value));
    }
    Some(current)
}

/// What the steps that ran produced, as a reader `within` a fan-out scope item, or outside one,
/// reads it: what a later step's `{from}` bindings, a fan-out's list and a condition read, with
/// what a scope item holds for its steps, each service's readiness value and each lease's
/// integer. For each call step that ran, the accepted outputs its latest run reported for the
/// flow, and its deliverables with each one's path as the results area resolves it, read now
/// (`spec/results/result-file.md`, deliverable paths); for a fan-out step, the accepted outputs
/// of each item's latest run, in item order. A step of a fan-out scope is read in the reader's
/// own scope item, and from outside its scope it fans out, so its outputs are collected from
/// each of the scope's items in item order (`spec/format/flows.md`, references). They are what
/// each run's finish recorded for the flow, never its stored result, which its command's
/// retention may have kept no copy of.
fn products(shared: &Shared, view: &View, plan: &Plan, within: Within<'_>) -> Products {
    let reach = shared.reach();
    let mut products = Products::default();
    for lease in &view.leases {
        let held_here = match within {
            Some((scope, at)) => lease.item.step == scope && lease.item.items == at,
            None => lease.item.items.is_empty(),
        };
        if held_here {
            products.leases.insert(lease.name.clone(), lease.value);
        }
    }
    // A flow case's scope item holds the lowest integer of each lease's range, as though nothing
    // else held one, and takes no lease (`spec/results/verification.md`, a flow case).
    if play::is_flow_case(&view.run) {
        for lease in plan.steps.iter().flat_map(|step| &step.leases) {
            products.leases.insert(lease.name.clone(), lease.low);
        }
    }
    let ran_outputs = |row: &InstanceRow| {
        view.ran(row)
            .and_then(|run| view.latest_run(&run.instance))
            .and_then(compose::reported_outputs)
    };
    for step in &plan.steps {
        // Where the reader finds the step's instance: in its own scope item, at no item, or, for
        // a step of a fan-out scope the reader is outside, across the scope's items.
        let at: Option<&[u16]> = if plan.in_fan_out(step) {
            match within {
                Some((scope, at)) if step.scope.as_deref() == Some(scope) => Some(at),
                _ => None,
            }
        } else {
            Some(&[])
        };
        if step.kind == PlanKind::Service {
            if let Some(at) = at
                && let Some(ready) = view.ready_value(&step.name, at)
            {
                products.ready.insert(step.name.clone(), ready);
            }
            continue;
        }
        if step.kind == PlanKind::Scope {
            continue;
        }
        let Some(at) = at else {
            // A step that fans out itself too is two levels out, which nothing reads.
            if step.for_each.is_none() {
                let collected = control::items_of(&view.instances, &step.name)
                    .into_iter()
                    .map(ran_outputs)
                    .collect();
                products.collected.insert(step.name.clone(), collected);
            }
            continue;
        };
        if step.for_each.is_some() {
            let collected = control::items_at(&view.instances, &step.name, at)
                .into_iter()
                .map(ran_outputs)
                .collect();
            products.collected.insert(step.name.clone(), collected);
            continue;
        }
        let Some(run) = control::row_at(&view.instances, &step.name, at)
            .and_then(|row| view.ran(row))
            .and_then(|row| view.latest_run(&row.instance))
        else {
            continue;
        };
        if let Some(outputs) = compose::reported_outputs(run) {
            products.outputs.insert(step.name.clone(), outputs);
        }
        // A played run's deliverables are files of its case folder.
        let artifact_dir = match &view.play {
            Some(case) if view.played.contains_key(&run.run_id) => case.case_dir.clone(),
            _ => shared.paths.run_dir_of(&run.run_id).join("artifacts"),
        };
        let deliverables = compose::reported_deliverables(run)
            .iter()
            .map(|deliverable| {
                let path = match deliverable::resolve(
                    &deliverable.path,
                    &artifact_dir,
                    // As the run's own reading, which checked no registered folder.
                    &[],
                    &reach,
                ) {
                    Resolution::Resolved(path) => Some(path.to_string_lossy().into_owned()),
                    _ => None,
                };
                (deliverable.label.clone(), path)
            })
            .collect();
        products
            .deliverables
            .insert(step.name.clone(), deliverables);
    }
    products
}

/// The child the source the flow's boundary captured holds: a version 1 command, a version 2
/// work command or a service, whose declarations a step binds against and whose digests its run
/// records.
fn child_document(view: &View, child: &str) -> Option<Document> {
    let bytes = view.captured.get(child)?;
    match parse_document(bytes).document? {
        Document::V2(command) if command.kind == Kind::Flow => None,
        document => Some(document),
    }
}

/// The inputs a step binds for its child, or none when its captured source can't be read, which
/// its valid-definition gate then refuses. An instance binds against `items`, its current items.
/// A version 2 child's `path` inputs are checked against their `within` as they bind, against
/// the working directory the child declares; one whose working directory doesn't resolve is left
/// to its gates, which refuse it.
fn step_inputs(
    shared: &Shared,
    view: &View,
    step: &PlanStep,
    flow_inputs: &FlowInputs,
    products: &Products,
    items: &inputs::Items,
) -> Option<StepInputs> {
    if step.sub_flow {
        return sub_flows::inputs(view, step, flow_inputs, products, items).map(
            |bound| match bound {
                Ok(bound) => StepInputs::Bound(inputs::as_bound(&bound)),
                Err(unbound) => unbound,
            },
        );
    }
    let command = match child_document(view, &step.child)? {
        Document::V1(command) => {
            let params = command.frontmatter.params.unwrap_or_default();
            return Some(inputs::bind_step(
                step,
                &ChildParams::Version1(params),
                flow_inputs,
                products,
                items,
            ));
        }
        Document::V2(command) => command,
    };
    let params = command.frontmatter.params.clone().unwrap_or_default();
    let bound = inputs::bind_step(
        step,
        &ChildParams::Version2(params.clone()),
        flow_inputs,
        products,
        items,
    );
    let StepInputs::Bound(values) = &bound else {
        return Some(bound);
    };
    let reach = crate::access::reach(
        shared.access.check(),
        crate::access::protection(&view.records, view.integrity, &shared.user.home),
    );
    let cwd = command
        .frontmatter
        .cwd
        .as_ref()
        .and_then(|cwd| paths::resolve_cwd(cwd, &shared.user, &reach).ok());
    match cwd.map(|cwd| paths::check_within(&params, values, &cwd, &shared.user, &reach)) {
        Some(Err(error)) => Some(StepInputs::Invalid(error)),
        _ => Some(bound),
    }
}

/// The child's catalogue entry, a missing one included: it names the root and path the step's
/// run records. The source the step runs is the captured one, never the file.
pub(crate) fn child_entry(catalogue: &Catalogue, child: &str) -> Option<Entry> {
    let entries = catalogue.by_id(child);
    entries
        .iter()
        .find(|entry| entry.is_present())
        .or_else(|| entries.first())
        .map(|entry| (*entry).clone())
}

/// The facts a step's gates read besides those of a run of its child, which a transaction's
/// decision takes with it.
#[derive(Debug, Clone)]
struct StepContext {
    source: Vec<u8>,
    /// The child's pinned generation, the flow's admission and the step's grant; none for a step
    /// of a flow that runs without approval, which pins nothing, and for a changed child of an
    /// approved flow that runs without approval.
    pin: Option<(u64, u64, Option<StepGrant>)>,
    /// What the flow's boundary decided the child runs on, when that was without approval in an
    /// approved flow, so the step never runs under an approval of the child instead.
    basis: Option<EligibilityBasis>,
    /// The step run's directory.
    run_dir: std::path::PathBuf,
    /// The `exclusive` names the captured source declares.
    exclusive: std::collections::BTreeSet<String>,
    /// The step hands its child off.
    detached: bool,
    /// The principal that requested the flow, above any flow this one is a step of, whose
    /// stricter settings reach the step; empty for a schedule's, and none when it can't be read,
    /// which lets nothing run without approval.
    requester: Option<String>,
}

impl StepContext {
    /// What the flow's approval holds for the step, as the gates read it.
    fn step_pin(&self) -> Option<gates::StepPin<'_>> {
        self.pin
            .as_ref()
            .map(|(generation, flow_admission, grant)| gates::StepPin {
                generation: *generation,
                flow_admission: *flow_admission,
                grant: grant.as_ref(),
            })
    }
}

fn step_context(
    shared: &Shared,
    view: &View,
    step: &PlanStep,
    run_id: &str,
) -> Option<StepContext> {
    let changed = view.basis.without_approval.contains(&step.child);
    let pin = match view.basis.generation {
        // A changed child of an approved flow that needs no approval is decided for itself
        // (`spec/policy/flows.md`, when a pin holds).
        Some(_) if changed => None,
        // A flow that runs without approval pins nothing, and each step run is a run without
        // approval of its child (`spec/policy/flows.md`, a flow without approval).
        None => None,
        Some(_) => {
            let pin = view
                .basis
                .pins
                .iter()
                .find(|pin| pin.command_id == step.child)?;
            let (flow_admission, grants) = view.flow_admission.as_ref()?;
            Some((
                pin.generation,
                *flow_admission,
                grants
                    .iter()
                    .find(|grant| grant.step == step.name && grant.command_id == step.child)
                    .cloned(),
            ))
        }
    };
    let source = view.captured.get(&step.child)?;
    Some(StepContext {
        exclusive: exclusive::names(source),
        source: source.clone(),
        pin,
        basis: changed.then_some(EligibilityBasis::Ordinary),
        run_dir: shared.paths.run_dir_of(run_id),
        detached: step.detach.is_some(),
        requester: match view.basis.requester.origin() {
            Requester::Schedule(_) => Some(String::new()),
            Requester::Principal(id) => Some(id.clone()).filter(|id| !id.is_empty()),
            Requester::Parent(_) => None,
        },
    })
}

/// A step's gates from the facts a transaction read: every gate of a run of its child, with
/// what the flow adds, the invocation gate's policy read from its grant or the child's policy in
/// force, and the boundary checks that refuse it. `queued` is how many other runs wait when the
/// step's run is claimed, which needs room in the queue; none once the queue accepted the run,
/// which no later limit refuses. Whether a scope covers it, or a confirmation
/// must, is the caller's to finish, as for any run.
#[expect(
    clippy::too_many_arguments,
    reason = "the gates read every one of these facts, as gates::Facts lists them"
)]
fn step_gates(
    shared: &Shared,
    entry: &Entry,
    context: &StepContext,
    records: &[ChainRecord],
    integrity: Integrity,
    profiles: &[overcoil_store::profiles::ProfileRow],
    bound: &Bound,
    active_runs: &[String],
    queued: Option<u64>,
    stopped: Option<StoppedBy>,
    unapproved: Option<crate::unapproved::Unapproved<'_>>,
) -> Result<Prepared, Box<ProtocolError>> {
    let conflict = [entry];
    let gate_facts = Facts {
        entry,
        conflict: &conflict,
        records,
        integrity,
        principal_id: context.requester.as_deref().unwrap_or_default(),
        schedule_id: None,
        bound,
        active_runs,
        queued: queued.unwrap_or_default(),
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        bash_dir: shared.bash_dir.as_deref(),
        profiles,
        session: &shared.session,
        captured_digest: None,
        full_disk_access: shared.access.check(),
        queue_limit: shared.limits.queued(),
        basis: context.basis,
        proposal: false,
        step: Some(StepFacts {
            source: &context.source,
            pin: context.step_pin(),
            stopped,
            detached: context.detached,
        }),
        run_dir: Some(&context.run_dir),
        unapproved: unapproved.filter(|_| context.requester.is_some()),
    };
    let prepared = gates::evaluate(&gate_facts)?;
    if let Some(queued) = queued {
        gates::queue_room(queued, shared.limits.queued())?;
    }
    gates::full_disk_access(&prepared)?;
    gates::volume(&prepared)?;
    Ok(prepared)
}

/// The rows a step's instance sits in: a fan-out's row as a whole for one of its items, and its
/// scope's row for a service or an inner step.
fn enclosing_of(view: &View, instance: &Instance) -> Vec<Instance> {
    match &view.plan {
        Some(plan) => control::enclosing_rows(plan, instance),
        None => control::enclosing_rows(&Plan::default(), instance),
    }
}

/// Whether a step's caller gate reads its flow's stops as a clean-up step's in the flow `view`
/// reads ([`Plan::reads_stops_as_cleanup`]).
fn cleanup(view: &View, step: &PlanStep) -> bool {
    view.plan
        .as_ref()
        .map_or(step.always, |plan| plan.reads_stops_as_cleanup(step))
}

/// The signature both readings of a flow's stops share.
type StopReading = fn(
    &FlowBasis,
    &RunRow,
    Option<&FlowRunRow>,
    &[ChainRecord],
    Integrity,
    &FlowClock,
) -> Option<StoppedBy>;

/// How a step's caller gate reads its flow's stops: a clean-up step's leaves out a cancellation
/// and a withdrawn requester, after which it still runs.
fn stop_reading(cleanup: bool) -> StopReading {
    if cleanup {
        stops::stopped_for_cleanup
    } else {
        stops::stopped
    }
}

/// Opens a waiting step parked on the person (`decision.answer_wait` with `open`): its run is
/// requested as the flow-run caller with the bindings it resolves now, and waits for its
/// confirmation. Made with the scheduler held, so no evaluation of the flow comes between the
/// reads and the claim; a flow that stopped, or an instance no longer parked on the person,
/// opens nothing.
pub(crate) async fn open_waiting(
    shared: &Arc<Shared>,
    instance: &Instance,
) -> Result<Claimed, String> {
    let _scheduler = shared.scheduler.lock().await;
    let clock = shared.clock.flow_clock();
    let Some((view, plan)) = answerable(shared, instance, &clock).await? else {
        return Ok(Claimed::Nothing);
    };
    let (Some(step), Some(row)) = (
        plan.step(&instance.step),
        view.instances.iter().find(|row| row.instance == *instance),
    ) else {
        return Ok(Claimed::Nothing);
    };
    let held = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&instance.flow_run_id)
        .cloned();
    let flow_inputs = view.inputs(held.as_ref());
    let sources = sources_of(shared, &view, &plan, step, &instance.items, &flow_inputs);
    let claimed = claim_of(shared, &view, step, row, &sources, clock, ClaimFrom::Person).await?;
    shared.executor.notify_one();
    Ok(claimed)
}

/// Skips a waiting step parked on the person (`decision.answer_wait` with `skip`): it settles
/// skipped with `person_skipped`. Made with the scheduler held and checked as opening one is, so
/// a step whose wait has passed, or whose flow stopped, settles as the next evaluation settles
/// it, never as skipped. Answers whether it skipped the step.
pub(crate) async fn skip_waiting(
    shared: &Arc<Shared>,
    instance: &Instance,
    at: i64,
) -> Result<bool, String> {
    let _scheduler = shared.scheduler.lock().await;
    let clock = shared.clock.flow_clock();
    if answerable(shared, instance, &clock).await?.is_none() {
        return Ok(false);
    }
    let skipping = instance.clone();
    let skipped = shared
        .with_store(move |store| store.skip_waiting_step(&skipping, at, &mut never))
        .await?
        .map_err(|e| e.to_string())?;
    if skipped {
        shared.executor.notify_one();
    }
    Ok(skipped)
}

/// The flow's view and plan when `instance` is parked on the person, its wait hasn't passed on
/// `clock` and its flow hasn't stopped, which the person's answer to a waiting step needs; none
/// otherwise. Read with the scheduler held, so no evaluation comes between it and the answer.
async fn answerable(
    shared: &Arc<Shared>,
    instance: &Instance,
    clock: &FlowClock,
) -> Result<Option<(View, Arc<Plan>)>, String> {
    let id = instance.flow_run_id.clone();
    let held = Arc::clone(shared);
    let Some(view) = shared
        .with_store(move |store| read_view(&held, store, &id))
        .await?
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let Some(plan) = view.plan.clone() else {
        return Ok(None);
    };
    let (Some(step), Some(row)) = (
        plan.step(&instance.step),
        view.instances.iter().find(|row| row.instance == *instance),
    ) else {
        return Ok(None);
    };
    let parked = row.lane == Lane::Parked && row.parked_on == Some(ParkedOn::Person);
    if !parked
        || row
            .until
            .as_ref()
            .is_some_and(|until| clock.has_passed(until))
        || view
            .stopped(&view.records, view.integrity, clock, plan.cleanup(step))
            .is_some()
    {
        return Ok(None);
    }
    Ok(Some((view, plan)))
}

/// Where a claim takes its instance from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimFrom {
    /// A pending instance the coordinator claims.
    Pending,
    /// A waiting step parked on the person, which the person opens (`decision.answer_wait`).
    Person,
}

/// What a claim did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Claimed {
    /// The instance wasn't where the claim takes it from; nothing was written.
    Nothing,
    /// The instance settled with no run: its inputs didn't bind.
    Settled,
    /// The step run was requested and is in `state`.
    Run { run_id: String, state: String },
    /// The runtime drains, so the claim recorded no run; nothing was written.
    Drained,
}

/// The `step.claim` transaction for a pending instance whose inputs bind, or the `wait.answer`
/// transaction that opens a waiting step: the step run requested as the flow-run caller, its
/// gates applied as a request applies them. A step run nothing covers waits for the person's
/// confirmation, or in an unattended flow run is refused; an opened waiting step's always waits
/// for it, since opening raises an ordinary confirmation (`spec/policy/flows.md`, waiting steps).
/// An instance whose inputs don't bind settles instead, failed when it has had a run and its next
/// one can't bind an input a restart lost. A detached step's instance binds its key too and is
/// handed off by the `step.hand_off` transaction, which settles it in the same commit
/// ([`detach`]).
async fn claim(
    shared: &Arc<Shared>,
    view: &View,
    step: &PlanStep,
    row: &InstanceRow,
    sources: &Sources<'_>,
    clock: FlowClock,
    from: ClaimFrom,
) -> Result<Claimed, String> {
    let had_runs = !view.runs_of(&row.instance).is_empty();
    let instance = row.instance.clone();
    let at = clock.wall_ms;
    let inputs = match &sources.items {
        Some(items) => step_inputs(shared, view, step, sources.flow, &sources.products, items),
        None => Some(StepInputs::Unavailable),
    };
    if had_runs && inputs == Some(StepInputs::Unavailable) {
        if from == ClaimFrom::Pending {
            let ended = shared
                .with_store(move |store| store.end_lost_step(&instance, at, &mut never))
                .await?
                .map_err(|e| e.to_string())?;
            return Ok(if ended {
                Claimed::Settled
            } else {
                Claimed::Nothing
            });
        }
        return settle_unbound(
            shared,
            view,
            instance,
            Settlement::Ran { failed: true },
            at,
            from,
        )
        .await;
    }
    if let Some(settlement) = inputs.as_ref().and_then(unbound) {
        return settle_unbound(shared, view, instance, settlement, at, from).await;
    }
    // A hand-off's key binds as its inputs do, and settles it the same way when it doesn't.
    let key = match (&step.detach, &sources.items) {
        (Some(detach), Some(items)) => {
            match detach::key_of(detach, sources.flow, &sources.products, items) {
                Ok(key) => Some(key),
                Err(settlement) => {
                    return settle_unbound(shared, view, instance, settlement, at, from).await;
                }
            }
        }
        _ => None,
    };
    // A flow case's run requests no step run: its steps are played.
    if play::is_flow_case(&view.run) {
        return play_step(shared, view, step, row, at).await;
    }
    let bound = match inputs {
        Some(StepInputs::Bound(bound)) => bound,
        // The captured source can't be read back: its gates refuse it with an empty binding.
        _ => Bound::new(),
    };
    // A poll between its attempts takes its next attempt under its one run, which stays
    // `running`; a poll has no person in front of it, so only the coordinator claims one.
    if step.poll.is_some()
        && let Some(poll) = view.poll_between(row)
    {
        return attempts::claim_next_attempt(
            shared,
            &instance,
            &poll.run_id,
            &poll.state,
            bound,
            at,
        )
        .await;
    }
    // The next attempt of a retry follows a run that crossed its boundary; a run that ended
    // before it, as a restart ends one, is claimed again under the same attempt.
    let retry = view.latest_row(&instance).is_some_and(attempts::crossed);
    let catalogue = shared.catalogue();
    let entry = child_entry(&catalogue, &step.child);
    let child_document = child_document(view, &step.child);
    let run_id = crate::ops::new_id(shared, "run_").map_err(|e| e.message.clone())?;
    let confirmation_id = crate::ops::new_id(shared, "cfm_").map_err(|e| e.message.clone())?;
    let (root_id, path) = entry.map_or_else(
        || (String::new(), String::new()),
        |entry| (entry.root.root_id.clone(), entry.path.clone()),
    );
    let new_run = NewStepRun {
        run_id: run_id.clone(),
        command_id: step.child.clone(),
        root_id,
        path,
        name: child_document
            .as_ref()
            .map(|document| match document {
                Document::V1(command) => command.frontmatter.name.clone(),
                Document::V2(command) => command.frontmatter.name.clone(),
            })
            .unwrap_or_default(),
        title: child_document.as_ref().map(|document| match document {
            Document::V1(command) => command.frontmatter.title.clone(),
            Document::V2(command) => command.frontmatter.title.clone(),
        }),
        requested_at: at,
        full_file_revision: view
            .captured
            .get(&step.child)
            .map(|bytes| overcoil_format::full_file_revision(bytes))
            .unwrap_or_default(),
        executable_digest: child_document
            .as_ref()
            .map(Document::executable_digest)
            .unwrap_or_default(),
        schema_digest: child_document
            .as_ref()
            .map(Document::schema_digest)
            .unwrap_or_default(),
        inputs_json: serde_json::to_string(&gates::masked_inputs(&bound)).unwrap_or_default(),
        flow: false,
    };
    let claim = StepClaim {
        enclosing: enclosing_of(view, &instance),
        instance,
        run: new_run,
        retry,
        poll: step.poll.is_some(),
    };
    // Over a cap, or for a step with `person: offer`, the hand-off offers the child with the
    // inputs it bound.
    let hand_off = match (key, &step.detach) {
        (Some(key), Some(detach)) => Some(HandOff {
            claim: claim.clone(),
            dedupe_key: key,
            max_live: Some(u64::from(detach.max_live)),
            max_per_day: Some(u64::from(detach.max_per_day)),
            day_started_at: detach::day_started_at(shared.clock.as_ref(), at),
            person_offer: step.person == Some(Person::Offer),
            offer: new_offer(shared, view, step, &bound)?,
            now: clock.clone(),
        }),
        _ => None,
    };
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(run_id.clone(), bound.clone());
    let decide_with = Arc::clone(shared);
    let basis = view.basis.clone();
    let flow_run = view.run.clone();
    let flow = view.flow.clone();
    let context = step_context(shared, view, step, &run_id);
    let child = step.child.clone();
    let read_stop = stop_reading(cleanup(view, step));
    let claimed = shared
        .with_store(move |store| {
            let lifetime =
                crate::presence_settings::lifetime_for(&decide_with, store, &child, None);
            // A drain answered since the move began, or before the person's answer reached
            // this hold, records no run: the runtime takes no runs from the answer on
            // (`spec/policy/decisions.md`, draining).
            if decide_with.is_draining() {
                return Ok(Took::Drained);
            }
            // Read in the hold on the store, as the dispatch transaction reads it.
            let clock = decide_with.clock.flow_clock();
            let stopped_by = |facts: &RequestFacts| {
                read_stop(
                    &basis,
                    &flow_run,
                    Some(&flow),
                    &facts.records,
                    facts.integrity,
                    &clock,
                )
            };
            let decide = |facts: &RequestFacts| {
                let catalogue = decide_with.catalogue();
                let decided = (|| {
                    let entry = child_entry(&catalogue, &child).ok_or_else(|| {
                        error::simple(
                            "command_not_found",
                            "The step\u{2019}s command is not in the catalogue.",
                        )
                    })?;
                    let context = context.as_ref().ok_or_else(gates::child_changed)?;
                    let stopped = stopped_by(facts);
                    step_gates(
                        &decide_with,
                        &entry,
                        context,
                        &facts.records,
                        facts.integrity,
                        &facts.profiles,
                        &bound,
                        &[],
                        Some(facts.queued),
                        stopped,
                        executor::unapproved(
                            &decide_with,
                            &facts.exported,
                            &facts.keyed,
                            &facts.declined,
                        ),
                    )
                })();
                let prepared = match decided {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return RequestDecision::Rejected {
                            error_json: rejection(&error, &claim.run.run_id),
                        };
                    }
                };
                // Opening a waiting step always raises a confirmation.
                let covered = prepared.covered && from == ClaimFrom::Pending;
                match at_claim(covered, unattended(&basis)) {
                    AtClaim::Queue => RequestDecision::Queued,
                    AtClaim::Ask => RequestDecision::AwaitingConfirmation(raise(
                        confirmation_id,
                        &prepared.fingerprint,
                        prepared.policy,
                        prepared.target.as_ref(),
                        at,
                        lifetime,
                    )),
                    AtClaim::Refuse => RequestDecision::Rejected {
                        error_json: rejection(&no_confirmation(), &claim.run.run_id),
                    },
                }
            };
            match (&hand_off, from) {
                // A hand-off is made only while its flow runs unstopped, so one that finds any
                // stop in the facts its transaction read writes nothing, and the next evaluation
                // settles its instance from that stop (`spec/policy/flows.md`, the flow-run
                // caller).
                (Some(hand_off), _) => store
                    .hand_off(
                        hand_off,
                        |facts| stopped_by(facts).is_none().then(|| decide(facts)),
                        &mut never,
                    )
                    .map(Took::HandOff),
                (None, ClaimFrom::Pending) => store
                    .claim_step(&claim, decide, &mut never)
                    .map(Took::Claim),
                (None, ClaimFrom::Person) => store
                    .open_waiting_step(&claim, decide, &mut never)
                    .map(Took::Claim),
            }
        })
        .await?
        .map_err(|e| e.to_string())?;
    let claimed = match claimed {
        Took::Claim(outcome) => outcome,
        Took::HandOff(HandOffOutcome::HandedOff { state }) => ClaimOutcome::Claimed {
            attempt: 1,
            claim: 1,
            state,
        },
        Took::HandOff(HandOffOutcome::Deduplicated(_) | HandOffOutcome::Offered(_)) => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&run_id);
            return Ok(Claimed::Settled);
        }
        Took::Drained => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&run_id);
            return Ok(Claimed::Drained);
        }
        Took::HandOff(HandOffOutcome::FlowStopped | HandOffOutcome::NotPending) => {
            ClaimOutcome::NotClaimable
        }
    };
    match claimed {
        ClaimOutcome::Claimed { state, .. } => {
            if state != "queued" && state != "awaiting_confirmation" {
                shared
                    .preparations
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&run_id);
            }
            Ok(Claimed::Run { run_id, state })
        }
        ClaimOutcome::NotClaimable => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&run_id);
            Ok(Claimed::Nothing)
        }
    }
}

/// What a claim's transaction did: an ordinary claim's outcome, a hand-off's, or nothing, since
/// the runtime drains.
enum Took {
    Claim(ClaimOutcome),
    HandOff(HandOffOutcome),
    Drained,
}

/// The claim of a step's instance, binding against `sources`: a sub-flow's run for a `flow` step
/// ([`sub_flows::claim`]), a step run of its command otherwise ([`claim`]).
async fn claim_of(
    shared: &Arc<Shared>,
    view: &View,
    step: &PlanStep,
    row: &InstanceRow,
    sources: &Sources<'_>,
    clock: FlowClock,
    from: ClaimFrom,
) -> Result<Claimed, String> {
    // A flow case plays a `flow` step as any other: its sub-flow never runs.
    if step.sub_flow && !play::is_flow_case(&view.run) {
        sub_flows::claim(shared, view, step, row, sources, clock, from).await
    } else {
        claim(shared, view, step, row, sources, clock, from).await
    }
}

/// Settles an instance whose inputs don't bind, with no run: its row, and for an item, its
/// fan-out's row as a whole, out of `pending`.
async fn settle_unbound(
    shared: &Arc<Shared>,
    view: &View,
    instance: Instance,
    settlement: Settlement,
    at: i64,
    from: ClaimFrom,
) -> Result<Claimed, String> {
    let id = view.run.run_id.clone();
    let enclosing = enclosing_of(view, &instance);
    let settled = vec![(instance, settlement)];
    let decide_with = Arc::clone(shared);
    let count = shared
        .with_store(move |store| {
            // A person's open meets a drain here as its claim does, so while the runtime drains
            // the step stays parked on the person whether or not its inputs bind (`claim`).
            if from == ClaimFrom::Person && decide_with.is_draining() {
                return Ok(None);
            }
            store
                .settle_steps(&id, &settled, &enclosing, &[], at, &mut never)
                .map(Some)
        })
        .await?
        .map_err(|e| e.to_string())?;
    Ok(match count {
        None => Claimed::Drained,
        Some(0) => Claimed::Nothing,
        Some(_) => Claimed::Settled,
    })
}

/// The `step.dispatch` transaction for a step run in `queued`: the flow-run caller gate reads the
/// flow's run, its row and the chain inside the transaction, every other gate is applied as for a
/// run of the child, and the run waits in `queued` behind a run of its command outside its flow,
/// or for a place under the running limit, which it leaves to a run recorded before it that
/// waits for one in the same attempt (`places`). Once it is dispatched, the executor runs the
/// captured source.
async fn dispatch_step(
    shared: &Arc<Shared>,
    view: &View,
    step: &PlanStep,
    run_id: &str,
    places: &mut Places,
) -> Result<bool, String> {
    let Some(bound) = executor::held_bound(shared, run_id) else {
        // A preparation that didn't survive refuses the run at its boundary.
        return refuse_at_boundary(
            shared,
            run_id,
            error::simple(
                "confirmation_expired",
                "The preparation did not survive; the step is claimed again under a new run.",
            ),
        )
        .await;
    };
    let decide_with = Arc::clone(shared);
    let basis = view.basis.clone();
    let context = step_context(shared, view, step, run_id);
    let child = step.child.clone();
    let read_stop = detach::at_boundary(step, cleanup(view, step));
    let id = run_id.to_owned();
    let yields = places.yields(run_id);
    let (outcome, prepared, for_place) = shared
        .with_store(move |store| {
            // Read in the hold on the store, so a deadline due while the step waited for it is
            // one the transaction sees.
            let clock = decide_with.clock.flow_clock();
            let at = clock.wall_ms;
            let mut prepared = None;
            let mut for_place = false;
            let outcome = store.dispatch_step(
                &id,
                at,
                |facts: &StepDispatchFacts| {
                    let (decision, decided) = decide_step(
                        &decide_with,
                        facts,
                        &basis,
                        (context.as_ref(), read_stop),
                        &child,
                        &bound,
                        &clock,
                    );
                    // A run that passed every other check waits last for a place, when it takes
                    // one: while the running limit is reached, or while a run recorded before it
                    // waits for one.
                    if matches!(decision, StepDispatchDecision::Dispatch(_))
                        && decided.as_ref().is_some_and(takes_place)
                    {
                        if yields || facts.boundary.running >= decide_with.run_places() {
                            for_place = true;
                            return StepDispatchDecision::Wait;
                        }
                        // A client that used all its places leaves other principals
                        // and schedules free to take the next global place.
                        if executor::client_places(&decide_with, &facts.boundary)
                            .is_some_and(|(used, cap)| used >= cap)
                        {
                            return StepDispatchDecision::Wait;
                        }
                    }
                    prepared = decided.map(|p| (p, bound.clone()));
                    decision
                },
                &mut never,
            );
            if matches!(
                outcome,
                Ok(DispatchOutcome::Refused | DispatchOutcome::Cancelled)
            ) {
                executor::notify_ended(&decide_with, store, &id);
            }
            if matches!(outcome, Ok(DispatchOutcome::Dispatched)) {
                decide_with
                    .stops
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id.clone(), watch::channel(false).0);
            }
            let prepared =
                prepared.map(|(p, bound)| (executor::stop_grace(&decide_with, &p), p, bound));
            outcome
                .map(|outcome| (outcome, prepared, for_place))
                .map_err(|e| e.to_string())
        })
        .await??;
    if outcome == DispatchOutcome::Waiting && for_place {
        places.waits(run_id);
    }
    match (outcome, prepared) {
        (DispatchOutcome::Dispatched, Some((stop_grace, prepared, bound))) => {
            tokio::spawn(executor::execute(
                Arc::clone(shared),
                run_id.to_owned(),
                prepared,
                bound,
                stop_grace,
            ));
            Ok(true)
        }
        (DispatchOutcome::Waiting | DispatchOutcome::NotQueued, _) => Ok(false),
        _ => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(run_id);
            Ok(true)
        }
    }
}

/// Refuses a step run in `queued` at its boundary with `error`, its pending confirmation
/// invalidated, by the `step.dispatch` transaction, answering whether the run was still queued.
async fn refuse_at_boundary(
    shared: &Arc<Shared>,
    run_id: &str,
    error: Box<ProtocolError>,
) -> Result<bool, String> {
    let id = run_id.to_owned();
    let at = shared.now_ms();
    let outcome = shared
        .with_store(move |store| {
            store.dispatch_step(
                &id,
                at,
                |_| StepDispatchDecision::Refuse {
                    error_json: serde_json::to_string(&error).unwrap_or_default(),
                    confirmation: ConfirmationState::Invalidated,
                    stopped_by: None,
                },
                &mut never,
            )
        })
        .await?
        .map_err(|e| e.to_string())?;
    Ok(outcome != DispatchOutcome::NotQueued)
}

/// Whether the prepared step run takes a place in the running limit: a service's run takes none,
/// so it never waits for one, and the work steps of its scope do (`spec/policy/flows.md`,
/// conflicts and `exclusive`).
fn takes_place(prepared: &Prepared) -> bool {
    !prepared
        .version_2
        .as_ref()
        .is_some_and(|version_2| version_2.service.is_some())
}

/// Decides a step run's boundary from the facts its transaction read, all but its wait for a
/// place under the running limit, which [`dispatch_step`] decides last.
fn decide_step(
    shared: &Shared,
    facts: &StepDispatchFacts,
    basis: &FlowBasis,
    (context, read_stop): (Option<&StepContext>, StopReading),
    child: &str,
    bound: &Bound,
    clock: &FlowClock,
) -> (StepDispatchDecision, Option<Prepared>) {
    // A drain answered while the pass was under way leaves the run queued (`executor::decide`).
    if shared.is_draining() {
        return (StepDispatchDecision::Wait, None);
    }
    let mut basis = basis.clone();
    basis.chain_head = facts.caller.flow_chain_head;
    let stopped = read_stop(
        &basis,
        &facts.caller.flow_run,
        facts.caller.flow.as_ref(),
        &facts.boundary.records,
        facts.boundary.integrity,
        clock,
    );
    let refuse = |error: Box<ProtocolError>| StepDispatchDecision::Refuse {
        error_json: serde_json::to_string(&error).unwrap_or_default(),
        confirmation: ConfirmationState::Invalidated,
        stopped_by: None,
    };
    let catalogue = shared.catalogue();
    let Some(entry) = child_entry(&catalogue, child) else {
        return (
            refuse(error::simple(
                "command_not_found",
                "The step\u{2019}s command is not in the catalogue.",
            )),
            None,
        );
    };
    let Some(context) = context else {
        // In lockdown the chain gives none of what the step was approved under, and the
        // integrity gate, which comes before every gate that reads it, refuses first.
        let error = gates::integrity(facts.boundary.integrity)
            .err()
            .unwrap_or_else(gates::child_changed);
        return (refuse(error), None);
    };
    let prepared = match step_gates(
        shared,
        &entry,
        context,
        &facts.boundary.records,
        facts.boundary.integrity,
        &facts.boundary.profiles,
        bound,
        &facts.boundary.active_runs,
        None,
        stopped,
        executor::unapproved(
            shared,
            &facts.boundary.exported,
            &facts.boundary.keyed,
            &facts.boundary.declined,
        ),
    ) {
        Ok(prepared) => prepared,
        Err(error)
            if gates::gate_of(&error.code).as_deref() == Some("caller") && stopped.is_some() =>
        {
            let stop = stopped.unwrap_or(StoppedBy::FlowStopped);
            let later_attempt = facts.boundary.run.state == "running";
            let deadline_unrecorded = facts.caller.flow_run.state == "running"
                && facts
                    .caller
                    .flow
                    .as_ref()
                    .is_some_and(|flow| flow.deadline_stopped_at.is_none());
            return (
                at_caller_stop(stop, later_attempt, deadline_unrecorded),
                None,
            );
        }
        Err(error) => return (refuse(error), None),
    };
    // The invocation gate: a covering grant or scope, or the person's confirmation of this run,
    // used in this transaction.
    let confirmation_id = if prepared.covered {
        None
    } else {
        match gates::confirmation(
            facts.boundary.confirmation.as_ref(),
            &facts.boundary.run.run_id,
            &prepared.fingerprint,
            clock.wall_ms,
        ) {
            Ok(id) => Some(id),
            Err(refusal) => {
                return (
                    StepDispatchDecision::Refuse {
                        error_json: serde_json::to_string(&refusal.error).unwrap_or_default(),
                        confirmation: refusal.end,
                        stopped_by: None,
                    },
                    None,
                );
            }
        }
    };
    // A step run waits behind a run of its command outside its flow run, rather than being
    // refused with `already_running`.
    let ahead = runs_waited_for(
        &facts.boundary.records,
        child,
        &facts.boundary.active_runs,
        &facts.caller.beside,
    );
    if !ahead.is_empty() {
        return (StepDispatchDecision::Wait, None);
    }
    // And behind any other run holding one of its `exclusive` names, from any surface, of its own
    // command and its own flow's step runs included.
    if !exclusive::holders(&context.exclusive, &facts.boundary.others_ahead).is_empty() {
        return (StepDispatchDecision::Wait, None);
    }
    let dispatch = Dispatch {
        fingerprint: prepared.fingerprint.clone(),
        decided_at: clock.wall_ms,
        basis_json: serde_json::to_string(&prepared.invocation.basis).unwrap_or_default(),
        confirmation_id,
        invocation_json: serde_json::to_string(&prepared.invocation).unwrap_or_default(),
    };
    (StepDispatchDecision::Dispatch(dispatch), Some(prepared))
}

/// What a step run the caller gate refused for `stop`, a stop of its flow, records at its boundary
/// (`spec/storage/transactions.md`, step.dispatch): cancelled before dispatch with the stop,
/// `flow_deadline` for the deadline and `flow_stopped` for any other. A poll's later attempt,
/// whose run is `running` since its first dispatch, instead waits in `queued` while the deadline
/// is one the coordinator of its flow, still `running`, has yet to record, its own or a flow's
/// above it, whose commit writes it on the flow's own row. The clock read in the step's own
/// transaction can find that deadline due after [`turn_of`], or the coordinator's own move, found
/// it not; the coordinator's next evaluation of the flow, in this pass or the next, records it by
/// `flow.deadline`, which ends the run `timed_out` as a run that dispatched.
fn at_caller_stop(
    stop: StoppedBy,
    later_attempt: bool,
    deadline_unrecorded: bool,
) -> StepDispatchDecision {
    let by = if stop == StoppedBy::FlowDeadline {
        if later_attempt && deadline_unrecorded {
            return StepDispatchDecision::Wait;
        }
        StoppedBy::FlowDeadline
    } else {
        StoppedBy::FlowStopped
    };
    StepDispatchDecision::Cancel {
        stopped_by: Some(by),
    }
}

/// The flows running now, and the flow of every step run with a pending confirmation, a
/// detached run's that ended included, whether the run waits for the person or, confirmed,
/// waits in `queued`, each as one evaluation reads it, read in the hold on the store the expire
/// transaction then takes, so every step run that transaction judges is prepared again from what
/// its flow's rows say then.
#[derive(Default)]
pub(crate) struct RunningFlows(Vec<View>);

impl RunningFlows {
    pub(crate) fn read(shared: &Shared, store: &Store) -> Result<Self, StoreError> {
        let mut views = Vec::new();
        for flow_run_id in store.running_flows()? {
            if let Some(view) = read_view(shared, store, &flow_run_id)? {
                views.push(view);
            }
        }
        for flow_run_id in store.flows_with_pending_confirmation()? {
            if views.iter().any(|view| view.run.run_id == flow_run_id) {
                continue;
            }
            if let Some(view) = read_view_any(shared, store, &flow_run_id)? {
                views.push(view);
            }
        }
        Ok(Self(views))
    }

    /// The flow whose step run this is, with the step run's parentage row.
    fn of(&self, run_id: &str) -> Option<(&View, &StepRunRow)> {
        self.0.iter().find_map(|view| {
            view.step_runs
                .iter()
                .find(|step_run| step_run.run_id == run_id)
                .map(|step_run| (view, step_run))
        })
    }
}

/// A step run waiting for the person, prepared again from current state.
pub(crate) enum StepStanding {
    /// Its gates hold: the invocation prepared now, its inputs, and the step it runs for.
    Prepared {
        prepared: Box<Prepared>,
        bound: Bound,
        step: Instance,
    },
    /// A sub-flow's run whose boundary's gates hold: the sub-flow's invocation prepared now, its
    /// inputs, and the step it runs for.
    PreparedFlow {
        prepared: Box<FlowPrepared>,
        bound: BoundVersion2,
        step: Instance,
    },
    /// Its flow stopped, so the flow-run caller gate cancels it before its boundary.
    Stopped(StoppedBy),
    /// Another gate refuses it, or what it was prepared from is gone.
    Refused,
}

/// Prepares a step run waiting for the person again, as its boundary would from the facts read
/// now: its flow's rows from `flows`, the chain and the profiles from the transaction.
pub(crate) fn prepare_step(
    shared: &Shared,
    flows: &RunningFlows,
    run: &RunRow,
    records: &[ChainRecord],
    integrity: Integrity,
    profiles: &[overcoil_store::profiles::ProfileRow],
    unapproved: Option<crate::unapproved::Unapproved<'_>>,
) -> StepStanding {
    // A flow no longer running has stopped; its coordinator settles what is left of it. A
    // detached run needs nothing of its flow once it was handed off.
    let Some((view, step_run)) = flows
        .of(&run.run_id)
        .filter(|(view, step_run)| view.run.state == "running" || step_run.detached())
    else {
        return StepStanding::Stopped(StoppedBy::FlowStopped);
    };
    let Some(step) = view
        .plan
        .as_ref()
        .and_then(|plan| plan.steps.iter().find(|s| s.name == step_run.instance.step))
    else {
        return StepStanding::Stopped(StoppedBy::FlowStopped);
    };
    if step.sub_flow {
        let clock = shared.clock.flow_clock();
        return match sub_flows::prepare(
            shared,
            view,
            step,
            &run.run_id,
            records,
            integrity,
            profiles,
            &clock,
            unapproved,
        ) {
            Ok((prepared, bound)) => StepStanding::PreparedFlow {
                prepared: Box::new(prepared),
                bound,
                step: step_run.instance.clone(),
            },
            Err(Some(by)) => StepStanding::Stopped(by),
            Err(None) => StepStanding::Refused,
        };
    }
    let catalogue = shared.catalogue();
    let (Some(bound), Some(entry), Some(context)) = (
        executor::held_bound(shared, &run.run_id),
        child_entry(&catalogue, &step.child),
        step_context(shared, view, step, &run.run_id),
    ) else {
        return StepStanding::Refused;
    };
    let clock = shared.clock.flow_clock();
    let stopped = detach::at_boundary(step, cleanup(view, step))(
        &view.basis,
        &view.run,
        Some(&view.flow),
        records,
        integrity,
        &clock,
    );
    match step_gates(
        shared,
        &entry,
        &context,
        records,
        integrity,
        profiles,
        &bound,
        &[],
        None,
        stopped,
        unapproved,
    ) {
        Ok(prepared) => StepStanding::Prepared {
            prepared: Box::new(prepared),
            bound,
            step: step_run.instance.clone(),
        },
        // As at the step's boundary: the caller gate cancels the run only for its flow's stop.
        Err(error)
            if gates::gate_of(&error.code).as_deref() == Some("caller") && stopped.is_some() =>
        {
            StepStanding::Stopped(match stopped {
                Some(StoppedBy::FlowDeadline) => StoppedBy::FlowDeadline,
                _ => StoppedBy::FlowStopped,
            })
        }
        Err(_) => StepStanding::Refused,
    }
}

/// A flow's own run waiting for the person, prepared again from current state.
pub(crate) enum FlowStanding {
    /// Its boundary's gates hold: the flow's invocation prepared now, and its inputs.
    Prepared {
        prepared: Box<FlowPrepared>,
        bound: BoundVersion2,
    },
    /// The caller gate cancels it: its requester's enrollment is no longer current.
    Cancel,
    /// Another gate refuses it.
    Refused,
}

/// Prepares a flow's own run waiting for the person again, as its boundary would from the facts
/// read now. Without the inputs its request bound, which no restart keeps, nothing can be
/// prepared, so it is refused.
pub(crate) fn prepare_flow(
    shared: &Shared,
    run: &RunRow,
    records: &[ChainRecord],
    integrity: Integrity,
    profiles: &[overcoil_store::profiles::ProfileRow],
    unapproved: Option<crate::unapproved::Unapproved<'_>>,
) -> FlowStanding {
    let Some(bound) = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&run.run_id)
        .cloned()
    else {
        return FlowStanding::Refused;
    };
    let catalogue = shared.catalogue();
    let composition = Composition::from_catalogue(&catalogue);
    let Some(entry) = flow_entry(&catalogue, &run.command_id) else {
        return FlowStanding::Refused;
    };
    let principal_id = run.requester().unwrap_or_default();
    let facts = FlowFacts {
        entry,
        catalogue: &catalogue,
        composition: &composition,
        records,
        integrity,
        profiles,
        principal_id,
        schedule_id: run.schedule_id.as_deref(),
        inputs: &bound,
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        full_disk_access: shared.access.check(),
        captured_digest: Some(&run.executable_digest),
        step: None,
        unattended: run.schedule_id.is_some(),
        basis: executor::held_basis(shared, &run.run_id),
        unapproved,
    };
    match boundary::evaluate(&facts) {
        Ok(prepared) => FlowStanding::Prepared {
            prepared: Box::new(prepared),
            bound,
        },
        Err(error) if gates::cancels_at_boundary(&error, records, principal_id) => {
            FlowStanding::Cancel
        }
        Err(_) => FlowStanding::Refused,
    }
}

/// Drops the inputs held for flows' runs that ended before their boundary.
pub(crate) fn forget_inputs(shared: &Shared, run_ids: &[&str]) {
    let mut held = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for run_id in run_ids {
        held.remove(*run_id);
    }
}

/// The plan of a flow's run and of each sub-flow running under it at any depth, by run ID, read
/// from the revision each one's boundary captured; a plan that can't be read back is read as one
/// with no step.
fn plans_under(store: &Store, flow_run_id: &str) -> Result<HashMap<String, Plan>, StoreError> {
    let mut plans = HashMap::new();
    let mut next = vec![flow_run_id.to_owned()];
    while let Some(id) = next.pop() {
        if plans.contains_key(&id) {
            continue;
        }
        for step_run in store.flow_step_runs(&id)? {
            if !step_run.detached()
                && store.flow_run(&step_run.run_id)?.is_some()
                && store
                    .run(&step_run.run_id)?
                    .is_some_and(|run| run.state == "running")
            {
                next.push(step_run.run_id);
            }
        }
        let plan = attempts::plan_of(store, &id)?.unwrap_or_default();
        plans.insert(id, plan);
    }
    Ok(plans)
}

/// The `flow.deadline` transaction once the flow's deadline is due on its clock, the rows that
/// hold others named from the plans of the flow and its sub-flows, then the stop of each step run
/// past its boundary, which finishes `timed_out`.
async fn stop_at_deadline(
    shared: &Arc<Shared>,
    flow_run_id: &str,
    clock: FlowClock,
) -> Result<bool, String> {
    let id = flow_run_id.to_owned();
    let outcome = shared
        .with_store(move |store| {
            let plans = plans_under(store, &id)?;
            let unread = Plan::default();
            let plan_of = |instance: &Instance| plans.get(&instance.flow_run_id).unwrap_or(&unread);
            let mut enclosing =
                |instance: &Instance| control::enclosing_rows(plan_of(instance), instance);
            let mut service = |instance: &Instance| {
                plan_of(instance)
                    .step(&instance.step)
                    .is_some_and(|step| step.kind == PlanKind::Service)
            };
            store.stop_flow_at_deadline(&id, &clock, &mut enclosing, &mut service, &mut never)
        })
        .await?
        .map_err(|e| e.to_string())?;
    match outcome {
        DeadlineOutcome::Stopped { stopping } => {
            stop_runs(shared, &stopping);
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Asks the executor to stop each run past its boundary, as a cancellation does.
pub(crate) fn stop_runs(shared: &Shared, run_ids: &[String]) {
    let stops = shared.stops.lock().unwrap_or_else(PoisonError::into_inner);
    for run_id in run_ids {
        if let Some(stop) = stops.get(run_id) {
            stop.send_replace(true);
        }
    }
}

/// The stops that committed while the flow ran, as its state reads them.
fn stops_of(view: &View, stopped: Option<StoppedBy>) -> Vec<Stop> {
    let mut stops = Vec::new();
    if view.flow.deadline_stopped_at.is_some() {
        stops.push(Stop::Deadline);
    }
    if stopped.is_some_and(|by| by != StoppedBy::FlowDeadline) {
        stops.push(Stop::Other);
    }
    stops
}

/// What composing reads of every step run of the view.
fn run_facts(store: &Store, runs: &HashMap<String, RunRow>) -> HashMap<String, compose::RunFacts> {
    runs.values()
        .map(|run| {
            let stored = store.run_result(&run.run_id).ok().flatten();
            // A sub-flow's run reports its flow result, which no result file holds.
            let result = stored.and_then(|row| {
                if run.flow {
                    row.result_json
                        .as_deref()
                        .and_then(|json| {
                            serde_json::from_str::<overcoil_engine::flow_result::FlowResult>(json)
                                .ok()
                        })
                        .as_ref()
                        .map(compose::Report::from)
                } else {
                    crate::results::stored(&row)
                        .0
                        .as_ref()
                        .map(compose::Report::from)
                }
            });
            (
                run.run_id.clone(),
                compose::RunFacts {
                    state: run.state.clone(),
                    result_status: run.result_status.clone(),
                    inputs_json: run.inputs_json.clone(),
                    result,
                },
            )
        })
        .collect()
}

/// The `flow.settle` transaction once every step settled: the flow's state and its composed
/// result, every artifact of its step runs removed, and then its scratch folder.
async fn settle(
    shared: &Arc<Shared>,
    view: &View,
    plan: &Plan,
    stopped: Option<StoppedBy>,
    clock: FlowClock,
    played: HashMap<String, compose::RunFacts>,
) -> Result<bool, String> {
    let stops = stops_of(view, stopped);
    let instances = view.instances.clone();
    let step_runs = view.step_runs.clone();
    let captured = view.captured.clone();
    let id = view.run.run_id.clone();
    let plan = plan.clone();
    let held = Arc::clone(shared);
    let runs: Vec<String> = view.runs.keys().cloned().collect();
    let flow_case = play::is_flow_case(&view.run);
    let outcome = shared
        .with_store(move |store| {
            let view_runs: HashMap<String, RunRow> = runs
                .iter()
                .filter_map(|run_id| store.run(run_id).ok().flatten())
                .map(|run| (run.run_id.clone(), run))
                .collect();
            let mut facts = run_facts(store, &view_runs);
            facts.extend(played);
            let offered =
                person::offered_inputs(store, &id, &captured).map_err(|e| e.to_string())?;
            let mut composed =
                compose::compose(&plan, &instances, &step_runs, &facts, &offered, &stops);
            // A flow case's played runs left no artifact for `keep` to keep.
            if flow_case {
                composed.kept.clear();
            }
            let state = state_of(&composed);
            // A sub-flow's step in its parent fails as a step run's does: its state other than
            // `succeeded`, or its task status `failed` (`spec/results/flows.md`).
            let failed =
                state != "succeeded" || composed.result_status.as_deref() == Some("failed");
            let outcome = store.settle_flow(
                &id,
                &FlowEnd {
                    state,
                    composed,
                    parent: StepNext::Settle { failed },
                },
                &clock,
                &mut never,
            );
            if let Ok(FlowSettleOutcome::Ended { removed, .. }) = &outcome {
                let marked: Vec<MarkedArtifact> = removed
                    .iter()
                    .map(|artifact| MarkedArtifact {
                        run_id: artifact.run_id.clone(),
                        path: artifact.path.clone(),
                    })
                    .collect();
                if let Err(error) =
                    crate::artifacts::delete_marked(store, &held.paths.runs, &marked)
                {
                    eprintln!(
                        "overcoil-runtime: removing the artifacts of flow {id} failed: {error}"
                    );
                }
                executor::notify_ended(&held, store, &id);
            }
            outcome.map_err(|e| e.to_string())
        })
        .await??;
    if matches!(outcome, FlowSettleOutcome::Ended { .. }) {
        // A sub-flow's run that ended before its boundary held its inputs until now; a detached
        // flow's are its own, which it holds while it waits for its boundary.
        let step_runs: Vec<&str> = view
            .step_runs
            .iter()
            .filter(|run| !run.detached())
            .map(|run| run.run_id.as_str())
            .collect();
        forget_inputs(shared, &step_runs);
        let sub_flow = view.basis.requester.attached_parent().is_some();
        ended(shared, &view.run.run_id, !sub_flow);
        if sub_flow {
            // Its parent's coordinator moves on from the step this settled.
            shared.executor.notify_one();
        }
        return Ok(true);
    }
    Ok(false)
}

/// The state a composed flow result names.
fn state_of(composed: &ComposedFlow) -> String {
    serde_json::from_str::<Value>(&composed.result_json)
        .ok()
        .and_then(|result| {
            result
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "cancelled".to_owned())
}

/// Once a flow's run ended: its held inputs are dropped, and the scratch folder it owns removed,
/// since every step run of it ended when its instance settled. A sub-flow owns none.
fn ended(shared: &Shared, flow_run_id: &str, owns_scratch: bool) {
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(flow_run_id);
    if owns_scratch
        && let Some(folder) = scratch::folder(&shared.paths.support, flow_run_id)
        && let Err(error) = scratch::remove(&folder)
    {
        eprintln!(
            "overcoil-runtime: removing the scratch folder of flow {flow_run_id} failed: {error}"
        );
    }
}

/// A flow whose captured source can't be read back: its runs in flight are cancelled, its pending
/// instances settle as stopped, and it ends `cancelled` once they have.
async fn end_unreadable(
    shared: &Arc<Shared>,
    view: &View,
    clock: FlowClock,
) -> Result<bool, String> {
    let plan = Plan {
        steps: view
            .instances
            .iter()
            .filter(|row| row.instance.items.is_empty())
            .map(|row| PlanStep::new(&row.instance.step, ""))
            .collect(),
        ..Plan::default()
    };
    if view.run.cancel_requested_at.is_none() {
        let id = view.run.run_id.clone();
        let at = clock.wall_ms;
        let outcome = shared
            .with_store(move |store| store.cancel_flow(&id, None, None, at, &mut never))
            .await?
            .map_err(|e| e.to_string())?;
        if let FlowCancelOutcome::Cancelled { step_runs, .. } = outcome {
            let live: Vec<String> = step_runs
                .into_iter()
                .filter(|run| !run.ended)
                .map(|run| run.run_id)
                .collect();
            stop_runs(shared, &live);
        }
        return Ok(true);
    }
    let waiting: Vec<(Instance, Settlement)> = view
        .instances
        .iter()
        .filter(|row| matches!(row.lane, Lane::Pending | Lane::Parked))
        .map(|row| {
            (
                row.instance.clone(),
                Settlement::Skipped(SkipReason::FlowStopped),
            )
        })
        .collect();
    if !waiting.is_empty() {
        let id = view.run.run_id.clone();
        let at = clock.wall_ms;
        shared
            .with_store(move |store| store.settle_steps(&id, &waiting, &[], &[], at, &mut never))
            .await?
            .map_err(|e| e.to_string())?;
        return Ok(true);
    }
    if view.instances.iter().any(|row| row.lane == Lane::Active) {
        return Ok(false);
    }
    settle(
        shared,
        view,
        &plan,
        Some(StoppedBy::FlowStopped),
        clock,
        HashMap::new(),
    )
    .await
}

/// What composing a flow's end at recovery reads of it, taken before the recover transaction
/// settles its step runs; the states those runs are left in come from the transaction itself
/// (`EndingFlow::runs`).
struct BeforeRecovery {
    plan: Plan,
    runs: HashMap<String, compose::RunFacts>,
    offered: compose::Offered,
}

/// The recover transaction with the flows' part (`spec/storage/transactions.md`, recover): a
/// flow whose step run this recovery ended `interrupted_unknown` ends composed from its rows,
/// each step run in the state the recovery leaves it in, and the rows its plan says hold others
/// settled from what they hold; every other running flow is left
/// running for the coordinator to resume. Then the scratch folder of every flow that is no
/// longer running is removed.
pub(crate) fn recover(
    store: &mut Store,
    support: &std::path::Path,
    now_ms: i64,
    clock: FlowClock,
) -> Result<runs::Recovered, StoreError> {
    let mut before: HashMap<String, BeforeRecovery> = HashMap::new();
    for flow_run_id in store.running_flows()? {
        let Some(run) = store.run(&flow_run_id)? else {
            continue;
        };
        let Some(recorded) = store.dispatch_record(&flow_run_id)? else {
            continue;
        };
        let plan = store
            .revision_source(
                &run.command_id,
                &recorded.invocation.command.full_file_revision,
            )?
            .flatten()
            .and_then(|bytes| parse_plan(&bytes))
            .map(|(plan, _)| plan)
            .unwrap_or_default();
        let mut runs = HashMap::new();
        for step_run in store.flow_step_runs(&flow_run_id)? {
            if let Some(row) = store.run(&step_run.run_id)? {
                runs.insert(row.run_id.clone(), row);
            }
        }
        let offered = person::offered_inputs(
            store,
            &flow_run_id,
            &captured_sources(&Reads::new(store), &flow_run_id)?,
        )?;
        before.insert(
            flow_run_id,
            BeforeRecovery {
                plan,
                runs: run_facts(store, &runs),
                offered,
            },
        );
    }
    let mut compose_end = |ending: &EndingFlow| {
        let stop = if ending.state == "timed_out" {
            Stop::Deadline
        } else {
            Stop::UnknownOutcome
        };
        let empty = BeforeRecovery {
            plan: Plan::default(),
            runs: HashMap::new(),
            offered: compose::Offered::new(),
        };
        let known = before.get(&ending.run.run_id).unwrap_or(&empty);
        // Each step run in the state this recovery left it in, with what it recorded before.
        let mut runs = known.runs.clone();
        for row in &ending.runs {
            if let Some(facts) = runs.get_mut(&row.run_id) {
                facts.state.clone_from(&row.state);
            }
        }
        compose::compose(
            &known.plan,
            &ending.instances,
            &ending.step_runs,
            &runs,
            &known.offered,
            &[stop],
        )
    };
    let unread = Plan::default();
    let mut enclosing = |instance: &Instance| {
        let plan = before
            .get(&instance.flow_run_id)
            .map_or(&unread, |known| &known.plan);
        control::enclosing_rows(plan, instance)
    };
    let mut service = |instance: &Instance| {
        before.get(&instance.flow_run_id).is_some_and(|known| {
            known
                .plan
                .step(&instance.step)
                .is_some_and(|step| step.kind == PlanKind::Service)
        })
    };
    let mut flows = FlowRecovery {
        clock,
        enclosing: &mut enclosing,
        service: &mut service,
        compose: &mut compose_end,
    };
    let recovered = store.recover_with(now_ms, Some(&mut flows), &mut |_| false)?;
    let still = store.running_flows()?;
    if let Err(error) = scratch::sweep(support, &|run_id| still.iter().any(|id| id == run_id)) {
        eprintln!("overcoil-runtime: removing the scratch folders of ended flows failed: {error}");
    }
    Ok(recovered)
}

/// What a cancellation routed through `flow.cancel` did to the run it named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoutedCancel {
    pub row: RunRow,
    /// Whether the run already had a cancellation recorded.
    pub already: bool,
    /// Whether the run ended in the commit, before its boundary.
    pub before_dispatch: bool,
}

/// `run.cancel` of a flow's run past its boundary, or of a step run that isn't detached, which
/// `flow.cancel` decides (`spec/storage/transactions.md`, flow.cancel): the flow's run with
/// every step run of it, or the one step's runs. Each run past its boundary is then asked to
/// stop. None for any other run, which the run's own cancel transaction decides.
pub(crate) fn cancel(
    shared: &Shared,
    store: &mut Store,
    run_id: &str,
    principal_id: &str,
    at: i64,
) -> Result<Option<RoutedCancel>, StoreError> {
    let flow_running = store
        .flow_run(run_id)?
        .is_some()
        .then(|| store.run(run_id))
        .transpose()?
        .flatten()
        .is_some_and(|row| row.state == "running");
    let outcome = if flow_running {
        store.cancel_flow(run_id, None, Some(principal_id), at, &mut never)?
    } else {
        match store.step_parent(run_id)? {
            Some(step) if !step.detached() => {
                let parent = step.instance.flow_run_id.clone();
                store.cancel_flow(
                    &parent,
                    Some(std::slice::from_ref(&step.instance)),
                    Some(principal_id),
                    at,
                    &mut never,
                )?
            }
            _ => return Ok(None),
        }
    };
    let FlowCancelOutcome::Cancelled {
        flow_already_requested,
        step_runs,
        already_requested,
    } = outcome
    else {
        return Ok(None);
    };
    let live: Vec<String> = step_runs
        .iter()
        .filter(|run| !run.ended)
        .map(|run| run.run_id.clone())
        .collect();
    stop_runs(shared, &live);
    for run in step_runs.iter().filter(|run| run.ended) {
        shared
            .preparations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run.run_id);
        executor::notify_ended(shared, store, &run.run_id);
    }
    shared.executor.notify_one();
    let Some(row) = store.run(run_id)? else {
        return Ok(None);
    };
    let (already, before_dispatch) = match flow_already_requested {
        Some(already) => (already, false),
        None => (
            already_requested.iter().any(|id| id == run_id),
            step_runs
                .iter()
                .any(|run| run.run_id == run_id && run.ended),
        ),
    };
    Ok(Some(RoutedCancel {
        row,
        already,
        before_dispatch,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_whose_inputs_dont_bind_is_skipped_or_refused() {
        assert_eq!(unbound(&StepInputs::Bound(Bound::new())), None);
        assert_eq!(
            unbound(&StepInputs::Unavailable),
            Some(Settlement::Skipped(SkipReason::InputUnavailable))
        );
        assert_eq!(
            unbound(&StepInputs::Invalid(
                overcoil_engine::bind::BindError::Invalid {
                    name: "word".to_owned(),
                    constraint: "max_length".to_owned(),
                }
            )),
            Some(Settlement::Refused(RefusalReason::InvalidBinding))
        );
    }

    #[test]
    fn a_polls_later_attempt_waits_for_its_coordinator_to_record_the_deadline() {
        let cancel = |by| StepDispatchDecision::Cancel {
            stopped_by: Some(by),
        };
        // A poll's later attempt, its run `running`, waits for the coordinator to record a
        // deadline due on the step's own reading of the clock, whose transaction ends the run
        // `timed_out`.
        assert_eq!(
            at_caller_stop(StoppedBy::FlowDeadline, true, true),
            StepDispatchDecision::Wait
        );
        // A first attempt, or any step run that never dispatched, is cancelled before dispatch,
        // and so is a later attempt once the deadline committed, which never waits on it again.
        for (later_attempt, deadline_unrecorded) in [(false, true), (false, false), (true, false)] {
            assert_eq!(
                at_caller_stop(StoppedBy::FlowDeadline, later_attempt, deadline_unrecorded),
                cancel(StoppedBy::FlowDeadline),
                "{later_attempt} {deadline_unrecorded}"
            );
        }
        // Every other stop is recorded as `flow_stopped`, a later attempt's included.
        for stop in [StoppedBy::FlowStopped, StoppedBy::Cancellation] {
            for later_attempt in [false, true] {
                assert_eq!(
                    at_caller_stop(stop, later_attempt, true),
                    cancel(StoppedBy::FlowStopped),
                    "{stop:?} {later_attempt}"
                );
            }
        }
    }

    #[test]
    fn a_skip_step_settles_skipped_only_in_an_unattended_flow_run() {
        assert_eq!(
            settled_by_person(Some(Person::Skip), true),
            Some(Settlement::Skipped(SkipReason::Unattended))
        );
        for (person, unattended) in [
            (Some(Person::Skip), false),
            (Some(Person::Offer), true),
            (Some(Person::Wait), false),
            (None, true),
        ] {
            assert_eq!(settled_by_person(person, unattended), None, "{person:?}");
        }
    }

    #[test]
    fn an_uncovered_step_asks_the_person_unless_its_flow_is_unattended() {
        assert_eq!(at_claim(true, false), AtClaim::Queue);
        assert_eq!(at_claim(true, true), AtClaim::Queue);
        assert_eq!(at_claim(false, false), AtClaim::Ask);
        assert_eq!(at_claim(false, true), AtClaim::Refuse);
    }

    #[test]
    fn a_confirmation_binds_the_preparation_for_its_lifetime() {
        let raised = raise(
            "cfm_1".to_owned(),
            "f",
            Policy::ConfirmTarget,
            Some(&Target::Label {
                text: "production".to_owned(),
            }),
            1_000,
            crate::ops::CONFIRMATION_LIFETIME_MS,
        );
        assert_eq!(raised.policy, ConfirmationPolicy::ConfirmTarget);
        assert_eq!(raised.fingerprint, "f");
        assert_eq!(
            raised.expires_at,
            1_000 + crate::ops::CONFIRMATION_LIFETIME_MS
        );
        assert_eq!(
            serde_json::from_str::<Value>(&raised.target_json).unwrap(),
            json!({"kind": "label", "text": "production"})
        );
        let plain = raise(
            "cfm_2".to_owned(),
            "f",
            Policy::Confirm,
            None,
            1_000,
            crate::ops::CONFIRMATION_LIFETIME_MS,
        );
        assert_eq!(plain.policy, ConfirmationPolicy::Confirm);
        assert_eq!(plain.target_json, "null");
    }

    #[test]
    fn a_flow_wake_is_as_far_after_the_wall_reading_as_after_the_continuous_one() {
        let clock = FlowClock {
            boot: "boot".to_owned(),
            continuous_ms: 60_000,
            wall_ms: 1_000_000,
        };
        assert_eq!(wall_instant(&clock, 65_000), 1_005_000);
        assert_eq!(wall_instant(&clock, 60_001), 1_000_001);
    }
}
