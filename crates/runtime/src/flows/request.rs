//! A flow's run requested (`spec/protocol/operations.md`, `run.request`): by a client through
//! `run.request`, whose reference names a flow or a service, or in process by a debug build's
//! test entry (`crate::debug_only`). Both take the request transaction any run's request takes. A
//! flow's own gates decide its run, and its bound inputs are held for its life; a service, which
//! runs only in a flow's scope, is refused before anything is recorded. A version 2 work command's
//! run is requested as a version 1 command's is (`crate::ops::run_request`), so this entry refuses
//! one with `not_a_flow`.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Composition, Entry};
use overcoil_engine::bind;
use overcoil_format::{Document, v2};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{CommandSummary, InvocationParams, RunRequestResult};
use overcoil_store::flows::TakeOutcome;
use overcoil_store::instant::to_time;
use overcoil_store::runs::{self, NewRun, Request, RequestDecision, RequestOutcome};

use super::boundary::{self, FlowFacts};
use super::{flow_checks, inputs, raise};
use crate::confirmations;
use crate::error;
use crate::gates;
use crate::ops::{Answer, Caller, run_state, to_map};
use crate::server::Shared;

fn internal(detail: impl std::fmt::Display) -> Box<ProtocolError> {
    error::error(
        "internal_error",
        "The runtime could not complete the request.",
        None,
        json!({"incident": detail.to_string()}),
    )
}

/// What a request of a flow asks for.
pub(crate) struct Asked<'a> {
    pub principal_id: &'a str,
    /// The ID the flow declares.
    pub command_id: &'a str,
    pub supplied: &'a Map<String, Value>,
    /// The schema digest the client expects the flow to declare.
    pub expected_schema_digest: Option<&'a str>,
    pub request_id: &'a str,
    /// The digest of the request's parameters, which a replay of its request ID must repeat.
    pub params_digest: String,
    /// The open offer the request takes (`decision.take_offer`), marked taken in the commit that
    /// records the run; none for any other request.
    pub offer_id: Option<&'a str>,
}

/// What a request of a flow did: the run it recorded or replayed, with its refusal when a gate
/// refused it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Requested {
    pub run_id: String,
    pub state: String,
    pub replayed: bool,
    pub command: CommandSummary,
    pub requested_at: i64,
    /// When the confirmation the run waits for expires; none for a run that waits for none.
    pub confirmation_expires_at: Option<i64>,
    /// The refusal a gate recorded on the run, which names it.
    pub refusal: Option<Box<ProtocolError>>,
}

/// `run.request` of the flow or service that claims `command_id`, as `crate::ops::run_request`
/// serves a command: the refusals before anything is recorded, then the request transaction,
/// answering the run's ID and state or the refusal that names it. A flow the person approved
/// nothing for is refused with `not_approved`, and one that uses a member the coordinator
/// doesn't run with `unsupported_format_version`; each is recorded as a rejected run that never
/// starts. A request that takes the offer `taking` marks it taken in the commit that records the
/// run, refused or not, except that one refused with `already_running` records nothing and
/// leaves the offer open.
pub(crate) async fn answer(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
    request_id: &str,
    command_id: &str,
    taking: Option<&str>,
) -> Answer {
    let mut deduplicated = false;
    let result = requested(shared, caller, params, request_id, command_id, taking)
        .await
        .and_then(|requested| {
            deduplicated = requested.replayed;
            if let Some(refusal) = requested.refusal {
                return Err(refusal);
            }
            to_map(&RunRequestResult {
                run_id: requested.run_id,
                state: run_state(&requested.state),
                command: requested.command,
                requested_at: to_time(requested.requested_at),
                confirmation_expires_at: requested.confirmation_expires_at.map(to_time),
            })
        });
    Answer {
        result,
        request_id: Some(request_id.to_owned()),
        deduplicated: Some(deduplicated),
    }
}

async fn requested(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
    request_id: &str,
    command_id: &str,
    taking: Option<&str>,
) -> Result<Requested, Box<ProtocolError>> {
    let parsed: InvocationParams = crate::ops::parse_params(params)?;
    let supplied = params
        .get("inputs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    request(
        shared,
        &Asked {
            principal_id: &caller.principal.principal_id,
            command_id,
            supplied: &supplied,
            expected_schema_digest: parsed.expected_schema_digest.as_deref(),
            request_id,
            params_digest: crate::digests::sha256_hex(
                Value::Object(params.clone()).to_string().as_bytes(),
            ),
            offer_id: taking,
        },
    )
    .await
}

/// The present version 2 file among the files that claim an ID: a flow before any other file,
/// since a flow is what the coordinator runs, and among several flows the first, whose
/// valid-definition gate refuses it with `identity_conflict`, as it refuses any conflict.
fn preferred<'a>(entries: &[&'a Entry]) -> Option<&'a Entry> {
    let present = || {
        entries
            .iter()
            .filter(|entry| entry.is_present() && entry.version_2.is_some())
    };
    present()
        .find(|entry| entry.flow().is_some())
        .or_else(|| present().next())
        .copied()
}

/// The refusal of a service's request: a service runs only in a flow's scope, which the
/// flow-run caller requests (`spec/protocol/operations.md`, `run.request`).
pub(crate) fn service_only() -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        "A service runs only in a flow\u{2019}s scope.",
        Some("/params/command"),
        json!({"reason": "service_only"}),
    )
}

/// The refusal of a version 2 work command by this entry, which requests flows alone.
fn work_command() -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        "A version 2 work command is requested as any command is.",
        Some("/params/command"),
        json!({"reason": "not_a_flow"}),
    )
}

/// A flow's gates at its request, from the facts the request transaction read: its boundary as
/// a forecast, then the checks that no other run of the flow is ahead of it and the queue has
/// room. A verification's flow case is decided the same way, its own runs left out of the runs
/// ahead.
#[expect(
    clippy::too_many_arguments,
    reason = "the flow's gates read every one of these facts, as FlowFacts lists them"
)]
pub(crate) fn at_request(
    shared: &Shared,
    catalogue: &overcoil_catalogue::Catalogue,
    composition: &Composition,
    entry: &Entry,
    facts: &runs::RequestFacts,
    principal_id: &str,
    bound: &bind::BoundVersion2,
    flow_id: &str,
) -> Result<boundary::FlowPrepared, Box<ProtocolError>> {
    let flow_facts = FlowFacts {
        entry,
        catalogue,
        composition,
        records: &facts.records,
        integrity: facts.integrity,
        profiles: &facts.profiles,
        principal_id,
        schedule_id: None,
        inputs: bound,
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        full_disk_access: shared.access.check(),
        captured_digest: None,
        step: None,
        unattended: false,
        basis: None,
        unapproved: crate::executor::unapproved(
            shared,
            &facts.exported,
            &facts.keyed,
            &facts.declined,
        ),
    };
    let prepared = boundary::evaluate(&flow_facts)?;
    flow_checks(
        shared,
        &facts.records,
        &facts.active_runs,
        Some(facts.queued),
        flow_id,
    )?;
    Ok(prepared)
}

/// The request transaction for a flow's run, as `run.request` records any run: the run with its
/// captured revision and digests and its masked inputs, then every gate, a refusal recorded on the
/// run. A flow's own gates decide its run, and its bound inputs are held for its life. A flow's
/// run no scope covers waits for the person's confirmation, as any run requested by hand does,
/// and the app is told of it. A request that takes an offer marks it taken in the same commit,
/// and one whose commit finds the offer no longer open records nothing and is `offer_closed`.
pub(crate) async fn request(
    shared: &Arc<Shared>,
    asked: &Asked<'_>,
) -> Result<Requested, Box<ProtocolError>> {
    let command_id = asked.command_id;
    let not_found = || error::simple("command_not_found", "No command has that ID.");
    let catalogue = shared.catalogue();
    let entry = preferred(&catalogue.by_id(command_id)).ok_or_else(not_found)?;
    let Some(command) = entry.version_2.as_deref() else {
        return Err(not_found());
    };
    match command.kind {
        v2::Kind::Service => return Err(service_only()),
        v2::Kind::Work => return Err(work_command()),
        v2::Kind::Flow => {}
    }
    let document = Document::V2(Box::new(command.clone()));
    let schema_digest = document.schema_digest();
    if let Some(expected) = asked.expected_schema_digest
        && expected != schema_digest
    {
        return Err(error::error(
            "stale_schema",
            "The command\u{2019}s parameter declarations changed.",
            Some("/params/expected_schema_digest"),
            json!({"current_schema_digest": schema_digest}),
        ));
    }
    let params = command.frontmatter.params.clone().unwrap_or_default();
    let supplied: BTreeMap<String, Value> = asked
        .supplied
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let bound = bind::bind_version_2(&params, &supplied).map_err(gates::bind_error)?;
    let recorded_inputs = inputs::as_bound(&bound);
    let name = command.frontmatter.name.clone();
    let title = Some(command.frontmatter.title.clone());
    let command = CommandSummary {
        id: command_id.to_owned(),
        root: entry.root.name.clone(),
        name: name.clone(),
        title: title.clone(),
    };
    let now = shared.now_ms();
    let run_id = crate::ops::new_id(shared, "run_")?;
    let confirmation_id = crate::ops::new_id(shared, "cfm_")?;
    let new_run = NewRun {
        run_id: run_id.clone(),
        command_id: command_id.to_owned(),
        root_id: entry.root.root_id.clone(),
        path: entry.path.clone(),
        name: name.clone(),
        title,
        principal_id: asked.principal_id.to_owned(),
        request_id: asked.request_id.to_owned(),
        requested_at: now,
        full_file_revision: overcoil_format::full_file_revision(&entry.bytes),
        executable_digest: document.executable_digest(),
        schema_digest,
        inputs_json: serde_json::to_string(&gates::masked_inputs(&recorded_inputs))
            .map_err(internal)?,
        flow: true,
    };
    let store_request = Request {
        principal_id: asked.principal_id.to_owned(),
        request_id: asked.request_id.to_owned(),
        op: "run.request".to_owned(),
        params_digest: asked.params_digest.clone(),
        submitted_at: now,
    };
    let forget = || {
        shared
            .flow_inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run_id);
    };
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(run_id.clone(), bound.clone());
    let lifetime = crate::presence_settings::lifetime_read(
        shared,
        command_id.to_owned(),
        Some(asked.principal_id.to_owned()),
    )
    .await;
    let decide_with = Arc::clone(shared);
    let principal = asked.principal_id.to_owned();
    let checked_id = command_id.to_owned();
    let entry_at = (entry.root.name.clone(), entry.path.clone());
    let offer = asked.offer_id.map(str::to_owned);
    let stored = shared
        .with_store(move |store| {
            // A drained runtime takes no new run from any principal, as `run.request` refuses
            // one; read in this hold on the store, which `decision.drain` sets its flag in, so a
            // drain answered while the request was prepared records nothing.
            if decide_with.is_draining() {
                return (Ok(None), Some(crate::session::draining()));
            }
            // A confirmation that can no longer be used ends first, so its run stops holding the
            // flow's active slot.
            if let Err(error) = confirmations::settle(&decide_with, store, now) {
                return (Err(error), None);
            }
            let catalogue = decide_with.catalogue();
            if let Some(entry) = super::flow_entry(&catalogue, &checked_id)
                && let Err(error) =
                    crate::unapproved::store_presets(&decide_with, store, &catalogue, entry, now)
            {
                return (Err(error), None);
            }
            let mut refusal: Option<Box<ProtocolError>> = None;
            // A run of the offer's child is ahead: the offer stays open and nothing is recorded.
            let left_open = std::cell::Cell::new(false);
            let decide = |facts: &runs::RequestFacts| {
                let catalogue = decide_with.catalogue();
                let composition = Composition::from_catalogue(&catalogue);
                let decided = match catalogue
                    .entries
                    .iter()
                    .find(|entry| (entry.root.name.clone(), entry.path.clone()) == entry_at)
                {
                    None => Err(not_found()),
                    Some(entry) => at_request(
                        &decide_with,
                        &catalogue,
                        &composition,
                        entry,
                        facts,
                        &principal,
                        &bound,
                        &checked_id,
                    ),
                };
                if let Ok(prepared) = &decided {
                    crate::executor::hold_basis(
                        &decide_with,
                        &new_run.run_id,
                        prepared.without_approval,
                    );
                }
                match decided {
                    Err(mut error) => {
                        if super::person::leaves_open(offer.as_deref(), &error) {
                            left_open.set(true);
                        } else {
                            error
                                .details
                                .insert("run_id".to_owned(), Value::String(new_run.run_id.clone()));
                        }
                        let error_json = serde_json::to_string(&error).unwrap_or_default();
                        refusal = Some(error);
                        RequestDecision::Rejected { error_json }
                    }
                    Ok(prepared) if prepared.covered => RequestDecision::Queued,
                    Ok(prepared) => RequestDecision::AwaitingConfirmation(raise(
                        confirmation_id,
                        &prepared.fingerprint,
                        prepared.policy,
                        prepared.target.as_ref(),
                        now,
                        lifetime,
                    )),
                }
            };
            let outcome = match offer.as_deref() {
                None => store
                    .request_run(&store_request, &new_run, decide, &mut runs::never)
                    .map(Some),
                Some(offer_id) => store
                    .take_offer(
                        offer_id,
                        &store_request,
                        &new_run,
                        |facts| {
                            let decision = decide(facts);
                            (!left_open.get()).then_some(decision)
                        },
                        &mut overcoil_store::flows::never,
                    )
                    .map(|taken| match taken {
                        TakeOutcome::NotOpen | TakeOutcome::LeftOpen => None,
                        TakeOutcome::Request(outcome) => Some(outcome),
                    }),
            };
            (outcome, refusal)
        })
        .await;
    // A request that recorded nothing holds no inputs.
    let (outcome, refusal) = stored.inspect_err(|_| forget()).map_err(internal)?;
    let outcome = outcome.inspect_err(|_| forget()).map_err(internal)?;
    // Nothing was recorded: the drain's refusal, an offer left open behind a run of its child, or
    // one no longer open.
    let Some(outcome) = outcome else {
        forget();
        if let Some(refusal) = refusal {
            return Err(refusal);
        }
        return Err(
            super::person::offer_closed_now(shared, asked.offer_id.unwrap_or_default()).await,
        );
    };
    match outcome {
        RequestOutcome::Created { state } => {
            let mut confirmation_expires_at = None;
            if state == "awaiting_confirmation" {
                // The person is asked in the app; the notice names the flow and never an input.
                shared.post_waiting_run(&run_id, &name).await;
                confirmation_expires_at = Some(now.saturating_add(lifetime));
            } else if state != "queued" {
                forget();
            }
            shared.executor.notify_one();
            Ok(Requested {
                run_id,
                state,
                replayed: false,
                command,
                requested_at: now,
                confirmation_expires_at,
                refusal,
            })
        }
        RequestOutcome::Replayed(earlier) => {
            forget();
            let refusal = earlier.rejection_json.as_deref().map(|text| {
                serde_json::from_str(text).unwrap_or_else(|_| {
                    error::simple("internal_error", "The earlier rejection could not be read.")
                })
            });
            Ok(Requested {
                run_id: earlier.run_id,
                state: earlier.state,
                replayed: true,
                command,
                requested_at: earlier.requested_at,
                confirmation_expires_at: None,
                refusal,
            })
        }
        RequestOutcome::Conflict { op } => {
            forget();
            Err(error::error(
                "request_id_conflict",
                "This request ID was used with different parameters.",
                Some("/request_id"),
                json!({"op": op}),
            ))
        }
    }
}
