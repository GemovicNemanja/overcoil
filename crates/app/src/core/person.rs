//! What a running flow leaves for the person (`spec/design/core-screens.md`, the decision window:
//! a waiting step and an offer).
//!
//! `offer.list` lists each open offer and each waiting step parked on the person. They are named
//! by the flow runs that left them, read with `run.status` up to the run that started each, and by
//! each flow's graph, which numbers the step and gives the bounds an offer's reason names. Each is
//! read once and again with every full refresh.
//!
//! Opening or skipping a waiting step (`decision.answer_wait`), taking an offer
//! (`decision.take_offer`) and dismissing one (`decision.dismiss_offer`) are the person's
//! decisions, sent on the approval channel alone and none with presence. Opening a waiting step
//! requests its run, whose ordinary confirmation shows next and asks for the target its grant
//! names. Taking an offer is an ordinary run request as the app, under the command's own
//! approval: each sensitive input the offer holds is typed again into a secure field whose value
//! the shell hands to `AppCore::enter_offer_input`, never to an action or the snapshot.

use std::collections::BTreeMap;

use overcoil_protocol::decisions::PendingRequester;
use overcoil_protocol::ops::{
    BoundValue, CommandRunner, InputValue, Inputs, InvocationParams, PendingPerson,
    PendingPersonKind,
};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::{ApprovalChannel, SecretInput};
use super::error::ActionError;
use super::flow_run::Shape;
use super::model::{Model, OfferSheetModel};
use super::state::DecisionPage;
use super::{AppCore, strings};

/// How far up a chain of sub-flows and detached flows the runs that name a flow are read.
pub(super) const MAX_DEPTH: usize = 16;

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Reads `offer.list` and what names what it lists: each flow run it, and each waiting step
    /// run of a flow, names, up to the run that started it, and each such flow's graph. A runtime
    /// that doesn't serve `offer.list`, or refuses it, leaves nothing listed.
    pub(super) fn read_person(&mut self) -> Result<(), ActionError> {
        let listed = match ops::served(ops::offer_list(&mut self.client, None)) {
            Ok(listed) => listed.unwrap_or_default(),
            Err(ClientError::Refused(_)) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let mut named: Vec<String> = listed.iter().map(|item| item.run_id.clone()).collect();
        named.extend(
            self.model
                .pending
                .iter()
                .filter_map(|run| match &run.requested_by {
                    PendingRequester::Step(step) => Some(step.flow_run_id.clone()),
                    PendingRequester::Principal(_) => None,
                }),
        );
        self.model.person.listed = listed;
        named.sort();
        named.dedup();
        for run_id in named {
            self.know_flow_run(&run_id)?;
        }
        Ok(())
    }

    /// Reads a flow run, and the runs up to the one that started it, with each one's flow's
    /// graph, each once. A run the person can't read ends the walk.
    pub(super) fn know_flow_run(&mut self, run_id: &str) -> Result<(), ActionError> {
        let mut next = Some(run_id.to_owned());
        for _ in 0..MAX_DEPTH {
            let Some(id) = next.take() else {
                break;
            };
            if !self.model.person.runs.contains_key(&id) {
                match ops::run_status(&mut self.client, &id) {
                    Ok(status) => {
                        self.model.person.runs.insert(id.clone(), status.run);
                    }
                    Err(ClientError::Refused(_)) => break,
                    Err(error) => return Err(error.into()),
                }
            }
            let Some(run) = self.model.person.runs.get(&id) else {
                break;
            };
            let command = run.command.id.clone();
            next = run.parent.as_ref().map(|parent| parent.run_id.clone());
            if run.flow.is_some() {
                self.know_graph(&command)?;
            }
        }
        Ok(())
    }

    /// Reads a flow's graph once; a runtime that doesn't describe it, or refuses, leaves none.
    pub(super) fn know_graph(&mut self, command_id: &str) -> Result<(), ActionError> {
        if self.model.person.graphs.contains_key(command_id) {
            return Ok(());
        }
        let graph = match ops::served(ops::command_graph(&mut self.client, command_id)) {
            Ok(graph) => graph,
            Err(ClientError::Refused(_)) => None,
            Err(error) => return Err(error.into()),
        };
        self.model
            .person
            .graphs
            .insert(command_id.to_owned(), graph);
        Ok(())
    }

    /// Reads the offer the decision window lists for taking, read again from `offer.list`, with its
    /// command's declarations and the preview of its inputs, a flow's included.
    pub(super) fn open_offer(&mut self, offer_id: &str) -> Result<(), ActionError> {
        self.read_person()?;
        let offer = self
            .model
            .person
            .listed
            .iter()
            .find(|listed| listed.offer_id.as_deref() == Some(offer_id))
            .cloned()
            .ok_or_else(|| ActionError::UnknownOffer(offer_id.to_owned()))?;
        let child = refused_none(ops::command_show(&mut self.client, &offer.child.id))?;
        let _flow_child = child
            .as_ref()
            .and_then(|show| show.authored.as_ref())
            .is_some_and(|authored| authored.runner == CommandRunner::Flow);
        self.model.offer = Some(OfferSheetModel {
            offer,
            child,
            preview: None,
            entered: BTreeMap::new(),
            problem: None,
        });
        self.preview_offer()
    }

    /// Reads the offer's preview for its inputs, a flow's as a command's, with each sensitive one
    /// entered again, typed as its command declares it; one whose sensitive inputs aren't all
    /// entered has none.
    fn preview_offer(&mut self) -> Result<(), ActionError> {
        let Some(sheet) = self.model.offer.as_ref() else {
            return Ok(());
        };
        let params = sheet.child.as_ref().and_then(|child| {
            let inputs = typed_inputs(sheet)?;
            Some(InvocationParams {
                command: sheet.offer.child.id.clone(),
                inputs,
                expected_schema_digest: child.core.schema_digest.clone(),
            })
        });
        let preview = match params {
            Some(params) => match ops::run_preview(&mut self.client, &params) {
                Ok(preview) => Some(preview),
                Err(ClientError::Refused(_)) => None,
                Err(error) => return Err(error.into()),
            },
            None => None,
        };
        if let Some(sheet) = self.model.offer.as_mut() {
            sheet.preview = preview;
        }
        Ok(())
    }

    /// Enters one sensitive input of the open offer again, as the person typed it into its secure
    /// field. The value never enters an action or the snapshot; it leaves only in the frame of
    /// `decision.take_offer`, and in the preview of the run it would request.
    pub fn enter_offer_input(
        &mut self,
        name: String,
        value: SecretInput,
    ) -> Result<(), ActionError> {
        self.model.effects.clear();
        self.model.notice = None;
        let outcome = self.store_offer_input(name, value);
        if let Err(error) = &outcome {
            self.notice_for(error);
        }
        self.rederive();
        outcome
    }

    fn store_offer_input(&mut self, name: String, value: SecretInput) -> Result<(), ActionError> {
        let sheet = self.model.offer.as_mut().ok_or(ActionError::NoOfferOpen)?;
        if !sensitive_names(&sheet.offer).contains(&name) {
            return Err(ActionError::UnknownOfferInput(name));
        }
        if value.is_empty() {
            sheet.entered.remove(&name);
        } else {
            sheet.entered.insert(name, value);
        }
        sheet.problem = None;
        self.preview_offer()
    }
}

/// A refusal read as nothing to show; any other failure passes through.
fn refused_none<T>(result: Result<T, ClientError>) -> Result<Option<T>, ActionError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ClientError::Refused(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// How `decision.answer_wait` names a waiting step's instance, read from its items path as
/// `offer.list` lists it: `item` its last index, and `scope_item` the scope's index before it,
/// which only a path of two indexes holds, a step with its own `for_each` inside a scope with
/// `for_each` (`spec/policy/decisions.md`, `decision.answer_wait`).
pub(crate) fn wait_items(items: &[u16]) -> (Option<u16>, Option<u16>) {
    match items {
        [scope_item, item] => (Some(*scope_item), Some(*item)),
        _ => (None, items.last().copied()),
    }
}

/// The waiting steps `offer.list` lists, in its order.
pub(crate) fn waiting_steps(model: &Model) -> impl Iterator<Item = &PendingPerson> {
    model
        .person
        .listed
        .iter()
        .filter(|listed| listed.kind == PendingPersonKind::WaitingStep)
}

/// The open offers `offer.list` lists, newest first.
pub(crate) fn offers(model: &Model) -> impl Iterator<Item = &PendingPerson> {
    model
        .person
        .listed
        .iter()
        .filter(|listed| listed.kind == PendingPersonKind::Offer && listed.offer_id.is_some())
}

/// The shape of a flow's graph, by its command ID, when one was read.
pub(super) fn shape_of<'m>(model: &'m Model, command_id: &str) -> Shape<'m> {
    Shape::new(model.person.graphs.get(command_id).and_then(Option::as_ref))
}

/// The run that started the chain a flow run belongs to, its origin, by run ID.
pub(crate) fn origin_of<'m>(model: &'m Model, run_id: &'m str) -> &'m str {
    let mut id = run_id;
    for _ in 0..MAX_DEPTH {
        match model
            .person
            .runs
            .get(id)
            .and_then(|run| run.parent.as_ref())
        {
            Some(parent) => id = &parent.run_id,
            None => break,
        }
    }
    id
}

/// "Step 1 of Deploy wonder-core, started by you", from the flow run whose step it is.
/// "Step 1 of Deploy wonder-core": the step and its flow, without who started it.
pub(crate) fn step_of(model: &Model, flow_run_id: &str, step: &str) -> String {
    let Some(flow) = model.person.runs.get(flow_run_id) else {
        return strings::step_of_flow("", strings::A_FLOW);
    };
    let title = model.summary_title(&flow.command);
    strings::step_of_flow(&shape_of(model, &flow.command.id).number(step), &title)
}

/// The names of the sensitive inputs an offer holds, as masks.
fn sensitive_names(offer: &PendingPerson) -> Vec<String> {
    offer
        .inputs
        .iter()
        .flatten()
        .filter(|(_, value)| matches!(value, BoundValue::Masked(_)))
        .map(|(name, _)| name.clone())
        .collect()
}

/// The offer's inputs for a preview: each plain one as the flow bound it, and each sensitive one
/// as the person entered it again, typed as its command declares it; none while one isn't
/// entered or doesn't read as its type.
fn typed_inputs(sheet: &OfferSheetModel) -> Option<Inputs> {
    let declared = sheet
        .child
        .as_ref()
        .and_then(|show| show.authored.as_ref())
        .map(|authored| authored.params.as_slice())
        .unwrap_or_default();
    let mut inputs = Inputs::new();
    for (name, value) in sheet.offer.inputs.iter().flatten() {
        let typed = match value {
            BoundValue::Text(text) => InputValue::Text(text.clone()),
            BoundValue::Integer(number) => InputValue::Integer(*number),
            BoundValue::Boolean(flag) => InputValue::Boolean(*flag),
            BoundValue::Json(json) => InputValue::Json(json.clone()),
            BoundValue::Masked(_) => {
                let entered = sheet.entered.get(name)?.expose();
                let kind = declared
                    .iter()
                    .find(|parameter| parameter.name() == name)
                    .map(overcoil_format::v2::Parameter::parameter_type);
                match kind {
                    Some(overcoil_format::v2::ParameterType::Integer) => {
                        InputValue::Integer(entered.parse().ok()?)
                    }
                    Some(overcoil_format::v2::ParameterType::Boolean) => {
                        InputValue::Boolean(entered.parse().ok()?)
                    }
                    _ => InputValue::Text(entered.to_owned()),
                }
            }
        };
        inputs.insert(name.clone(), typed);
    }
    Some(inputs)
}

/// The page of the first thing a flow run left for the person, by its origin's run ID: a step
/// run waiting for confirmation, a waiting step or an offer of a run whose origin it is, in that
/// order.
pub(crate) fn first_left_by(model: &Model, origin: &str) -> Option<DecisionPage> {
    let pending = model
        .pending
        .iter()
        .find_map(|run| match &run.requested_by {
            PendingRequester::Step(step) if origin_of(model, &step.flow_run_id) == origin => {
                Some(DecisionPage::Run {
                    run_id: run.run_id.clone(),
                })
            }
            _ => None,
        });
    pending
        .or_else(|| {
            waiting_steps(model)
                .find(|listed| origin_of(model, &listed.run_id) == origin)
                .map(|listed| DecisionPage::Step {
                    run_id: listed.run_id.clone(),
                    step: listed.step.clone(),
                    items: listed.items.clone(),
                })
        })
        .or_else(|| {
            offers(model)
                .find(|listed| origin_of(model, &listed.run_id) == origin)
                .and_then(|listed| listed.offer_id.clone())
                .map(|offer_id| DecisionPage::Offer { offer_id })
        })
}
