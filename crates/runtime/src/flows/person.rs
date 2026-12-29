//! What a flow leaves for the person, and the person's decisions about it
//! (`spec/policy/flows.md`, person steps; `spec/policy/decisions.md`, flows;
//! `spec/protocol/operations.md`, offers and waiting steps).
//!
//! **Decisions.** `decision.answer_wait`, `decision.take_offer` and `decision.dismiss_offer` are
//! served on the approval endpoint only, with no presence: opening a waiting step raises an
//! ordinary confirmation next, taking an offer is an ordinary run request of its child by the app
//! principal under the child's own approval, and dismissing one runs nothing. No other surface
//! reaches them.
//!
//! **Offers end on their own.** The `offer.close` transaction closes each open offer whose
//! lifetime, the one its step declares, has passed on the flow's clock, `expired`, and each whose
//! child changed, `child_changed`: its current generation is no longer the one the offer holds or
//! is revoked, or, for an offer of a flow without approval, its file is there with another content
//! revision than the flow's boundary captured; or it was archived since the offer was made. A file
//! that is missing or unavailable is no changed file, so it ends no offer. It runs before
//! `offer.list`,
//! `run.steps`, a take and a dismissal answer, and after each evaluation of the flows, so an
//! offer refused as closed is closed for good.
//!
//! **An offer waits only while its files are there.** While the file of its child, or of the flow
//! that made it, is missing or unavailable, an open offer stays open and doesn't wait for the
//! person ([`Files::hold`]): `offer.list` and the flow's attention item leave it out, and taking
//! it is `command_unavailable`. A file is only ever a reason not to ask, never one to run.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::Catalogue;
use overcoil_format::v2::{ParameterType, Person};
use overcoil_format::{Document, parse_document};
use overcoil_protocol::decisions::{
    DecisionAnswerWaitParams, DecisionAnswerWaitResult, DecisionDismissOfferParams,
    DecisionDismissOfferResult, DecisionTakeOfferParams, DecisionTakeOfferResult, WaitAnswer,
};
use overcoil_protocol::envelope::{ProtocolError, Request, RequestTag};
use overcoil_protocol::ops::{
    BoundInputs as ProtocolInputs, BoundValue as ProtocolValue, CommandSummary, Masked,
    OfferListParams, OfferListResult, OfferReason, PendingPerson, PendingPersonKind, RunState,
};
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{FlowClock, Instance, OfferRow, OfferState, never};
use overcoil_store::instant::to_time;
use overcoil_store::invocation::{BoundInputs, BoundValue};
use overcoil_store::open::Store;

use super::Claimed;
use super::compose::Offered;
use crate::auth;
use crate::chain::ChainView;
use crate::decisions::{internal, invalid, to_map};
use crate::error;
use crate::ops::{Answer, Caller, Paging, answer, parse_params, run_state};
use crate::server::Shared;

/// The `offer.close` transaction, in the caller's hold on the store: each open offer past its
/// lifetime on the flow's clock closes `expired`, and each whose child changed, `child_changed`:
/// for a pinned child by its current generation, and for any other by the content revision of its
/// file against the one the flow's boundary captured, which a missing file doesn't change. An
/// archive since the offer was made ends it too: a child never approved has no generation to
/// revoke, so it is read from the command's tombstone. Answers each offer it closed.
pub(crate) fn close_offers(
    shared: &Shared,
    store: &mut Store,
    clock: &FlowClock,
) -> Result<Vec<(String, OfferState)>, StoreError> {
    let records = store.records()?;
    let chain = ChainView::new(&records);
    let archived = store.archive_times()?;
    let catalogue = shared.catalogue();
    let mut unchanged: BTreeSet<String> = BTreeSet::new();
    for offer in store.open_offers()? {
        if offer.generation.is_some() {
            continue;
        }
        let revision = store
            .flow_captures(&offer.instance.flow_run_id)?
            .into_iter()
            .find(|capture| capture.command_id == offer.command_id)
            .map(|capture| capture.full_file_revision);
        let captured = match revision {
            Some(revision) => store
                .revision_source(&offer.command_id, &revision)?
                .flatten()
                .map(|bytes| overcoil_format::content_revision(&bytes)),
            None => None,
        };
        let holds = captured.is_some_and(|captured| {
            let mut present = catalogue
                .by_id(&offer.command_id)
                .into_iter()
                .filter(|entry| entry.is_present())
                .peekable();
            present.peek().is_none()
                || present.any(|entry| overcoil_format::content_revision(&entry.bytes) == captured)
        });
        if holds {
            unchanged.insert(offer.offer_id);
        }
    }
    store.close_offers(
        clock,
        |offer| {
            let archived = archived
                .get(&offer.command_id)
                .is_some_and(|at| *at >= offer.made_at);
            archived
                || match offer.generation {
                    Some(generation) => {
                        chain
                            .admission(&offer.command_id)
                            .is_none_or(|current| current.payload.generation != generation)
                            || chain.admission_revoked(&offer.command_id, generation)
                    }
                    None => !unchanged.contains(&offer.offer_id),
                }
        },
        &mut never,
    )
}

/// Which commands' files are there now, for whether an open offer waits for the person
/// (`spec/policy/flows.md`, offers).
pub(super) struct Files<'a> {
    catalogue: &'a Catalogue,
    /// Each flow run's command ID, once read; none for a run the store doesn't hold.
    flows: HashMap<String, Option<String>>,
}

impl<'a> Files<'a> {
    pub(super) fn new(catalogue: &'a Catalogue) -> Self {
        Self {
            catalogue,
            flows: HashMap::new(),
        }
    }

    /// Whether some file the last scan saw claims the command's ID.
    fn is_there(&self, command_id: &str) -> bool {
        self.catalogue
            .by_id(command_id)
            .iter()
            .any(|entry| entry.is_present())
    }

    /// The first command `offer` rests on whose file is missing or unavailable: its child, then
    /// the flow that made it, by its ID when the store still names it. `Ok(Ok(()))` when both
    /// files are there.
    fn gone(
        &mut self,
        store: &Store,
        offer: &OfferRow,
    ) -> Result<Result<(), Option<String>>, StoreError> {
        if !self.is_there(&offer.command_id) {
            return Ok(Err(Some(offer.command_id.clone())));
        }
        let run_id = &offer.instance.flow_run_id;
        let flow = match self.flows.get(run_id) {
            Some(known) => known.clone(),
            None => {
                let read = store.run(run_id)?.map(|run| run.command_id);
                self.flows.insert(run_id.clone(), read.clone());
                read
            }
        };
        Ok(match flow {
            Some(flow) if self.is_there(&flow) => Ok(()),
            gone => Err(gone),
        })
    }

    /// Whether `offer`'s files are both there, so that it waits for the person while it is open.
    pub(super) fn hold(&mut self, store: &Store, offer: &OfferRow) -> Result<bool, StoreError> {
        Ok(self.gone(store, offer)?.is_ok())
    }
}

/// `command_unavailable` for an offer one of whose files is missing or unavailable, with the
/// reason its entry gives, `missing` for one the catalogue no longer lists. The offer stays open.
async fn files_there(shared: &Arc<Shared>, offer: &OfferRow) -> Result<(), Box<ProtocolError>> {
    let catalogue = shared.catalogue();
    let (read, held) = (Arc::clone(&catalogue), offer.clone());
    let gone = shared
        .with_store(move |store| Files::new(&read).gone(store, &held))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let Err(gone) = gone else {
        return Ok(());
    };
    let message = "The offer can\u{2019}t be taken while its command\u{2019}s file, or its \
                   flow\u{2019}s, can\u{2019}t be read.";
    Err(gone
        .and_then(|command_id| super::child_entry(&catalogue, &command_id))
        .map_or_else(
            || {
                error::error(
                    "command_unavailable",
                    message,
                    None,
                    json!({"reason": "missing"}),
                )
            },
            |entry| crate::ops::unavailable(&catalogue, &entry, message),
        ))
}

/// `offer_closed` with how the offer closed.
fn offer_closed(state: OfferState) -> Box<ProtocolError> {
    error::error(
        "offer_closed",
        "The offer is no longer open, so nothing was requested.",
        None,
        json!({"state": state.as_str()}),
    )
}

fn no_offer() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "No offer has that ID.",
        Some("/params/offer_id"),
        json!({"resource": "offer"}),
    )
}

fn no_waiting_step() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "That step is not waiting for you now.",
        None,
        json!({"resource": "waiting_step"}),
    )
}

/// The offer after the offers due were closed, in one hold on the store: none for an ID no
/// offer has.
async fn current_offer(
    shared: &Arc<Shared>,
    offer_id: &str,
) -> Result<Option<OfferRow>, Box<ProtocolError>> {
    let clock = shared.clock.flow_clock();
    let id = offer_id.to_owned();
    let held = Arc::clone(shared);
    shared
        .with_store(move |store| {
            close_offers(&held, store, &clock)?;
            store.offer(&id)
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

/// The refusal of a take whose commit found the offer no longer open: `offer_closed` with how it
/// closed, which the store now records.
pub(crate) async fn offer_closed_now(shared: &Arc<Shared>, offer_id: &str) -> Box<ProtocolError> {
    match current_offer(shared, offer_id).await {
        Ok(Some(offer)) if offer.state != OfferState::Open => offer_closed(offer.state),
        Ok(_) => no_offer(),
        Err(error) => error,
    }
}

/// The largest fan-out item index a decision names (`spec/policy/decisions.schema.json`).
const MAX_ITEM: u16 = 999;

fn no_item(field: &str) -> Box<ProtocolError> {
    invalid(field, "The waiting step has no item with that index.")
}

/// Whether the fan-out `fan_out` of the flow, the waiting step's own or the fan-out scope's
/// around it, may have the item `item` in the scope item `whole`, empty outside one: an index
/// past the schema's largest never, and once the fan-out began there, which writes a row for each
/// of its items, only an index one of them has. Before it began, its items aren't known, and the
/// step isn't parked on the person either.
async fn has_item(
    shared: &Arc<Shared>,
    run_id: &str,
    fan_out: &str,
    whole: &[u16],
    item: u16,
) -> Result<bool, Box<ProtocolError>> {
    if item > MAX_ITEM {
        return Ok(false);
    }
    let id = run_id.to_owned();
    let rows = shared
        .with_store(move |store| store.flow_instances(&id))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let mut items = rows
        .iter()
        .filter(|row| {
            row.instance.step == fan_out
                && row.instance.items.len() == whole.len() + 1
                && row.instance.items.starts_with(whole)
        })
        .peekable();
    Ok(items.peek().is_none() || items.any(|row| row.instance.items.last() == Some(&item)))
}

/// `decision.answer_wait`: the person opens a waiting step parked on them, which requests its
/// run and leaves it waiting for its confirmation, or skips it, which settles it skipped with
/// `person_skipped`. A run ID naming no run is `run_not_found`; a run that is no flow's, a step
/// it doesn't declare with `person: wait` or an item it doesn't have is `invalid_params` at the
/// member, `scope_item` for the scope's item of a waiting fan-out inside a fan-out scope; a step
/// not parked on the person now is `not_found` with `resource` `waiting_step`. Opening while the
/// runtime drains is `shutting_down`, and the step stays parked.
pub(crate) async fn answer_wait(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionAnswerWaitParams = parse_params(params)?;
    let run_id = params.run_id.clone();
    let plan = shared
        .with_store(
            move |store| -> Result<Option<Option<super::plan::Plan>>, StoreError> {
                let Some(run) = store.run(&run_id)? else {
                    return Ok(None);
                };
                if !run.flow {
                    return Ok(Some(None));
                }
                Ok(Some(
                    store
                        .revision_source(&run.command_id, &run.full_file_revision)?
                        .flatten()
                        .and_then(|bytes| super::parse_plan(&bytes))
                        .map(|(plan, _)| plan),
                ))
            },
        )
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let Some(plan) = plan else {
        return Err(error::simple("run_not_found", "No run has that ID."));
    };
    let Some(plan) = plan else {
        return Err(invalid(
            "/params/run_id",
            "This run is not a flow\u{2019}s run.",
        ));
    };
    let Some(step) = plan
        .step(&params.step)
        .filter(|step| step.person == Some(Person::Wait))
    else {
        return Err(invalid(
            "/params/step",
            "The flow declares no waiting step of that name.",
        ));
    };
    // A waiting step fans out by the fan-out scope around it, by its own `for_each`, or by both,
    // when `item` names its own item and `scope_item` the scope's.
    let scope = plan
        .scope_of(step)
        .filter(|scope| scope.for_each.is_some())
        .map(|scope| scope.name.as_str());
    let own = step.for_each.as_ref().map(|_| step.name.as_str());
    let (outer, inner) = match (scope, own) {
        (Some(scope), Some(own)) => (Some(scope), Some(own)),
        (fan_out, None) | (None, fan_out) => (None, fan_out),
    };
    if inner.is_some() != params.item.is_some() {
        return Err(invalid(
            "/params/item",
            "A waiting step that fans out names its item, and any other names none.",
        ));
    }
    if outer.is_some() != params.scope_item.is_some() {
        return Err(invalid(
            "/params/scope_item",
            "A waiting fan-out inside a fan-out scope names the scope\u{2019}s item, and any other \
             step names none.",
        ));
    }
    let whole: Vec<u16> = params.scope_item.into_iter().collect();
    if let (Some(scope), Some(scope_item)) = (outer, params.scope_item)
        && !has_item(shared, &params.run_id, scope, &[], scope_item).await?
    {
        return Err(no_item("/params/scope_item"));
    }
    if let (Some(fan_out), Some(item)) = (inner, params.item)
        && !has_item(shared, &params.run_id, fan_out, &whole, item).await?
    {
        return Err(no_item("/params/item"));
    }
    if params.answer == WaitAnswer::Open {
        crate::presence_settings::consume_when_asked(
            shared,
            overcoil_protocol::presence::PresenceDecision::OpenWaitingStep,
            params.presence.clone(),
            crate::presence::asked_fingerprint(
                "answer_wait",
                &overcoil_protocol::decisions::AnswerWaitDecision {
                    run_id: params.run_id.clone(),
                    step: params.step.clone(),
                    item: params.item,
                    scope_item: params.scope_item,
                    answer: params.answer,
                },
            ),
        )
        .await?;
    }
    let items: Vec<u16> = params.scope_item.into_iter().chain(params.item).collect();
    let instance = Instance::new(&params.run_id, &params.step, &items);
    let at = shared.now_ms();
    let step_run_id = match params.answer {
        WaitAnswer::Skip => {
            if !super::skip_waiting(shared, &instance, at)
                .await
                .map_err(internal)?
            {
                return Err(no_waiting_step());
            }
            None
        }
        WaitAnswer::Open => match super::open_waiting(shared, &instance)
            .await
            .map_err(internal)?
        {
            Claimed::Nothing => return Err(no_waiting_step()),
            Claimed::Drained => return Err(crate::session::draining()),
            Claimed::Settled => None,
            Claimed::Run { run_id, .. } => Some(run_id),
        },
    };
    to_map(&DecisionAnswerWaitResult {
        run_id: params.run_id,
        step: params.step,
        item: params.item,
        scope_item: params.scope_item,
        answer: params.answer,
        step_run_id,
        answered_at: to_time(at),
    })
}

/// The offer's inputs as `run.request` takes them: each value as it bound, a `json` one, which
/// the offer holds by its string form, parsed back for a child that declares it `json`, and each
/// sensitive one the value the person entered again, typed by the child's declaration. A
/// sensitive value is accepted only when its commitment is the offer's, and `sensitive_inputs`
/// must name exactly the offer's sensitive inputs; anything else is `invalid_params` at
/// `/params/sensitive_inputs`, which never echoes a value.
fn request_inputs(
    offer: &OfferRow,
    entered: &BTreeMap<String, String>,
    types: &BTreeMap<String, ParameterType>,
    key: &[u8],
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let refused = || {
        invalid(
            "/params/sensitive_inputs",
            "The sensitive inputs are exactly the offer\u{2019}s, each as it was bound.",
        )
    };
    let held: BoundInputs =
        serde_json::from_str(&offer.inputs_json).map_err(|e| internal(e.to_string()))?;
    let sensitive: Vec<&String> = held
        .iter()
        .filter(|(_, value)| matches!(value, BoundValue::Commitment(_)))
        .map(|(name, _)| name)
        .collect();
    if sensitive.len() != entered.len() || sensitive.iter().any(|name| !entered.contains_key(*name))
    {
        return Err(refused());
    }
    let mut inputs = Map::new();
    for (name, value) in held {
        let declared = types.get(&name).copied();
        let value = match value {
            BoundValue::Text(text) if declared == Some(ParameterType::Json) => {
                serde_json::from_str(&text).unwrap_or(Value::String(text))
            }
            BoundValue::Text(text) => Value::String(text),
            BoundValue::Integer(number) => Value::from(number),
            BoundValue::Boolean(flag) => Value::Bool(flag),
            BoundValue::Commitment(commitment) => {
                let value = entered.get(&name).ok_or_else(refused)?;
                let matches = auth::constant_time_eq(
                    commitment.commitment.as_bytes(),
                    auth::commitment(key, &offer.command_id, &name, value).as_bytes(),
                );
                if !matches {
                    return Err(refused());
                }
                match declared {
                    Some(ParameterType::Integer) => {
                        Value::from(value.parse::<i64>().map_err(|_| refused())?)
                    }
                    Some(ParameterType::Boolean) => {
                        Value::Bool(value.parse::<bool>().map_err(|_| refused())?)
                    }
                    _ => Value::String(value.clone()),
                }
            }
        };
        inputs.insert(name, value);
    }
    Ok(inputs)
}

/// The child's declared parameter types, by name, from its catalogue entry; none for a child the
/// catalogue doesn't hold, whose request is then refused as any run's of it is.
fn declared_types(catalogue: &Catalogue, command_id: &str) -> BTreeMap<String, ParameterType> {
    super::child_entry(catalogue, command_id)
        .map(|entry| {
            entry
                .params()
                .iter()
                .map(|param| (param.name().to_owned(), param.parameter_type()))
                .collect()
        })
        .unwrap_or_default()
}

/// The offer `decision.take_offer` and `decision.dismiss_offer` act on: `not_found` with
/// `resource` `offer` for an ID no offer has, and `offer_closed` for one no longer open, after
/// the offers due were closed.
async fn open_offer(shared: &Arc<Shared>, offer_id: &str) -> Result<OfferRow, Box<ProtocolError>> {
    let offer = current_offer(shared, offer_id)
        .await?
        .ok_or_else(no_offer)?;
    if offer.state != OfferState::Open {
        return Err(offer_closed(offer.state));
    }
    Ok(offer)
}

/// Whether taking the offer `taking` records nothing for this refusal and leaves the offer open:
/// a run of its child is ahead, which only the wait or allowing several runs answers. Any other
/// refusal is recorded on the run the offer was taken for.
pub(crate) fn leaves_open(taking: Option<&str>, refusal: &ProtocolError) -> bool {
    taking.is_some() && refusal.code == "already_running"
}

/// `decision.take_offer`: the person takes an open offer, which is an ordinary run request of
/// its child for the app principal, with the offer's inputs and each sensitive one entered
/// again, the offer marked taken in the commit that records the run. While the runtime drains it
/// is `shutting_down`, and while its child's file or its flow's is gone `command_unavailable`,
/// before any presence is consumed; either way the offer stays open. It stays open too when the
/// request's own transaction finds a run of the child ahead: the answer is then
/// `already_running`, naming that run, and no run is recorded ([`leaves_open`]).
pub(crate) async fn take_offer(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionTakeOfferParams = parse_params(params)?;
    let offer = open_offer(shared, &params.offer_id).await?;
    files_there(shared, &offer).await?;
    let types = declared_types(&shared.catalogue(), &offer.command_id);
    let inputs = request_inputs(
        &offer,
        &params.sensitive_inputs,
        &types,
        &shared.commitment_key(),
    )?;
    crate::presence_settings::consume_when_asked(
        shared,
        overcoil_protocol::presence::PresenceDecision::TakeOffer,
        params.presence.clone(),
        crate::presence::asked_fingerprint(
            "take_offer",
            &overcoil_protocol::decisions::TakeOfferChoice {
                offer_id: params.offer_id.clone(),
            },
        ),
    )
    .await?;
    let mut request_params = Map::new();
    request_params.insert("command".to_owned(), Value::from(offer.command_id.clone()));
    request_params.insert("inputs".to_owned(), Value::Object(inputs));
    request_params.insert("expected_schema_digest".to_owned(), Value::Null);
    let request = Request {
        protocol: 1,
        tag: RequestTag::Request,
        id: params.offer_id.clone(),
        op: overcoil_protocol::decisions::DECISION_TAKE_OFFER.to_owned(),
        params: request_params,
        request_id: None,
    };
    let requested = crate::ops::take_offer_request(shared, &request, &params.offer_id).await?;
    let run_id = requested
        .get("run_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let state = requested
        .get("state")
        .and_then(Value::as_str)
        .map_or(RunState::Requested, run_state);
    let taken_at = requested
        .get("requested_at")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    shared.executor.notify_one();
    to_map(&DecisionTakeOfferResult {
        offer_id: params.offer_id,
        run_id,
        state,
        taken_at,
    })
}

/// `decision.dismiss_offer`: the person dismisses an open offer, and nothing runs.
pub(crate) async fn dismiss_offer(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionDismissOfferParams = parse_params(params)?;
    open_offer(shared, &params.offer_id).await?;
    let at = shared.now_ms();
    let id = params.offer_id.clone();
    let dismissed = shared
        .with_store(move |store| store.dismiss_offer(&id, at, &mut never))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    if !dismissed {
        return Err(offer_closed_now(shared, &params.offer_id).await);
    }
    shared.executor.notify_one();
    to_map(&DecisionDismissOfferResult {
        offer_id: params.offer_id,
        dismissed_at: to_time(at),
    })
}

/// The label of the fan-out item an offer was made for, by the rule of the step rows
/// (`steps::label_of`), read from what the offer's own inputs hold of that item: the input that
/// binds the whole item, or otherwise the ones that bind a labelling member of it. The lists a
/// flow's items came from are gone once it ends, which an offer outlives, so the inputs are read
/// throughout and the label never changes. A sensitive input, held as a commitment, gives none.
/// None for a step outside a fan-out and for a flow whose source can't be read back.
fn offered_label(
    plan: &super::plan::Plan,
    offer: &OfferRow,
    types: &BTreeMap<String, ParameterType>,
) -> Option<String> {
    let held: BoundInputs = serde_json::from_str(&offer.inputs_json).ok()?;
    label_from(plan, &offer.instance.step, |name| match held.get(name)? {
        BoundValue::Text(text) if types.get(name) == Some(&ParameterType::Json) => {
            Some(serde_json::from_str(text).unwrap_or_else(|_| Value::from(text.clone())))
        }
        BoundValue::Text(text) => Some(Value::from(text.clone())),
        BoundValue::Integer(number) => Some(Value::from(*number)),
        BoundValue::Boolean(flag) => Some(Value::from(*flag)),
        BoundValue::Commitment(_) => None,
    })
}

/// The label of the item a run was made for (`spec/protocol/operations.md`, `run.status`): its
/// offer's, for a run taken from one, and for a detached run what its own inputs hold of the item
/// it was handed off for, by the same rule. None for every other run. Nothing is stored for it: it
/// is read from the offer or the run, and the flow's source.
pub(crate) fn run_label(
    store: &Store,
    run: &overcoil_store::runs::RunRow,
) -> Result<Option<String>, StoreError> {
    if let Some(offer) = store.offer_taken_by(&run.run_id)? {
        if offer.instance.items.is_empty() {
            return Ok(None);
        }
        let Some(plan) = super::attempts::plan_of(store, &offer.instance.flow_run_id)? else {
            return Ok(None);
        };
        let types = store
            .revision_source(&run.command_id, &run.full_file_revision)?
            .flatten()
            .map(|bytes| captured_types(&bytes))
            .unwrap_or_default();
        return Ok(offered_label(&plan, &offer, &types));
    }
    let Some(step) = store.step_parent(&run.run_id)?.filter(|step| {
        // A step run that isn't detached is its flow's, whose rows label it.
        step.detached() && !step.instance.items.is_empty()
    }) else {
        return Ok(None);
    };
    let Some(plan) = super::attempts::plan_of(store, &step.instance.flow_run_id)? else {
        return Ok(None);
    };
    let held: ProtocolInputs = serde_json::from_str(&run.inputs_json).unwrap_or_default();
    Ok(label_from(&plan, &step.instance.step, |name| {
        match held.get(name)? {
            ProtocolValue::Text(text) => Some(Value::from(text.clone())),
            ProtocolValue::Integer(number) => Some(Value::from(*number)),
            ProtocolValue::Boolean(flag) => Some(Value::from(*flag)),
            ProtocolValue::Json(value) => Some(value.clone()),
            ProtocolValue::Masked(_) => None,
        }
    }))
}

/// The label an instance of `step` has from what its inputs, by `value_of`, hold of its fan-out
/// item, its step's own or its scope's.
fn label_from(
    plan: &super::plan::Plan,
    step: &str,
    value_of: impl Fn(&str) -> Option<Value>,
) -> Option<String> {
    use super::plan::Binding;
    let step = plan.step(step)?;
    let item = match &step.for_each {
        Some(fan_out) => &fan_out.item,
        None => &plan.scope_of(step)?.for_each.as_ref()?.item,
    };
    let mut members = Map::new();
    for (name, binding) in &step.bindings {
        let Binding::Each { item: of, pointer } = binding else {
            continue;
        };
        if of != item {
            continue;
        }
        let Some(value) = value_of(name) else {
            continue;
        };
        if pointer.is_empty() {
            return super::steps::label_of(&value);
        }
        if let Some(member) = pointer.strip_prefix('/') {
            members.insert(member.to_owned(), value);
        }
    }
    super::steps::label_of(&Value::Object(members))
}

/// An offer's inputs as `offer.list` shows them: each as it bound, a sensitive one masked, and a
/// `json` one, which the offer holds by its string form, as its JSON value for a child that
/// declares it `json`.
fn shown_inputs(offer: &OfferRow, types: &BTreeMap<String, ParameterType>) -> ProtocolInputs {
    let held: BoundInputs = serde_json::from_str(&offer.inputs_json).unwrap_or_default();
    held.into_iter()
        .map(|(name, value)| {
            let shown = match value {
                BoundValue::Text(text) if types.get(&name) == Some(&ParameterType::Json) => {
                    serde_json::from_str(&text)
                        .map_or(ProtocolValue::Text(text), ProtocolValue::Json)
                }
                BoundValue::Text(text) => ProtocolValue::Text(text),
                BoundValue::Integer(number) => ProtocolValue::Integer(number),
                BoundValue::Boolean(flag) => ProtocolValue::Boolean(flag),
                BoundValue::Commitment(_) => ProtocolValue::Masked(Masked {
                    masked: true,
                    param: Some(name.clone()),
                }),
            };
            (name, shown)
        })
        .collect()
}

/// The inputs of every offer the flow's run `flow_run_id` made, as its result records them
/// (`spec/results/flows.md`, what each settlement records): as `offer.list` shows them, with
/// each child's parameter types read from the source the flow's boundary captured.
pub(super) fn offered_inputs(
    store: &Store,
    flow_run_id: &str,
    captured: &HashMap<String, Vec<u8>>,
) -> Result<Offered, StoreError> {
    let mut offered = Offered::new();
    for offer in store.flow_offers(flow_run_id)? {
        let types = captured
            .get(&offer.command_id)
            .map(|bytes| captured_types(bytes))
            .unwrap_or_default();
        if let Ok(inputs) = serde_json::to_value(shown_inputs(&offer, &types)) {
            offered.insert(offer.instance.clone(), inputs);
        }
    }
    Ok(offered)
}

/// A captured child's declared parameter types, by name: a version 1 child declares no `json`
/// parameter, so its values read as they are held.
fn captured_types(bytes: &[u8]) -> BTreeMap<String, ParameterType> {
    match parse_document(bytes).document {
        Some(Document::V2(command)) => command
            .frontmatter
            .params
            .unwrap_or_default()
            .iter()
            .map(|param| (param.name().to_owned(), param.parameter_type()))
            .collect(),
        _ => BTreeMap::new(),
    }
}

fn offer_reason(reason: overcoil_store::flows::OfferReason) -> OfferReason {
    use overcoil_store::flows::OfferReason as Stored;
    match reason {
        Stored::PersonOffer => OfferReason::PersonOffer,
        Stored::LiveCap => OfferReason::LiveCap,
        Stored::DailyCap => OfferReason::DailyCap,
    }
}

/// What `offer.list` lists, read in one hold on the store after the offers due were closed: the
/// open offers whose files are there and the waiting steps parked on the person of every flow run
/// the caller observes, by its origin, or of one flow's run, newest first, then by flow run ID, then in the order each
/// flow recorded them. Answers none for a `run_id` that names no run the caller reads, and
/// `Some(None)` for one that is no flow's.
fn listed(
    store: &mut Store,
    shared: &Shared,
    caller: &Caller,
    run_id: Option<&str>,
    clock: &FlowClock,
) -> Result<Option<Option<Vec<PendingPerson>>>, StoreError> {
    close_offers(shared, store, clock)?;
    if let Some(run_id) = run_id {
        let Some(run) = store.run(run_id)? else {
            return Ok(None);
        };
        let origin = crate::ops::origin_of(store, &run)?;
        if caller.reach(&origin).is_none() {
            return Ok(None);
        }
        if !run.flow {
            return Ok(Some(None));
        }
    }
    let catalogue = shared.catalogue();
    let root_name = |root_id: &str| {
        shared
            .roots()
            .iter()
            .find(|registered| registered.root.root_id == root_id)
            .map_or(root_id.to_owned(), |registered| {
                registered.root.name.clone()
            })
    };
    let child_summary = |command_id: &str| {
        super::child_entry(&catalogue, command_id).map_or_else(
            || CommandSummary {
                id: command_id.to_owned(),
                root: String::new(),
                name: String::new(),
                title: None,
            },
            |entry| crate::ops::summary(&entry),
        )
    };
    let mut visible: BTreeMap<String, Option<CommandSummary>> = BTreeMap::new();
    let mut flow_of =
        |store: &Store, flow_run_id: &str| -> Result<Option<CommandSummary>, StoreError> {
            if run_id.is_some_and(|only| only != flow_run_id) {
                return Ok(None);
            }
            if let Some(known) = visible.get(flow_run_id) {
                return Ok(known.clone());
            }
            let summary = match store.run(flow_run_id)? {
                Some(run) => {
                    let origin = crate::ops::origin_of(store, &run)?;
                    caller.reach(&origin).map(|_| CommandSummary {
                        id: run.command_id.clone(),
                        root: root_name(&run.root_id),
                        name: run.name.clone(),
                        title: run.title.clone(),
                    })
                }
                None => None,
            };
            visible.insert(flow_run_id.to_owned(), summary.clone());
            Ok(summary)
        };
    // The plan of each flow's run, from the source it captured, which places its step rows.
    let mut plans: BTreeMap<String, Option<super::plan::Plan>> = BTreeMap::new();
    let mut plan_of = |store: &Store, flow_run_id: &str| -> Option<super::plan::Plan> {
        plans
            .entry(flow_run_id.to_owned())
            .or_insert_with(|| {
                store
                    .run(flow_run_id)
                    .ok()
                    .flatten()
                    .and_then(|run| {
                        store
                            .revision_source(&run.command_id, &run.full_file_revision)
                            .ok()
                            .flatten()
                            .flatten()
                    })
                    .and_then(|bytes| super::parse_plan(&bytes))
                    .map(|(plan, _)| plan)
            })
            .clone()
    };
    // Where the step's rows stand among its flow's: the coordinator's flows hold steps alone,
    // whose rows follow written order.
    let position = |plan: Option<&super::plan::Plan>, step: &str| {
        plan.and_then(|plan| plan.steps.iter().position(|declared| declared.name == step))
            .unwrap_or(usize::MAX)
    };
    let mut items: Vec<(i64, usize, PendingPerson)> = Vec::new();
    let mut files = Files::new(&catalogue);
    for offer in store.open_offers()? {
        if !files.hold(store, &offer)? {
            continue;
        }
        let Some(flow) = flow_of(store, &offer.instance.flow_run_id)? else {
            continue;
        };
        let types = declared_types(&catalogue, &offer.command_id);
        let plan = plan_of(store, &offer.instance.flow_run_id);
        items.push((
            offer.made_at,
            position(plan.as_ref(), &offer.instance.step),
            PendingPerson {
                kind: PendingPersonKind::Offer,
                offer_id: Some(offer.offer_id.clone()),
                run_id: offer.instance.flow_run_id.clone(),
                flow,
                step: offer.instance.step.clone(),
                items: offer.instance.items.clone(),
                item_label: plan
                    .as_ref()
                    .and_then(|plan| offered_label(plan, &offer, &types)),
                child: child_summary(&offer.command_id),
                inputs: Some(shown_inputs(&offer, &types)),
                reason: Some(offer_reason(offer.reason)),
                made_at: to_time(offer.made_at),
                expires_at: to_time(offer.expires.at),
            },
        ));
    }
    for row in store.waiting_steps()? {
        let Some(flow) = flow_of(store, &row.instance.flow_run_id)? else {
            continue;
        };
        let parked_at = row.parked_at.unwrap_or_default();
        let plan = plan_of(store, &row.instance.flow_run_id);
        // The child its step names, from the source the flow's run captured.
        let child = plan
            .as_ref()
            .and_then(|plan| plan.step(&row.instance.step))
            .map(|step| step.child.clone())
            .unwrap_or_default();
        items.push((
            parked_at,
            position(plan.as_ref(), &row.instance.step),
            PendingPerson {
                kind: PendingPersonKind::WaitingStep,
                offer_id: None,
                run_id: row.instance.flow_run_id.clone(),
                flow,
                step: row.instance.step.clone(),
                items: row.instance.items.clone(),
                item_label: None,
                child: child_summary(&child),
                inputs: None,
                reason: None,
                made_at: to_time(parked_at),
                expires_at: to_time(row.until.as_ref().map_or(parked_at, |until| until.at)),
            },
        ));
    }
    // Newest first, then by flow run ID, then in step row order: by the step's place, then its
    // instances in item order.
    items.sort_by(|(a_at, a_place, a), (b_at, b_place, b)| {
        b_at.cmp(a_at)
            .then_with(|| a.run_id.cmp(&b.run_id))
            .then_with(|| a_place.cmp(b_place))
            .then_with(|| a.items.cmp(&b.items))
    });
    Ok(Some(Some(
        items.into_iter().map(|(_, _, item)| item).collect(),
    )))
}

/// `offer.list`: the open offers and the waiting steps parked on the person of the flow runs the
/// caller observes, paged.
pub async fn offer_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(offer_list_inner(shared, caller, params).await)
}

async fn offer_list_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: OfferListParams = parse_params(params)?;
    let paging = Paging::read(
        caller,
        "offer.list",
        &OfferListParams {
            page: None,
            ..params.clone()
        },
        params.page.as_ref(),
    )?;
    let clock = shared.clock.flow_clock();
    let held = Arc::clone(shared);
    let reader = caller.clone();
    let run_id = params.run_id.clone().flatten();
    let listed = shared
        .with_store(move |store| listed(store, &held, &reader, run_id.as_deref(), &clock))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let Some(listed) = listed else {
        return Err(error::simple("run_not_found", "No run has that ID."));
    };
    let Some(items) = listed else {
        return Err(error::error(
            "invalid_params",
            "This run is not a flow\u{2019}s run.",
            Some("/params/run_id"),
            json!({"reason": "not_a_flow"}),
        ));
    };
    let page = paging.take(items);
    to_map(&OfferListResult {
        items: page.items,
        next_cursor: page.next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use overcoil_store::flows::{OfferReason as StoredReason, Reading};
    use overcoil_store::invocation::Commitment;

    use super::*;

    const CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    const KEY: [u8; 32] = [7; 32];

    fn offer(inputs: &BoundInputs) -> OfferRow {
        OfferRow {
            offer_id: "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            instance: Instance::new("run_f", "delete", &[]),
            reason: StoredReason::PersonOffer,
            command_id: CHILD.to_owned(),
            generation: Some(1),
            inputs_json: serde_json::to_string(inputs).unwrap(),
            dedupe_key: None,
            state: OfferState::Open,
            made_at: 0,
            expires: Reading {
                boot: String::new(),
                continuous_ms: 0,
                at: 0,
            },
            closed_at: None,
            taken_run_id: None,
        }
    }

    fn held() -> BoundInputs {
        let mut inputs = BoundInputs::new();
        inputs.insert("path".to_owned(), BoundValue::Text("/tmp/old".to_owned()));
        inputs.insert("count".to_owned(), BoundValue::Integer(3));
        inputs.insert(
            "token".to_owned(),
            BoundValue::Commitment(Commitment {
                commitment: auth::commitment(&KEY, CHILD, "token", "s3cret"),
            }),
        );
        inputs.insert(
            "shape".to_owned(),
            BoundValue::Text(r#"{"n":1}"#.to_owned()),
        );
        inputs
    }

    fn types() -> BTreeMap<String, ParameterType> {
        [
            ("path", ParameterType::Path),
            ("count", ParameterType::Integer),
            ("token", ParameterType::Text),
            ("shape", ParameterType::Json),
        ]
        .into_iter()
        .map(|(name, kind)| (name.to_owned(), kind))
        .collect()
    }

    #[test]
    fn a_taken_offer_requests_its_inputs_with_each_sensitive_one_entered_again() {
        let offer = offer(&held());
        let entered: BTreeMap<String, String> = [("token".to_owned(), "s3cret".to_owned())]
            .into_iter()
            .collect();
        let inputs = request_inputs(&offer, &entered, &types(), &KEY).unwrap();
        assert_eq!(
            Value::Object(inputs),
            json!({"path": "/tmp/old", "count": 3, "token": "s3cret", "shape": {"n": 1}})
        );
    }

    #[test]
    fn a_sensitive_input_entered_wrong_missing_or_extra_is_refused_without_its_value() {
        let offer = offer(&held());
        for entered in [
            vec![("token", "guess")],
            vec![],
            vec![("token", "s3cret"), ("path", "/tmp/old")],
        ] {
            let entered: BTreeMap<String, String> = entered
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect();
            let refused = request_inputs(&offer, &entered, &types(), &KEY).unwrap_err();
            assert_eq!(refused.code, "invalid_params");
            assert_eq!(refused.field.as_deref(), Some("/params/sensitive_inputs"));
            assert!(!serde_json::to_string(&refused).unwrap().contains("guess"));
        }
    }

    /// The label of an offer made by the step `delete`, whose bindings are the YAML `inputs`, in
    /// a fan-out as `issue`, its own or its scope's.
    fn label(inputs: &str, scoped: bool, held: &BoundInputs) -> Option<String> {
        let fan = "for_each: {over: {literal: [a]}, as: issue, max_items: 1}";
        let call = format!("command: {{id: \"{CHILD}\"}}");
        let block = if scoped {
            format!(
                "steps:\n  - id: each\n    {fan}\n    steps:\n      - id: delete\n        \
                 {call}\n        person: offer\n        inputs: {inputs}\n"
            )
        } else {
            format!(
                "steps:\n  - id: delete\n    {fan}\n    {call}\n    person: offer\n    \
                 inputs: {inputs}\n"
            )
        };
        let source = format!(
            "---\novercoil: 2\nid: \"5b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: triage\n\
             title: Triage\nrisk: low\ntimeout_seconds: 60\n---\n\n# Triage\n\nOffers each \
             issue.\n\n## Run\n\n```flow\n{block}```\n"
        );
        let (plan, _) = crate::flows::parse_plan(source.as_bytes()).unwrap();
        offered_label(&plan, &offer(held), &types())
    }

    #[test]
    fn an_offer_is_labelled_by_what_its_inputs_hold_of_its_item() {
        let text = |text: &str| BoundValue::Text(text.to_owned());
        let inputs = |held: Vec<(&str, BoundValue)>| -> BoundInputs {
            held.into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect()
        };
        for scoped in [false, true] {
            // The whole item, by the step rows' rule.
            let whole = "{shape: {each: issue, path: \"\"}, path: {each: issue, path: /id}}";
            assert_eq!(
                label(
                    whole,
                    scoped,
                    &inputs(vec![
                        ("shape", text(r#"{"id":412,"title":" Search\n times out"}"#)),
                        ("path", text("412")),
                    ])
                )
                .as_deref(),
                Some("Search times out")
            );
            // Its members: the title before the ID, whatever their order.
            let members = "{count: {each: issue, path: /id}, path: {each: issue, path: /title}}";
            assert_eq!(
                label(
                    members,
                    scoped,
                    &inputs(vec![
                        ("count", BoundValue::Integer(412)),
                        ("path", text("Search"))
                    ])
                )
                .as_deref(),
                Some("Search")
            );
            // A member that labels nothing, and an input bound to something else.
            let neither = "{path: {each: issue, path: /url}, count: 3}";
            assert_eq!(
                label(
                    neither,
                    scoped,
                    &inputs(vec![
                        ("count", BoundValue::Integer(3)),
                        ("path", text("/tmp"))
                    ])
                ),
                None
            );
        }
    }

    /// The format refuses to bind an item to a sensitive parameter; a commitment is passed over
    /// all the same, so no value of one could be shown.
    #[test]
    fn a_sensitive_input_never_labels_an_offer() {
        assert_eq!(
            label("{token: {each: issue, path: \"\"}}", false, &held()),
            None
        );
    }

    #[test]
    fn an_offers_inputs_are_listed_with_each_sensitive_one_masked() {
        let shown = shown_inputs(&offer(&held()), &types());
        assert_eq!(
            serde_json::to_value(&shown).unwrap(),
            json!({
                "count": 3,
                "path": "/tmp/old",
                "shape": {"n": 1},
                "token": {"masked": true, "param": "token"}
            })
        );
    }
}
