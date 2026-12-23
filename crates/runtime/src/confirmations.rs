//! The per-run confirmation as a human decision (`spec/policy/decisions.md`): `run.pending`, which
//! puts each run waiting for the person in front of the app with the invocation prepared from
//! current state, `decision.confirm_run`, which carries the person's answer, and the expire
//! transaction, which ends every confirmation that can no longer be used.
//!
//! A confirmation ends without an answer when its lifetime passed (`expired`), or when the run's
//! invocation, prepared again from current state, is refused by a gate or no longer has the
//! fingerprint the confirmation binds (`invalidated`); its run is rejected with
//! `confirmation_expired` either way, or cancelled when the caller gate refuses a withdrawn
//! enrollment. The runtime ends them once a second on its own clock, before it answers
//! `run.pending`, `decision.confirm_run` and `run.request`, and in the same hold on the store as
//! every decision it appends, so no dispatch comes between a decision and what it invalidates.
//!
//! A flow's own run and a flow's step run wait here like any run (`spec/policy/flows.md`, gates):
//! each is prepared again as its own boundary would prepare it, a step run's whose flow stopped
//! is cancelled with the stop recorded, and `run.pending` shows a flow's run by the children it
//! pins and a step run by the flow run and step that requested it.
//!
//! Only the approval endpoint reaches this module. A confirmation authorizes nothing by itself:
//! the dispatch boundary checks every gate again and uses the confirmation only when it is still
//! live and binds the fingerprint recomputed there.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_engine::argv;
use overcoil_engine::bash;
use overcoil_engine::bind::Bound;
use overcoil_engine::bind::Value as InputValue;
use overcoil_format::{RunSetting, Runner};
use overcoil_protocol::decisions::{
    ConfirmRunChoice, ConfirmationPolicy as WirePolicy, DecisionConfirmRunParams,
    DecisionConfirmRunResult, FlowRunner, PendingDispatch, PendingFlowInvocation,
    PendingInvocation, PendingRequester, PendingRun, PinnedChild, Requester, RunAnswer,
    RunPendingParams, RunPendingResult, StepRequester,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{CommandSummary, InputValue as WireValue, ProfileUse, RunState};
use overcoil_protocol::presence::PresenceAssertion;
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{Instance, StoppedBy};
use overcoil_store::instant::to_time;
use overcoil_store::invocation::ConfirmationState;
use overcoil_store::open::Store;
use overcoil_store::runs::{
    self, AnswerOutcome, ConfirmationRow, Ended, ExpireDecision, ExpireFacts, RunRow,
};

use crate::auth;
use crate::chain::ChainView;
use crate::decisions::{self, checked_presence_for};
use crate::error;
use crate::executor::{self, Refused, RunFacts};
use crate::flows::boundary::FlowPrepared;
use crate::flows::{self, FlowStanding, RunningFlows, StepStanding, inputs};
use crate::gates::Prepared;
use crate::ops::{parse_params, recorded_environment};
use crate::server::Shared;
use crate::session::{self, APP_PRINCIPAL_ID};

/// How often the runtime looks for confirmations to end, so an unanswered one ends within a
/// second of its lifetime.
pub const SETTLE_INTERVAL: Duration = Duration::from_secs(1);

/// What preparing a waiting run again from current state gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing<'a> {
    /// The invocation prepared now, by its fingerprint.
    Prepared(&'a str),
    /// A gate refused it. `cancels` is true when the caller gate refused because the requester's
    /// enrollment is no longer current.
    Refused { cancels: bool },
    /// A step run whose flow stopped, which the flow-run caller gate cancels with the stop.
    Stopped(StoppedBy),
}

/// Decides one pending confirmation: past its lifetime it expires; a refused preparation or a
/// changed fingerprint invalidates it; otherwise it can still be used. The confirmation is live
/// through its expiry instant, as at the boundary.
pub fn judge(row: &ConfirmationRow, standing: Standing<'_>, now: i64) -> ExpireDecision {
    let end = |state: ConfirmationState, message: &str| ExpireDecision::End {
        state,
        error_json: rejection(&row.run_id, message),
    };
    if now > row.expires_at {
        return end(
            ConfirmationState::Expired,
            "Nobody answered the confirmation before it expired.",
        );
    }
    match standing {
        Standing::Refused { cancels: true } => ExpireDecision::Cancel { stopped_by: None },
        Standing::Stopped(by) => ExpireDecision::Cancel {
            stopped_by: Some(by),
        },
        Standing::Refused { cancels: false } => end(
            ConfirmationState::Invalidated,
            "The command or its configuration changed before the run was dispatched.",
        ),
        Standing::Prepared(fingerprint)
            if !auth::constant_time_eq(fingerprint.as_bytes(), row.fingerprint.as_bytes()) =>
        {
            end(
                ConfirmationState::Invalidated,
                "The invocation changed before the run was dispatched.",
            )
        }
        Standing::Prepared(_) => ExpireDecision::Keep,
    }
}

/// The confirmation as the lifetime in force for its run bounds it: its expiry, or `lifetime`
/// after it was raised when that comes first. A longer lifetime never extends it, since a
/// loosening applies only to confirmations raised after it.
fn in_force_row(row: &ConfirmationRow, lifetime: i64) -> ConfirmationRow {
    ConfirmationRow {
        expires_at: row.expires_at.min(row.created_at.saturating_add(lifetime)),
        ..row.clone()
    }
}

/// A confirmation nobody answered, ended because the screen locked while
/// `confirmations.drop_on_screen_lock` is on: it ends `expired`, as at its lifetime.
pub fn dropped_on_lock(row: &ConfirmationRow) -> ExpireDecision {
    ExpireDecision::End {
        state: ConfirmationState::Expired,
        error_json: rejection(
            &row.run_id,
            "The screen locked before anyone answered the confirmation, so the run was dropped.",
        ),
    }
}

/// The run's rejection, `confirmation_expired` naming the run.
fn rejection(run_id: &str, message: &str) -> String {
    serde_json::to_string(&expired(run_id, message)).unwrap_or_default()
}

fn expired(run_id: &str, message: &str) -> Box<ProtocolError> {
    error::error(
        "confirmation_expired",
        message,
        None,
        json!({"run_id": run_id}),
    )
}

fn declined(run_id: &str, message: &str) -> Box<ProtocolError> {
    error::error(
        "confirmation_declined",
        message,
        None,
        json!({"run_id": run_id}),
    )
}

fn internal(detail: String) -> Box<ProtocolError> {
    error::error(
        "internal_error",
        "The runtime could not complete the decision.",
        None,
        json!({"incident": detail}),
    )
}

fn store_error(error: StoreError) -> Box<ProtocolError> {
    internal(error.to_string())
}

fn invalid(field: &str, message: &str) -> Box<ProtocolError> {
    error::error("invalid_params", message, Some(field), json!({}))
}

/// Who asked for a waiting run.
pub(crate) enum Asker {
    /// A principal, by the name its enrollment gave it.
    Principal(String),
    /// The flow-run caller, for this step of a flow's run.
    Step(Instance),
}

/// What a waiting run would dispatch, as prepared now.
pub(crate) enum Preparation {
    /// A run of a command, or a step run: the process it starts.
    Process(Box<Prepared>),
    /// A flow's own run, which starts none.
    Flow(Box<FlowPrepared>),
}

/// A run still waiting for the person after the expire transaction, with its invocation as
/// prepared now.
pub(crate) struct Waiting {
    pub run: RunRow,
    pub requester: Asker,
    pub confirmation: ConfirmationRow,
    pub preparation: Preparation,
    /// The bound inputs, a flow's own as a prepared invocation holds them.
    pub bound: Bound,
}

/// A waiting run prepared again from the expire transaction's facts, as its own boundary would
/// prepare it: what it would dispatch, its inputs and, for a step run, its step; or how it stands
/// when it can't be.
type Again = Result<(Preparation, Bound, Option<Instance>), Standing<'static>>;

fn prepare_again(
    shared: &Shared,
    flows: &RunningFlows,
    facts: &ExpireFacts,
    run: &RunRow,
) -> Again {
    if run.requested_by == "flow" {
        return match flows::prepare_step(
            shared,
            flows,
            run,
            &facts.records,
            facts.integrity,
            &facts.profiles,
            executor::unapproved(shared, &facts.exported, &facts.keyed, &facts.declined),
        ) {
            StepStanding::Prepared {
                prepared,
                bound,
                step,
            } => Ok((Preparation::Process(prepared), bound, Some(step))),
            StepStanding::PreparedFlow {
                prepared,
                bound,
                step,
            } => Ok((
                Preparation::Flow(prepared),
                inputs::as_bound(&bound),
                Some(step),
            )),
            StepStanding::Stopped(by) => Err(Standing::Stopped(by)),
            StepStanding::Refused => Err(Standing::Refused { cancels: false }),
        };
    }
    if run.flow {
        return match flows::prepare_flow(
            shared,
            run,
            &facts.records,
            facts.integrity,
            &facts.profiles,
            executor::unapproved(shared, &facts.exported, &facts.keyed, &facts.declined),
        ) {
            FlowStanding::Prepared { prepared, bound } => {
                Ok((Preparation::Flow(prepared), inputs::as_bound(&bound), None))
            }
            FlowStanding::Cancel => Err(Standing::Refused { cancels: true }),
            FlowStanding::Refused => Err(Standing::Refused { cancels: false }),
        };
    }
    match executor::evaluate_run(
        shared,
        &shared.catalogue(),
        run,
        &RunFacts {
            records: &facts.records,
            integrity: facts.integrity,
            profiles: &facts.profiles,
            active_runs: &[],
            queued: 0,
            exported: &facts.exported,
            keyed: &facts.keyed,
            declined: &facts.declined,
        },
        |_, _| Ok(()),
    ) {
        Ok((prepared, bound)) => Ok((Preparation::Process(Box::new(prepared)), bound, None)),
        Err(Refused::Cancel) => Err(Standing::Refused { cancels: true }),
        Err(Refused::Reject(..)) => Err(Standing::Refused { cancels: false }),
    }
}

impl Preparation {
    fn fingerprint(&self) -> &str {
        match self {
            Self::Process(prepared) => &prepared.fingerprint,
            Self::Flow(prepared) => &prepared.fingerprint,
        }
    }
}

/// The expire transaction, with the runtime's judgment of each pending confirmation inside it.
/// Answers every run still in `awaiting_confirmation` afterwards, oldest request first.
pub(crate) fn settle(
    shared: &Shared,
    store: &mut Store,
    now: i64,
) -> Result<Vec<Waiting>, StoreError> {
    settle_with(shared, store, now, |_, _| None)
}

/// [`settle`], with `also` able to end one more confirmation that is otherwise still usable.
fn settle_with(
    shared: &Shared,
    store: &mut Store,
    now: i64,
    mut also: impl FnMut(&RunRow, &ConfirmationRow) -> Option<ExpireDecision>,
) -> Result<Vec<Waiting>, StoreError> {
    let mut waiting = Vec::new();
    // Read in this hold on the store, before the transaction, so a step run is prepared from its
    // flow's rows as they stand when the transaction reads the rest; only a step run needs them.
    let flows = if store.step_run_awaits_confirmation()? {
        RunningFlows::read(shared, store)?
    } else {
        RunningFlows::default()
    };
    // The settings file's safety values in force, the chain's: a shorter lifetime than a
    // confirmation was raised with ends it sooner, and a locked screen ends every one waiting
    // when `confirmations.drop_on_screen_lock` says so.
    let mut held: Option<(crate::presence_settings::InForce, bool)> = None;
    let ended = store.expire_confirmations(
        now,
        |facts, run, row| {
            let (in_force, screen_locked) = held.get_or_insert_with(|| {
                let in_force = crate::presence_settings::InForce::of_records(&facts.records);
                let locked = in_force.drops_on_screen_lock() && shared.screen_lock.locked();
                (in_force, locked)
            });
            let screen_locked = *screen_locked;
            let again = prepare_again(shared, &flows, facts, run);
            let standing = match &again {
                Ok((preparation, ..)) => Standing::Prepared(preparation.fingerprint()),
                Err(standing) => *standing,
            };
            let client = run
                .requester()
                .filter(|id| *id != APP_PRINCIPAL_ID)
                .and_then(|id| ChainView::new(&facts.records).enrollment(id))
                .map(|enrollment| enrollment.payload.name);
            let row = &in_force_row(
                row,
                in_force.lifetime_of(shared, &run.command_id, client.as_deref()),
            );
            let decision = match judge(row, standing, now) {
                ExpireDecision::Keep if screen_locked && run.state == "awaiting_confirmation" => {
                    dropped_on_lock(row)
                }
                ExpireDecision::Keep => also(run, row).unwrap_or(ExpireDecision::Keep),
                decision => decision,
            };
            if decision == ExpireDecision::Keep
                && run.state == "awaiting_confirmation"
                && let Ok((preparation, bound, step)) = again
            {
                let requester = match step {
                    Some(step) => Asker::Step(step),
                    // The app principal has no enrollment record; its name is the one its hello
                    // gives it.
                    None => Asker::Principal(match run.requester() {
                        Some(APP_PRINCIPAL_ID) => session::app_principal().name,
                        id => id
                            .and_then(|id| ChainView::new(&facts.records).enrollment(id))
                            .map(|enrollment| enrollment.payload.name)
                            .unwrap_or_default(),
                    }),
                };
                waiting.push(Waiting {
                    run: run.clone(),
                    requester,
                    confirmation: row.clone(),
                    preparation,
                    bound,
                });
            }
            decision
        },
        &mut runs::never,
    )?;
    forget(shared, &ended);
    Ok(waiting)
}

/// Drops what the runtime held for runs that ended before their boundary: their preparations,
/// and a flow's run's inputs.
fn forget(shared: &Shared, ended: &[Ended]) {
    {
        let mut preparations = shared
            .preparations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for run in ended {
            preparations.remove(&run.run_id);
        }
    }
    let ids: Vec<&str> = ended.iter().map(|run| run.run_id.as_str()).collect();
    flows::forget_inputs(shared, &ids);
}

/// [`settle`] on the store's blocking thread, as the executor's tick runs it.
pub(crate) async fn settle_now(shared: &Arc<Shared>) -> Result<(), String> {
    let owner = Arc::clone(shared);
    let now = shared.now_ms();
    shared
        .with_store(move |store| settle(&owner, store, now).map(|_| ()))
        .await?
        .map_err(|e| e.to_string())
}

/// `run.pending`: every run waiting for the person, each with the invocation prepared from
/// current state after the confirmations that can no longer be used were ended.
pub(crate) async fn pending(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: RunPendingParams = parse_params(params)?;
    let owner = Arc::clone(shared);
    let now = shared.now_ms();
    let waiting = shared
        .with_store(move |store| settle(&owner, store, now))
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    let runs = waiting
        .iter()
        .map(|waiting| pending_run(shared, waiting))
        .collect::<Result<Vec<_>, _>>()?;
    to_map(&RunPendingResult { runs })
}

fn to_map<T: serde::Serialize>(value: &T) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(internal("serialize".to_owned())),
    }
}

/// One waiting run as the person sees it: sensitive inputs with their values, which only the app
/// receives and nothing logs, and no environment value or secret. A step run names the flow run
/// and step that requested it; a flow's own run shows the children it pins and its deadline.
fn pending_run(shared: &Shared, waiting: &Waiting) -> Result<PendingRun, Box<ProtocolError>> {
    let Waiting {
        run,
        requester,
        confirmation,
        preparation,
        bound,
    } = waiting;
    let root = shared
        .roots()
        .iter()
        .find(|registered| registered.root.root_id == run.root_id)
        .map_or(run.root_id.clone(), |registered| {
            registered.root.name.clone()
        });
    let target: Option<Map<String, Value>> =
        serde_json::from_str(&confirmation.target_json).map_err(|e| internal(e.to_string()))?;
    Ok(PendingRun {
        run_id: run.run_id.clone(),
        command: CommandSummary {
            id: run.command_id.clone(),
            root,
            name: run.name.clone(),
            title: run.title.clone(),
        },
        requested_by: match requester {
            Asker::Principal(name) => PendingRequester::Principal(Requester {
                principal_id: run.requester().unwrap_or_default().to_owned(),
                name: name.clone(),
            }),
            Asker::Step(step) => PendingRequester::Step(StepRequester {
                flow_run_id: step.flow_run_id.clone(),
                step: step.step.clone(),
                items: step.items.clone(),
            }),
        },
        requested_at: to_time(run.requested_at),
        expires_at: to_time(confirmation.expires_at),
        policy: if confirmation.policy == "confirm_target" {
            WirePolicy::ConfirmTarget
        } else {
            WirePolicy::Confirm
        },
        run_setting: run_setting(waiting),
        inputs: bound
            .iter()
            .map(|(name, input)| {
                let value = match &input.value {
                    InputValue::Text(text) => WireValue::Text(text.clone()),
                    InputValue::Integer(n) => WireValue::Integer(*n),
                    InputValue::Boolean(b) => WireValue::Boolean(*b),
                    InputValue::Json(value) => WireValue::Json(value.clone()),
                };
                (name.clone(), value)
            })
            .collect(),
        invocation: match preparation {
            Preparation::Process(prepared) => {
                PendingDispatch::Process(pending_process(prepared, bound)?)
            }
            Preparation::Flow(prepared) => PendingDispatch::Flow(PendingFlowInvocation {
                runner: FlowRunner::Flow,
                children: prepared
                    .invocation
                    .children
                    .iter()
                    .flatten()
                    .map(|pin| PinnedChild {
                        command_id: pin.command_id.clone(),
                        executable_digest: pin.executable_digest.clone(),
                        generation: pin.generation,
                    })
                    .collect(),
                timeout_seconds: u64::from(prepared.timeout_seconds),
            }),
        },
        target,
        invocation_fingerprint: confirmation.fingerprint.clone(),
    })
}

/// The process a waiting run would start, with the argument list as the run will receive it,
/// sensitive values included: this answer goes to the app alone (`spec/policy/decisions.md`). A
/// `bash` run's script file doesn't exist yet, so its list stops at the flags.
fn pending_process(
    prepared: &Prepared,
    bound: &Bound,
) -> Result<PendingInvocation, Box<ProtocolError>> {
    let invocation = &prepared.invocation;
    let executable = prepared.executable.to_string_lossy().into_owned();
    let argv: Vec<String> = match prepared.command.run.runner {
        Runner::Argv => {
            let program = argv::arguments(&prepared.command.run.argv, bound)
                .map(|arguments| arguments.program)
                .map_err(|_| internal("the argv block names an unbound parameter".to_owned()))?;
            std::iter::once(program)
                .chain(prepared.args.iter().cloned())
                .collect()
        }
        Runner::Bash => std::iter::once(executable.clone())
            .chain(bash::FLAGS.iter().map(|flag| (*flag).to_owned()))
            .collect(),
    };
    Ok(PendingInvocation {
        runner: prepared.command.run.runner,
        executable,
        argv,
        cwd: prepared.cwd.to_string_lossy().into_owned(),
        environment: recorded_environment(invocation),
        profiles: invocation
            .profiles
            .iter()
            .flatten()
            .map(|used| ProfileUse {
                name: used.name.clone(),
                revision: used.revision,
            })
            .collect(),
        timeout_seconds: u64::from(invocation.timeout_seconds),
    })
}

fn is_fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What the answer did, or the refusal it got.
enum Answered {
    Recorded(RunState),
    Refused(Box<ProtocolError>),
}

/// `decision.confirm_run`: the person's answer to one waiting run, checked in the order
/// `spec/policy/decisions.md` gives after the confirmations that can no longer be used were
/// ended.
pub(crate) async fn confirm_run(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    // No target is typed: the decision window names it, and a response is refused whatever the
    // run's admission recorded (`spec/policy/approval.md`, admissions recorded under the run
    // policies).
    if params.get("target").is_some_and(|target| !target.is_null()) {
        return Err(invalid(
            "/params/target",
            "A confirmation carries no target response; target is null.",
        ));
    }
    if let Some(presence) = params
        .get("presence")
        .filter(|presence| !presence.is_null())
        && serde_json::from_value::<PresenceAssertion>(presence.clone()).is_err()
    {
        return Err(invalid(
            "/params/presence",
            "The presence assertion doesn\u{2019}t have the assertion\u{2019}s shape.",
        ));
    }
    let params: DecisionConfirmRunParams = parse_params(params)?;
    if !is_fingerprint(&params.invocation_fingerprint) {
        return Err(invalid(
            "/params/invocation_fingerprint",
            "An invocation fingerprint is 64 lowercase hexadecimal digits.",
        ));
    }
    let owner = Arc::clone(shared);
    let now = shared.now_ms();
    let answer = params.answer;
    let run_id = params.run_id.clone();
    let answered = shared
        .with_store(move |store| answer_in(&owner, store, &params, now))
        .await
        .map_err(internal)??;
    match answered {
        Answered::Recorded(state) => {
            // A confirmed run meets the queue, and a declined step run's flow moves on.
            shared.executor.notify_one();
            to_map(&DecisionConfirmRunResult {
                run_id,
                answer,
                state,
                answered_at: to_time(now),
            })
        }
        Answered::Refused(refusal) => Err(refusal),
    }
}

/// The waiting run a decision about `run_id` answers, after the expire transaction: the run as
/// [`settle`] left it waiting, or the refusal for one that names no run or isn't waiting.
fn waiting_run(
    shared: &Shared,
    store: &mut Store,
    run_id: &str,
    now: i64,
) -> Result<Result<Waiting, Box<ProtocolError>>, StoreError> {
    let waiting = settle(shared, store, now)?;
    let Some(run) = store.run(run_id)? else {
        return Ok(Err(error::simple("run_not_found", "No run has that ID.")));
    };
    if let Some(current) = waiting.into_iter().find(|w| w.run.run_id == run.run_id) {
        return Ok(Ok(current));
    }
    let declined_before = store
        .confirmation(run_id)?
        .is_some_and(|row| row.state == "declined");
    Ok(Err(if declined_before {
        declined(run_id, "The person already declined this run.")
    } else {
        expired(run_id, "This run is no longer waiting for an answer.")
    }))
}

/// Ends the run's pending confirmation `invalidated` and rejects the run, because the answer or
/// the challenge named an invocation that is not the one pending, and answers the refusal.
fn invalidate_mismatch(
    shared: &Shared,
    store: &mut Store,
    run_id: &str,
    now: i64,
) -> Result<Box<ProtocolError>, StoreError> {
    settle_with(shared, store, now, |run, _| {
        (run.run_id == run_id).then(|| ExpireDecision::End {
            state: ConfirmationState::Invalidated,
            error_json: rejection(
                run_id,
                "The confirmation named an invocation that is not the one pending.",
            ),
        })
    })?;
    Ok(expired(
        run_id,
        "The invocation you saw is not the one pending; the run was rejected.",
    ))
}

/// `decision.challenge`'s checks for a `confirm_run` member, the ones `decision.confirm_run` runs
/// before presence: the fingerprint's form, the run waiting, and the fingerprint the person saw
/// being the pending one, a mismatch rejecting the run as the decision's own check does. Answers
/// the invocation fingerprint, which is the challenge's decision fingerprint, and when the
/// confirmation expires, which the challenge never outlives.
pub(crate) fn challenged(
    shared: &Shared,
    store: &mut Store,
    choice: &ConfirmRunChoice,
    now: i64,
) -> Result<(String, i64), Box<ProtocolError>> {
    if !is_fingerprint(&choice.invocation_fingerprint) {
        return Err(invalid(
            "/params/confirm_run/invocation_fingerprint",
            "An invocation fingerprint is 64 lowercase hexadecimal digits.",
        ));
    }
    let current = waiting_run(shared, store, &choice.run_id, now).map_err(store_error)??;
    if !auth::constant_time_eq(
        choice.invocation_fingerprint.as_bytes(),
        current.confirmation.fingerprint.as_bytes(),
    ) {
        return Err(invalidate_mismatch(shared, store, &choice.run_id, now).map_err(store_error)?);
    }
    Ok((
        current.confirmation.fingerprint,
        current.confirmation.expires_at,
    ))
}

/// The run setting the waiting run proceeds under, read through the recorded policies
/// (`gates::run_setting`), which `run.pending` reports.
fn run_setting(waiting: &Waiting) -> RunSetting {
    match &waiting.preparation {
        Preparation::Process(prepared) => prepared.run_setting(),
        Preparation::Flow(prepared) => prepared.run_setting(),
    }
}

/// Whether the waiting run's confirmation needs presence: a `touch_id` run's does.
fn needs_presence(waiting: &Waiting) -> bool {
    run_setting(waiting) == RunSetting::TouchId
}

/// The answer under the store's one writer: the expire transaction, then the checks, then the
/// confirm or decline transaction, which consumes the assertion's challenge.
fn answer_in(
    shared: &Shared,
    store: &mut Store,
    params: &DecisionConfirmRunParams,
    now: i64,
) -> Result<Answered, Box<ProtocolError>> {
    let run_id = params.run_id.as_str();
    let current = match waiting_run(shared, store, run_id, now).map_err(store_error)? {
        Ok(current) => current,
        Err(refusal) => return Ok(Answered::Refused(refusal)),
    };
    let fingerprint = current.confirmation.fingerprint.as_str();
    if params.answer == RunAnswer::Decline {
        // A decline authorizes nothing and needs no presence; an assertion it carries anyway is
        // checked against the invocation pending, whatever fingerprint the decline names.
        let challenge = checked_presence_for(
            shared,
            store,
            false,
            params.presence.as_ref(),
            fingerprint,
            Some(run_id),
            now,
        )?;
        return decline(
            shared,
            store,
            run_id,
            "The person declined this run.",
            challenge.as_deref(),
            now,
        )
        .map_err(decisions::store_error);
    }
    if !auth::constant_time_eq(
        params.invocation_fingerprint.as_bytes(),
        fingerprint.as_bytes(),
    ) {
        // The person saw an invocation that is not the one pending: the confirmation can no
        // longer be answered.
        let refusal = invalidate_mismatch(shared, store, run_id, now).map_err(store_error)?;
        return Ok(Answered::Refused(refusal));
    }
    // A `touch_id` run's confirmation carries an assertion bound to its invocation fingerprint
    // and issued for this run; a refusal leaves the confirmation pending.
    let challenge = checked_presence_for(
        shared,
        store,
        needs_presence(&current),
        params.presence.as_ref(),
        fingerprint,
        Some(run_id),
        now,
    )?;
    Ok(
        match store
            .confirm_run_consuming(run_id, now, challenge.as_deref(), &mut runs::never)
            .map_err(decisions::store_error)?
        {
            AnswerOutcome::Recorded => Answered::Recorded(RunState::Queued),
            AnswerOutcome::NotWaiting => Answered::Refused(expired(
                run_id,
                "This run is no longer waiting for an answer.",
            )),
        },
    )
}

/// The decline transaction; a declined run's preparation is dropped with it.
fn decline(
    shared: &Shared,
    store: &mut Store,
    run_id: &str,
    message: &str,
    challenge: Option<&str>,
    now: i64,
) -> Result<Answered, StoreError> {
    let error_json = serde_json::to_string(&declined(run_id, message)).unwrap_or_default();
    Ok(
        match store.decline_run_consuming(run_id, &error_json, now, challenge)? {
            AnswerOutcome::Recorded => {
                forget(
                    shared,
                    &[Ended {
                        run_id: run_id.to_owned(),
                        state: "rejected".to_owned(),
                    }],
                );
                Answered::Recorded(RunState::Rejected)
            }
            AnswerOutcome::NotWaiting => Answered::Refused(expired(
                run_id,
                "This run is no longer waiting for an answer.",
            )),
        },
    )
}
