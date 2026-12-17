//! Sub-flows (`ARCHITECTURE.md` §3.10, §4.9; `spec/policy/flows.md`, terms): a `flow` step runs its
//! child as a flow's run of its own under the flow's run, which is a step run of its parent and a
//! flow's run of its own, and passes both readings.
//!
//! - **Its claim** is the parent's `step.claim`, with the run recorded as a flow's run and the
//!   inputs the step binds held as the sub-flow's own, as a flow's request holds them: every gate
//!   of the sub-flow's boundary decides it, with the flow-run caller in place of a principal.
//! - **Its boundary** is `flow.dispatch` for the sub-flow's run, from the facts that transaction
//!   reads of the parent: the source the parent's boundary captured, the generation it pinned and
//!   the step's grant, what stopped the parent, and the current source of every child the
//!   sub-flow pins, which it captures. A run of the sub-flow outside the parent's run is waited
//!   behind, as a step run waits behind a run of its command.
//! - **Its run** is evaluated as any flow's, with its parent's flow-run caller as its requester
//!   ([`super::stops::Requester::Parent`]); it owns no scratch folder, so its steps use the folder
//!   of the flow that started it; and its end settles its step in its parent and reports its
//!   outputs there (`spec/storage/transactions.md`, flow.settle).
//!
//! **A detached flow** is the sub-flow a `flow` step with `detach` hands off
//! (`spec/protocol/operations.md`, detached runs). Its claim is the parent's `step.hand_off`,
//! which deduplicates it by its key, offers it over a cap or for `person: offer`, or requests its
//! run and settles the step `handed_off` in the same commit, with the sub-flow's boundary gates
//! deciding the run's state as a claim's do. It reaches its boundary from
//! [`super::detach::dispatch_queued`] whether or not its parent still runs, its caller gate reading
//! nothing of its parent ([`super::detach::handed_off`]), and from then on it runs as a flow of its
//! own: it owns its scratch folder, takes only its requester from its parent, and its end settles
//! nothing in its parent (`spec/results/run-directories.md`, a flow's scratch folder;
//! `spec/policy/flows.md`, the flow-run caller).

use std::sync::{Arc, PoisonError};

use serde_json::json;

use overcoil_catalogue::Composition;
use overcoil_engine::bind::BoundVersion2;
use overcoil_engine::scratch;
use overcoil_format::v2::{Kind, Person};
use overcoil_format::{Document, parse_document};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_store::chain::{ChainRecord, Integrity};
use overcoil_store::flows::{
    ClaimOutcome, FlowClock, FlowDispatchDecision, FlowDispatchFacts, HandOff, HandOffOutcome,
    InstanceRow, NewStepRun, Settlement, StepClaim, StoppedBy, never,
};
use overcoil_store::invocation::ConfirmationState;
use overcoil_store::profiles::ProfileRow;
use overcoil_store::runs::{DispatchOutcome, RequestDecision, RequestFacts};

use super::boundary::{self, FlowFacts, FlowPrepared, SubFlowStep};
use super::inputs::{self, FlowInputs, Products, StepInputs};
use super::plan::PlanStep;
use super::stops::FlowBasis;
use super::{
    AtClaim, ClaimFrom, Claimed, Sources, StepContext, StopReading, Took, View, at_claim,
    child_entry, detach, enclosing_of, flow_dispatch, new_offer, no_confirmation, raise, rejection,
    settle_unbound, step_context, stop_reading, unattended, unbound,
};
use crate::chain::ChainView;
use crate::error;
use crate::executor;
use crate::gates;
use crate::server::Shared;

/// The inputs a `flow` step binds for its sub-flow from the source its parent's boundary
/// captured, as the sub-flow's own; none when that source can't be read as a flow, which the
/// sub-flow's gates then refuse.
pub(super) fn inputs(
    view: &View,
    step: &PlanStep,
    flow_inputs: &FlowInputs,
    products: &Products,
    items: &inputs::Items,
) -> Option<Result<BoundVersion2, StepInputs>> {
    let bytes = view.captured.get(&step.child)?;
    let Some(Document::V2(flow)) = parse_document(bytes).document else {
        return None;
    };
    if flow.kind != Kind::Flow {
        return None;
    }
    let params = flow.frontmatter.params.clone().unwrap_or_default();
    Some(inputs::bind_sub_flow(
        step,
        &params,
        flow_inputs,
        products,
        items,
    ))
}

/// The gates of a sub-flow's boundary from the facts a transaction read: its parent's capture,
/// pin and grant in `context`, what stopped the parent in `stopped`, and its own children's
/// current sources. Whether its grant covers its inputs, or a confirmation must, is the caller's
/// to finish, as for any run.
#[expect(
    clippy::too_many_arguments,
    reason = "the gates read every one of these facts, as boundary::FlowFacts lists them"
)]
pub(super) fn gates_of(
    shared: &Shared,
    child: &str,
    context: Option<&StepContext>,
    records: &[ChainRecord],
    integrity: Integrity,
    profiles: &[ProfileRow],
    bound: &BoundVersion2,
    stopped: Option<StoppedBy>,
    unattended: bool,
    unapproved: Option<crate::unapproved::Unapproved<'_>>,
) -> Result<FlowPrepared, Box<ProtocolError>> {
    let catalogue = shared.catalogue();
    let composition = Composition::from_catalogue(&catalogue);
    let entry = child_entry(&catalogue, child).ok_or_else(|| {
        error::simple(
            "command_not_found",
            "The step\u{2019}s flow is not in the catalogue.",
        )
    })?;
    let context = context.ok_or_else(gates::child_changed)?;
    boundary::evaluate(&FlowFacts {
        entry: &entry,
        catalogue: &catalogue,
        composition: &composition,
        records,
        integrity,
        profiles,
        principal_id: "",
        schedule_id: None,
        inputs: bound,
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        full_disk_access: shared.access.check(),
        captured_digest: None,
        step: Some(SubFlowStep {
            source: &context.source,
            pin: context.step_pin(),
            stopped,
        }),
        unattended,
        unapproved,
    })
}

/// What the flow-run caller gate's refusal records on a step run: its flow's deadline, or any
/// other stop of its flow.
fn stopped_by(stopped: Option<StoppedBy>) -> StoppedBy {
    if stopped == Some(StoppedBy::FlowDeadline) {
        StoppedBy::FlowDeadline
    } else {
        StoppedBy::FlowStopped
    }
}

/// Whether a refusal is the flow-run caller gate's for a stop of the step's flow, which cancels
/// the step run before its boundary rather than rejecting it.
fn cancels(error: &ProtocolError, stopped: Option<StoppedBy>) -> bool {
    gates::gate_of(&error.code).as_deref() == Some("caller") && stopped.is_some()
}

fn queue_full(shared: &Shared) -> Box<ProtocolError> {
    error::error(
        "queue_full",
        "The run queue is full.",
        None,
        json!({"limit": shared.limits.queued}),
    )
}

/// Forgets the inputs held for a sub-flow's run that ended before its boundary.
fn forget(shared: &Shared, run_id: &str) {
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
}

/// The `step.claim` transaction for a pending instance of a `flow` step whose inputs bind, or the
/// `wait.answer` transaction that opens one parked on the person: the sub-flow's run requested as
/// the flow-run caller and recorded as a flow's run, its inputs held as the sub-flow's own, and
/// its boundary's gates applied as a request applies them. One nothing covers, and every one the
/// person opened, waits for the person's confirmation in a flow started by hand and is refused in
/// an unattended one; an instance whose next run can't bind an input a restart lost ends failed.
/// A detached step's instance binds its key too and is handed off by the `step.hand_off`
/// transaction, which settles it in the same commit and is made only while the flow is not
/// stopped.
pub(super) async fn claim(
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
    let bound = match &sources.items {
        Some(items) => inputs(view, step, sources.flow, &sources.products, items),
        None => Some(Err(StepInputs::Unavailable)),
    };
    if had_runs && matches!(bound, Some(Err(StepInputs::Unavailable))) {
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
    if let Some(Err(unbound_inputs)) = &bound
        && let Some(settlement) = unbound(unbound_inputs)
    {
        return settle_unbound(shared, view, instance, settlement, at, from).await;
    }
    // A hand-off's key binds as its inputs do, and settles it the same way when it doesn't.
    let key = match (&step.detach, &sources.items) {
        (Some(handing), Some(items)) => {
            match detach::key_of(handing, sources.flow, &sources.products, items) {
                Ok(key) => Some(key),
                Err(settlement) => {
                    return settle_unbound(shared, view, instance, settlement, at, from).await;
                }
            }
        }
        _ => None,
    };
    // The captured source can't be read back: its gates refuse it with no inputs.
    let bound = match bound {
        Some(Ok(bound)) => bound,
        _ => BoundVersion2::new(),
    };
    let catalogue = shared.catalogue();
    let entry = child_entry(&catalogue, &step.child);
    let captured = view.captured.get(&step.child);
    let document = captured.and_then(|bytes| parse_document(bytes).document);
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
        name: match &document {
            Some(Document::V2(flow)) => flow.frontmatter.name.clone(),
            Some(Document::V1(command)) => command.frontmatter.name.clone(),
            None => String::new(),
        },
        title: match &document {
            Some(Document::V2(flow)) => Some(flow.frontmatter.title.clone()),
            Some(Document::V1(command)) => Some(command.frontmatter.title.clone()),
            None => None,
        },
        requested_at: at,
        full_file_revision: captured
            .map(|bytes| overcoil_format::full_file_revision(bytes))
            .unwrap_or_default(),
        executable_digest: document
            .as_ref()
            .map(Document::executable_digest)
            .unwrap_or_default(),
        schema_digest: document
            .as_ref()
            .map(Document::schema_digest)
            .unwrap_or_default(),
        inputs_json: serde_json::to_string(&gates::masked_inputs(&inputs::as_bound(&bound)))
            .unwrap_or_default(),
        flow: true,
    };
    let claim = StepClaim {
        enclosing: enclosing_of(view, &instance),
        instance,
        run: new_run,
        retry: false,
        poll: false,
    };
    // Over a cap, or for a step with `person: offer`, the hand-off offers the sub-flow with the
    // inputs it bound.
    let hand_off = match (key, &step.detach) {
        (Some(key), Some(handing)) => Some(HandOff {
            claim: claim.clone(),
            dedupe_key: key,
            max_live: Some(u64::from(handing.max_live)),
            max_per_day: Some(u64::from(handing.max_per_day)),
            day_started_at: detach::day_started_at(shared.clock.as_ref(), at),
            person_offer: step.person == Some(Person::Offer),
            offer: new_offer(shared, view, step, &inputs::as_bound(&bound))?,
            now: clock.clone(),
        }),
        _ => None,
    };
    // Held from before the commit, as a flow's request holds its inputs; dropped again when the
    // run doesn't wait for its boundary.
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(run_id.clone(), bound.clone());
    let decide_with = Arc::clone(shared);
    let basis = view.basis.clone();
    let flow_run = view.run.clone();
    let flow = view.flow.clone();
    let context = step_context(shared, view, step, &run_id);
    let child = step.child.clone();
    let read_stop = stop_reading(super::cleanup(view, step));
    let claimed = shared
        .with_store(move |store| {
            let lifetime =
                crate::presence_settings::lifetime_for(&decide_with, store, &child, None);
            // A drain answered since the move began, or before the person's answer reached this
            // hold, records no run, as for a step run (`claim`).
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
                let stopped = stopped_by(facts);
                let decided = gates_of(
                    &decide_with,
                    &child,
                    context.as_ref(),
                    &facts.records,
                    facts.integrity,
                    &facts.profiles,
                    &bound,
                    stopped,
                    super::unattended(&basis),
                    crate::executor::unapproved(
                        &decide_with,
                        &facts.exported,
                        &facts.keyed,
                        &facts.declined,
                    ),
                )
                .and_then(|prepared| {
                    if facts.queued >= decide_with.limits.queued {
                        Err(queue_full(&decide_with))
                    } else {
                        Ok(prepared)
                    }
                });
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
            forget(shared, &run_id);
            return Ok(Claimed::Settled);
        }
        Took::Drained => {
            forget(shared, &run_id);
            return Ok(Claimed::Drained);
        }
        Took::HandOff(HandOffOutcome::FlowStopped | HandOffOutcome::NotPending) => {
            ClaimOutcome::NotClaimable
        }
    };
    match claimed {
        ClaimOutcome::Claimed { state, .. } => {
            if state != "queued" && state != "awaiting_confirmation" {
                forget(shared, &run_id);
            }
            Ok(Claimed::Run { run_id, state })
        }
        ClaimOutcome::NotClaimable => {
            forget(shared, &run_id);
            Ok(Claimed::Nothing)
        }
    }
}

/// The `flow.dispatch` transaction for a sub-flow's run in `queued`: its parent's flow-run caller
/// gate and every gate of its boundary from the facts the transaction reads, then the capture of
/// every child it pins, its dispatch record and its deadline in one commit. It waits behind a run
/// of the sub-flow outside its parent's run, and owns no scratch folder. A detached flow's caller
/// gate reads nothing of its parent, and once dispatched it owns a scratch folder, created after
/// the commit.
pub(super) async fn dispatch(
    shared: &Arc<Shared>,
    view: &View,
    step: &PlanStep,
    run_id: &str,
) -> Result<bool, String> {
    let held = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .cloned();
    let decide_with = Arc::clone(shared);
    let basis = view.basis.clone();
    let context = step_context(shared, view, step, run_id);
    let child = step.child.clone();
    let read_stop = detach::at_boundary(step, super::cleanup(view, step));
    let id = run_id.to_owned();
    let outcome = shared
        .with_store(move |store| {
            // Read in the hold on the store, so a deadline due while the run waited for it is
            // one the transaction sees.
            let clock = decide_with.clock.flow_clock();
            let outcome = store.dispatch_flow(
                &id,
                &clock,
                |facts| {
                    decide(
                        &decide_with,
                        facts,
                        &basis,
                        (context.as_ref(), read_stop),
                        &child,
                        held.as_ref(),
                        &clock,
                    )
                },
                &mut never,
            );
            if matches!(
                outcome,
                Ok(DispatchOutcome::Refused | DispatchOutcome::Cancelled)
            ) {
                executor::notify_ended(&decide_with, store, &id);
            }
            outcome.map_err(|e| e.to_string())
        })
        .await??;
    match outcome {
        DispatchOutcome::Dispatched => {
            if step.detach.is_some()
                && let Some(folder) = scratch::folder(&shared.paths.support, run_id)
                && let Err(error) = scratch::create(&folder)
            {
                eprintln!(
                    "overcoil-runtime: creating the scratch folder of flow {run_id} failed: {error}"
                );
            }
            // Its deadline is a new wake, and its own evaluation starts on the executor's next
            // pass.
            shared.waiter.nudge();
            shared.executor.notify_one();
            Ok(true)
        }
        DispatchOutcome::Waiting | DispatchOutcome::NotQueued => Ok(false),
        _ => {
            forget(shared, run_id);
            Ok(true)
        }
    }
}

/// Decides a sub-flow's boundary from the facts its transaction read.
fn decide(
    shared: &Shared,
    facts: &FlowDispatchFacts,
    basis: &FlowBasis,
    (context, read_stop): (Option<&StepContext>, StopReading),
    child: &str,
    bound: Option<&BoundVersion2>,
    clock: &FlowClock,
) -> FlowDispatchDecision {
    // A drain answered while the pass was under way leaves the run queued (`executor::decide`).
    if shared.is_draining() {
        return FlowDispatchDecision::Wait;
    }
    let refuse = |error: Box<ProtocolError>, confirmation| FlowDispatchDecision::Refuse {
        error_json: serde_json::to_string(&error).unwrap_or_default(),
        confirmation,
        stopped_by: None,
    };
    let Some(caller) = &facts.caller else {
        return refuse(
            error::simple(
                "internal_error",
                "The sub-flow\u{2019}s run is no step of a flow.",
            ),
            ConfirmationState::Invalidated,
        );
    };
    // Its inputs are held from its claim, which no restart keeps; a restart cancels a queued run
    // and its step is claimed again.
    let Some(bound) = bound else {
        return refuse(
            error::simple(
                "confirmation_expired",
                "The sub-flow\u{2019}s inputs did not survive; the step is claimed again under a new run.",
            ),
            ConfirmationState::Invalidated,
        );
    };
    let mut basis = basis.clone();
    basis.chain_head = caller.flow_chain_head;
    let stopped = read_stop(
        &basis,
        &caller.flow_run,
        caller.flow.as_ref(),
        &facts.boundary.records,
        facts.boundary.integrity,
        clock,
    );
    let prepared = match gates_of(
        shared,
        child,
        context,
        &facts.boundary.records,
        facts.boundary.integrity,
        &facts.boundary.profiles,
        bound,
        stopped,
        super::unattended(&basis),
        crate::executor::unapproved(
            shared,
            &facts.boundary.exported,
            &facts.boundary.keyed,
            &facts.boundary.declined,
        ),
    ) {
        Ok(prepared) => prepared,
        Err(error) if cancels(&error, stopped) => {
            return FlowDispatchDecision::Cancel {
                stopped_by: Some(stopped_by(stopped)),
            };
        }
        Err(error) => return refuse(error, ConfirmationState::Invalidated),
    };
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
            Err(refusal) => return refuse(refusal.error, refusal.end),
        }
    };
    // A sub-flow waits behind a run of its own command outside its parent's run, as a step run
    // does, rather than being refused with `already_running`.
    let parallel = ChainView::new(&facts.boundary.records).parallel_runs(child);
    if !facts.boundary.active_runs.is_empty() && !parallel {
        return FlowDispatchDecision::Wait;
    }
    if facts.boundary.queued >= shared.limits.queued {
        return refuse(queue_full(shared), ConfirmationState::Invalidated);
    }
    FlowDispatchDecision::Dispatch(flow_dispatch(prepared, confirmation_id, clock.wall_ms))
}

/// A sub-flow's run waiting for the person, prepared again as its boundary would from the facts
/// read now: its parent's stops for the step that names it, none for a detached flow, and the
/// inputs held from its claim.
#[expect(
    clippy::too_many_arguments,
    reason = "the gates read every one of these facts, as boundary::FlowFacts lists them"
)]
pub(super) fn prepare(
    shared: &Shared,
    view: &View,
    step: &PlanStep,
    run_id: &str,
    records: &[ChainRecord],
    integrity: Integrity,
    profiles: &[ProfileRow],
    clock: &FlowClock,
    unapproved: Option<crate::unapproved::Unapproved<'_>>,
) -> Result<(FlowPrepared, BoundVersion2), Option<StoppedBy>> {
    let held = shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .cloned();
    let (Some(bound), Some(context)) = (held, step_context(shared, view, step, run_id)) else {
        return Err(None);
    };
    let stopped = detach::at_boundary(step, super::cleanup(view, step))(
        &view.basis,
        &view.run,
        Some(&view.flow),
        records,
        integrity,
        clock,
    );
    match gates_of(
        shared,
        &step.child,
        Some(&context),
        records,
        integrity,
        profiles,
        &bound,
        stopped,
        super::unattended(&view.basis),
        unapproved,
    ) {
        Ok(prepared) => Ok((prepared, bound)),
        Err(error) if cancels(&error, stopped) => Err(Some(stopped_by(stopped))),
        Err(_) => Err(None),
    }
}
