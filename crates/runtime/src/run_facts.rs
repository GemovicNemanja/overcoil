//! What run lists and the run record report beside a run's row (`spec/protocol/operations.md`,
//! `run.status`, `history.list`): the requester by the name its enrollment gave it, the code of a
//! rejection, and what the dispatch record, the confirmation and retention hold of the run. Every
//! fact here is read; none decides anything.

use std::collections::BTreeMap;

use overcoil_protocol::decisions::ConfirmationPolicy;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    ClientKind, ConfirmationState, RunAdmission, RunConfirmation, RunFlow, RunOffer, RunParent,
    RunPayloads, ScopeKind, StepStop,
};
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{FlowRunRow, StepRunRow};
use overcoil_store::instant::to_time;
use overcoil_store::invocation::{PreparedInvocation, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, Policy, Target};
use overcoil_store::runs::{ConfirmationRow, RecordedDispatch, RunRow};

use crate::enrollment::RESERVED_NAME;
use crate::flows::{self, stops};
use crate::session::APP_PRINCIPAL_ID;

/// A principal as a run list names it: the name and the client kind its enrollment gave it, or
/// none of either when no principal is named or no enrollment record names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Requester {
    pub name: Option<String>,
    pub kind: Option<ClientKind>,
}

/// Names principals for one read, asking the store once per principal.
pub(crate) struct Names<'a> {
    store: &'a Store,
    known: BTreeMap<String, Requester>,
}

impl<'a> Names<'a> {
    pub(crate) fn new(store: &'a Store) -> Self {
        Self {
            store,
            known: BTreeMap::new(),
        }
    }

    /// The principal's name and kind. The app principal has no enrollment: it reads as `app`
    /// of kind `app`. Every other principal reads by its latest `client_enrollment` record,
    /// never by a name it claimed when it began enrolling.
    pub(crate) fn of(&mut self, principal_id: Option<&str>) -> Result<Requester, StoreError> {
        let Some(principal_id) = principal_id else {
            return Ok(Requester::default());
        };
        if let Some(known) = self.known.get(principal_id) {
            return Ok(known.clone());
        }
        let requester = if principal_id == APP_PRINCIPAL_ID {
            Requester {
                name: Some(RESERVED_NAME.to_owned()),
                kind: Some(ClientKind::App),
            }
        } else {
            self.store
                .enrollment_as_stored(principal_id)?
                .map(|enrollment| Requester {
                    name: Some(enrollment.name),
                    kind: Some(enrollment.client_kind),
                })
                .unwrap_or_default()
        };
        self.known
            .insert(principal_id.to_owned(), requester.clone());
        Ok(requester)
    }
}

/// The code of a run's stored rejection; none for a run that was not rejected.
pub(crate) fn rejection_code(row: &RunRow) -> Option<String> {
    row.rejection_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<ProtocolError>(json).ok())
        .map(|error| error.code)
}

/// What `run.status` reports of a run beyond its row, read in one hold on the store.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecordFacts {
    pub requester: Requester,
    /// The dispatch record's prepared invocation; none before the dispatch boundary.
    pub invocation: Option<PreparedInvocation>,
    pub admission: Option<RunAdmission>,
    pub scope_kind: Option<ScopeKind>,
    pub confirmation: Option<RunConfirmation>,
    pub payloads: RunPayloads,
    /// A step run's place in its flow; none for any other run.
    pub parent: Option<RunParent>,
    /// A flow's own run's deadline, end, withdrawn requester and first stop, from its rows past
    /// the boundary and the chain its dispatch record names; none for a run with no such row.
    pub flow: Option<RunFlow>,
    /// The offer a run was taken from, and the flow run, step and item that made it; none for
    /// every other run.
    pub offer: Option<RunOffer>,
    /// The label of the fan-out item the run was made for (`flows::person::run_label`).
    pub item_label: Option<String>,
}

impl RecordFacts {
    pub(crate) fn read(store: &Store, row: &RunRow) -> Result<Self, StoreError> {
        let requester = Names::new(store).of(row.principal_id.as_deref())?;
        let dispatch = store.dispatch_record(&row.run_id)?;
        let step = store.step_parent(&row.run_id)?;
        let (admission, scope_kind) = match &dispatch {
            Some(dispatch) => (
                admission(store, dispatch)?,
                scope_kind(store, dispatch, row, step.as_ref())?,
            ),
            None => (None, None),
        };
        let confirmation = store.confirmation(&row.run_id)?.and_then(confirmation);
        let payloads = payloads(store, row)?;
        let flow = match store.flow_run(&row.run_id)? {
            Some(flow) => Some(flow_facts(store, row, &flow)?),
            None => None,
        };
        Ok(Self {
            requester,
            invocation: dispatch.map(|dispatch| dispatch.invocation),
            admission,
            scope_kind,
            confirmation,
            payloads,
            parent: step.map(parent),
            flow,
            offer: store.offer_taken_by(&row.run_id)?.map(|offer| RunOffer {
                offer_id: offer.offer_id,
                run_id: offer.instance.flow_run_id,
                step: offer.instance.step,
                items: offer.instance.items,
            }),
            item_label: flows::person::run_label(store, row)?,
        })
    }
}

/// What a flow's own run past its boundary reports beside its row: when the chain recorded the
/// decision that stopped it by withdrawing its requester (`flows::stops::requester_withdrawn_at`)
/// and its first stop (`flows::stops::first_stop`), each read from the chain its dispatch record
/// names, a replaced one included, and from its rows.
fn flow_facts(store: &Store, row: &RunRow, flow: &FlowRunRow) -> Result<RunFlow, StoreError> {
    let basis = flows::basis_of(store, row)?.map(|(basis, _, _)| basis);
    // A sub-flow's withdrawn requester is its parent's, which may have been withdrawn before its
    // own boundary when its parent handed it off.
    let records = match basis.as_ref().and_then(stops::earliest_head) {
        Some((chain_id, head)) => store.records_after_as_stored(chain_id, head)?,
        None => Vec::new(),
    };
    let requester_withdrawn_at = basis
        .as_ref()
        .and_then(|basis| stops::requester_withdrawn_at(basis, &records, row.ended_at));
    let recorded = stops::RecordedStops {
        cancelled_at: row.cancel_requested_at,
        deadline_stopped_at: flow.deadline_stopped_at,
        interrupted_at: interrupted_at(store, &row.run_id)?,
        lockdown_stopped_at: flow.lockdown_stopped_at,
    };
    Ok(RunFlow {
        deadline_at: Some(to_time(flow.deadline.at)),
        continued_past_failure: flow.continued_past_failure,
        requester_withdrawn_at,
        stop: basis
            .as_ref()
            .and_then(|basis| stops::first_stop(basis, &records, row.ended_at, &recorded)),
    })
}

/// When a restart ended the earliest of the flow's step runs it settled `interrupted_unknown`; a
/// detached run's end is its own and stops nothing of its flow.
fn interrupted_at(store: &Store, flow_run_id: &str) -> Result<Option<i64>, StoreError> {
    let mut earliest: Option<i64> = None;
    for step_run in store.flow_step_runs(flow_run_id)? {
        if step_run.detached() {
            continue;
        }
        if let Some(run) = store.run(&step_run.run_id)?
            && run.state == "interrupted_unknown"
            && let Some(ended_at) = run.ended_at
        {
            earliest = Some(earliest.map_or(ended_at, |at| at.min(ended_at)));
        }
    }
    Ok(earliest)
}

/// A step run's place in its flow as `run.status` names it (`spec/protocol/operations.md`, where
/// a run came from).
fn parent(step: StepRunRow) -> RunParent {
    let detached = step.detached();
    RunParent {
        run_id: step.instance.flow_run_id,
        step: step.instance.step,
        items: step.instance.items,
        attempt: u64::from(step.attempt),
        claim: step.claim,
        detached,
        stopped_by: step.stopped_by.and_then(|by| {
            StepStop::ALL
                .iter()
                .copied()
                .find(|stop| stop.as_str() == by.as_str())
        }),
    }
}

/// The admission generation the prepared invocation rested on, with when the chain the dispatch
/// record names recorded it; none for a run that rested on no admission, and none when that
/// record can no longer be read.
fn admission(
    store: &Store,
    dispatch: &RecordedDispatch,
) -> Result<Option<RunAdmission>, StoreError> {
    let invocation = &dispatch.invocation;
    let (Some(generation), Some(seq)) = (invocation.generation, invocation.basis.admission) else {
        return Ok(None);
    };
    Ok(store
        .record_as_stored(dispatch.chain_id, seq)?
        .filter(|record| matches!(&record.payload, Payload::Admission(admission) if admission.generation == generation))
        .map(|record| RunAdmission {
            generation,
            recorded_at: record.recorded_at,
        }))
}

/// The kind of scope that let the run through: the run policy's when the basis names one, the
/// admission's otherwise, as the invocation gate read them; for a step run whose step grant lay
/// within that policy, the grant's mixed scope (`spec/policy/flows.md`, a grant never exceeds its
/// child). None when a confirmation let it through, or the record can no longer be read.
fn scope_kind(
    store: &Store,
    dispatch: &RecordedDispatch,
    run: &RunRow,
    step: Option<&StepRunRow>,
) -> Result<Option<ScopeKind>, StoreError> {
    if !dispatch.scope_used {
        return Ok(None);
    }
    let basis = &dispatch.invocation.basis;
    let Some(seq) = basis.policy.or(basis.admission) else {
        // A run without approval rests on no record: its file's `automatic` run setting let it
        // through, which an approval records as `allow_scoped` with an `any_valid` scope
        // (`spec/policy/policies.json`, `run_settings`).
        return Ok(
            (dispatch.invocation.policy == Policy::AllowScoped).then_some(ScopeKind::AnyValid)
        );
    };
    let in_force: Option<(Policy, Option<Scope>, Option<Target>)> = store
        .record_as_stored(dispatch.chain_id, seq)?
        .and_then(|record| match record.payload {
            Payload::RunPolicy(policy) => Some((policy.policy, policy.scope, policy.target)),
            Payload::Admission(admission) => {
                Some((admission.policy, admission.scope, admission.target))
            }
            _ => None,
        });
    let Some((policy, scope, target)) = in_force else {
        return Ok(None);
    };
    if let (Some(flow_seq), Some(step)) = (basis.flow, step) {
        let grant = store
            .record_as_stored(dispatch.chain_id, flow_seq)?
            .and_then(|record| match record.payload {
                Payload::Admission(admission) => admission.flow,
                _ => None,
            })
            .and_then(|flow| {
                flow.step_grants.into_iter().find(|grant| {
                    grant.step == step.instance.step && grant.command_id == run.command_id
                })
            });
        if grant.is_some_and(|grant| {
            crate::gates::lies_within(&grant, &policy, scope.as_ref(), target.as_ref())
        }) {
            return Ok(Some(ScopeKind::Mixed));
        }
    }
    Ok(scope.map(|scope| match scope {
        Scope::Exact { .. } => ScopeKind::Exact,
        Scope::AnyValid => ScopeKind::AnyValid,
    }))
}

/// The confirmation as `run.status` reports it: never its target or its fingerprint.
fn confirmation(row: ConfirmationRow) -> Option<RunConfirmation> {
    let policy = ConfirmationPolicy::ALL
        .iter()
        .copied()
        .find(|policy| policy.as_str() == row.policy)?;
    let state = ConfirmationState::ALL
        .iter()
        .copied()
        .find(|state| state.as_str() == row.state)?;
    Some(RunConfirmation {
        policy,
        state,
        created_at: to_time(row.created_at),
        expires_at: to_time(row.expires_at),
        answered_at: row.answered_at.map(to_time),
    })
}

/// What retention holds of the run's output and result: when it removed them, or the latest
/// instant the age limits in force now let them stay, counted from the run's end. The count and
/// output budget can remove them sooner, so `kept_until` is a bound and never a promise.
fn payloads(store: &Store, row: &RunRow) -> Result<RunPayloads, StoreError> {
    if let Some(removed_at) = row.payloads_expired_at {
        return Ok(RunPayloads {
            removed_at: Some(to_time(removed_at)),
            kept_until: None,
        });
    }
    let Some(ended_at) = row.ended_at else {
        return Ok(RunPayloads {
            removed_at: None,
            kept_until: None,
        });
    };
    // In lockdown no limit is known, so no bound is given.
    let retention = match store.limits() {
        Ok(retention) => retention,
        Err(StoreError::Lockdown(_)) => {
            return Ok(RunPayloads {
                removed_at: None,
                kept_until: None,
            });
        }
        Err(other) => return Err(other),
    };
    let global = retention.run_limits();
    let limits = retention
        .command_limits()
        .get(&row.command_id)
        .map_or(global, |own| own.within(global));
    Ok(RunPayloads {
        removed_at: None,
        kept_until: Some(to_time(ended_at.saturating_add(limits.max_age_ms))),
    })
}
