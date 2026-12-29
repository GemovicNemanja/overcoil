//! A flow's steps as clients read and stop them (`spec/protocol/operations.md`, step rows,
//! `run.steps` and `run.cancel` with `step`).
//!
//! **Rows.** One row for each instance of each step, service and scope of the flow's block, in
//! the order `command.graph` lists them: each step, and after a scope its services and its inner
//! steps; the instances of one step in item order. An instance the coordinator recorded is read
//! from its rows; a step not yet taken up has a pending row of its own, and a service or an inner
//! step of a fan-out scope one in each of the scope's items it wasn't taken up in, which appear
//! once the scope's list was read. The block is read from the revision
//! the flow's run names, which the store keeps while the run's payloads are kept, or from the
//! catalogue's file while it holds the same executable digest. When neither holds it any more,
//! the recorded instances are listed in the order they were recorded, each as a call step.
//!
//! **Watching them.** A `run.watch` of a flow's run reads the rows as the subscription opens and
//! again after each commit that may change one ([`rows_now`]), and sends `run.step` for each row
//! that differs from what it last saw (`subscriptions::RunWatch`).
//!
//! **Stopping a step.** `run.cancel` with `step` cancels the runs in flight of the named
//! instances through the `flow.cancel` transaction, as cancelling one step run does, and settles
//! nothing itself.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_catalogue::Catalogue;
use overcoil_format::v2::{FlowGraph, FlowStep, StepBody};
use overcoil_format::{Document, parse_document, v2};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    CancelOutcome, DuplicateOf, OfferState, RunCancelParams, RunCancelResult, RunStepsParams,
    RunStepsResult, StepAttempt, StepKind, StepLane, StepRow, StepRunCancel, StepSettled,
    StepWaiting, WaitingOn,
};
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{
    AttemptRow, FlowCancelOutcome, Instance, InstanceRow, Lane, OfferRow, ParkedOn, Settlement,
    StepRunRow, never,
};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::runs::{ConfirmationRow, RunRow};

use crate::error;
use crate::executor;
use crate::observation;
use crate::ops::{Answer, Caller, Paging, answer, parse_params, run_state, task_outcome, to_map};
use crate::server::Shared;

use super::ItemLabels;

fn internal(detail: impl std::fmt::Display) -> Box<ProtocolError> {
    error::error(
        "internal_error",
        "The runtime could not complete the request.",
        None,
        json!({"incident": detail.to_string()}),
    )
}

/// `invalid_params` with reason `not_a_flow` for a run that is no flow's.
fn not_a_flow() -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        "This run is not a flow\u{2019}s run.",
        Some("/params/run_id"),
        json!({"reason": "not_a_flow"}),
    )
}

/// One step, service or scope the block declares, where the rows list it and `command.graph`
/// lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Declared {
    pub name: String,
    pub kind: StepKind,
    /// Whether the step has `for_each`, so its row as a whole precedes its items' rows.
    pub fans_out: bool,
    /// Whether the scope around it fans out, so its instances are the scope's items'.
    pub in_fan_out: bool,
    /// The steps of its list it follows, by its `needs` or by default.
    pub follows: Vec<String>,
    /// The scope whose list holds it; none at the top level. A service names its scope too,
    /// though it is in no list.
    pub scope: Option<String>,
    /// Its child's ID; none for a scope.
    pub child: Option<String>,
    /// Whether it is a clean-up step, which also waits for every step of its list that isn't one.
    pub always: bool,
    pub detached: bool,
    /// How many of its items may be live at once, for a step with `for_each`.
    pub max_parallel: Option<u32>,
}

impl Declared {
    /// How many indexes an instance's items path has: one for the fan-out scope around it, and
    /// one for its own `for_each`.
    pub fn depth(&self) -> usize {
        usize::from(self.in_fan_out) + usize::from(self.fans_out)
    }
}

fn follows(step: &FlowStep, before: Option<&FlowStep>) -> Vec<String> {
    match &step.needs {
        Some(needs) => needs.iter().map(|name| name.name.clone()).collect(),
        None => before
            .map(|step| step.id.name.clone())
            .into_iter()
            .collect(),
    }
}

/// A call step's child, by the step's `command` or `flow`.
fn child(step: &FlowStep) -> Option<String> {
    match &step.body {
        StepBody::Command(child) | StepBody::Flow(child) => Some(child.id.clone()),
        StepBody::Scope(_) => None,
    }
}

/// A step as the block declares it, in the scope `scope`, after `before` in its list.
fn step_of(
    step: &FlowStep,
    before: Option<&FlowStep>,
    scope: Option<&str>,
    in_fan_out: bool,
) -> Declared {
    Declared {
        name: step.id.name.clone(),
        kind: match step.body {
            StepBody::Scope(_) => StepKind::Scope,
            StepBody::Command(_) | StepBody::Flow(_) => StepKind::Call,
        },
        fans_out: step.for_each.is_some(),
        in_fan_out,
        follows: follows(step, before),
        scope: scope.map(str::to_owned),
        child: child(step),
        always: step.always,
        detached: step.detach.is_some(),
        max_parallel: step.for_each.as_ref().map(|fan| fan.max_parallel),
    }
}

/// The block's steps, services and scopes in the order the rows list them.
pub(crate) fn declared(graph: &FlowGraph) -> Vec<Declared> {
    let mut all = Vec::new();
    for (index, step) in graph.steps.iter().enumerate() {
        let before = index.checked_sub(1).and_then(|i| graph.steps.get(i));
        all.push(step_of(step, before, None, false));
        if let StepBody::Scope(scope) = &step.body {
            let fans_out = step.for_each.is_some();
            let name = Some(step.id.name.as_str());
            for service in &scope.services {
                all.push(Declared {
                    name: service.id.name.clone(),
                    kind: StepKind::Service,
                    fans_out: false,
                    in_fan_out: fans_out,
                    follows: Vec::new(),
                    scope: name.map(str::to_owned),
                    child: Some(service.command.id.clone()),
                    always: false,
                    detached: false,
                    max_parallel: None,
                });
            }
            for (inner_index, inner) in scope.steps.iter().enumerate() {
                let inner_before = inner_index.checked_sub(1).and_then(|i| scope.steps.get(i));
                all.push(step_of(inner, inner_before, name, fans_out));
            }
        }
    }
    all
}

/// The flow block of a parsed flow file, when it holds one, with the flow's `max_parallel`.
fn graph_of(document: Option<Document>) -> Option<(FlowGraph, u32)> {
    match document {
        Some(Document::V2(flow)) => match flow.run {
            v2::Run::Flow(block) => Some((block.graph, flow.frontmatter.max_parallel.unwrap_or(1))),
            v2::Run::Process(_) => None,
        },
        _ => None,
    }
}

/// What the rows of one flow's run are read from, in one hold on the store.
pub(crate) struct Facts {
    pub run: RunRow,
    pub declared: Option<Vec<Declared>>,
    /// How many of the flow's step runs may be live at once.
    pub max_parallel: u32,
    pub instances: Vec<InstanceRow>,
    pub step_runs: Vec<StepRunRow>,
    /// Every step run's row, by run ID.
    pub runs: HashMap<String, RunRow>,
    /// A poll's attempt records, by its run's ID.
    pub attempts: HashMap<String, Vec<AttemptRow>>,
    pub offers: Vec<OfferRow>,
    /// The confirmation of each step run waiting for one, by run ID.
    pub confirmations: HashMap<String, ConfirmationRow>,
    /// The runs ahead of each queued step run, by run ID: those of its command outside its flow,
    /// then the other runs holding one of its `exclusive` names.
    pub ahead: HashMap<String, Vec<String>>,
    /// The labels of its fan-out items whose values the reader read; none unless it read them.
    pub labels: ItemLabels,
}

/// What one flow file's bytes hold: the executable digest of the document they parse to, and
/// its block's steps with its `max_parallel` when it is a flow.
#[derive(Clone)]
struct Parsed {
    digest: Option<String>,
    block: Option<(Vec<Declared>, u32)>,
}

/// The flow file a reader of one run's rows last parsed, so a `run.watch` that reads them again
/// after each change parses the file again only when the bytes it reads differ.
#[derive(Default)]
pub(crate) struct ParsedFile {
    last: Option<(Vec<u8>, Parsed)>,
}

impl ParsedFile {
    fn of(&mut self, bytes: &[u8]) -> Parsed {
        if let Some((held, parsed)) = &self.last
            && held.as_slice() == bytes
        {
            return parsed.clone();
        }
        let document = parse_document(bytes).document;
        let parsed = Parsed {
            digest: document.as_ref().map(Document::executable_digest),
            block: graph_of(document).map(|(graph, max_parallel)| (declared(&graph), max_parallel)),
        };
        self.last = Some((bytes.to_vec(), parsed.clone()));
        parsed
    }
}

/// The block a flow's run runs, as its steps with its `max_parallel`: the revision its run
/// names, or the catalogue's file while it holds the same executable digest.
fn block_of(
    store: &Store,
    catalogue: &Catalogue,
    run: &RunRow,
    file: &mut ParsedFile,
) -> Result<Option<(Vec<Declared>, u32)>, StoreError> {
    if let Some(Some(bytes)) = store.revision_source(&run.command_id, &run.full_file_revision)?
        && let Some(block) = file.of(&bytes).block
    {
        return Ok(Some(block));
    }
    Ok(catalogue
        .entries
        .iter()
        .filter(|entry| entry.root.root_id == run.root_id && entry.path == run.path)
        .find_map(|entry| {
            let parsed = file.of(&entry.bytes);
            if parsed.digest.as_deref() == Some(run.executable_digest.as_str()) {
                parsed.block
            } else {
                None
            }
        }))
}

impl Facts {
    /// Reads the rows of the flow's run `run`.
    pub(crate) fn read(
        store: &Store,
        catalogue: &Catalogue,
        run: RunRow,
    ) -> Result<Self, StoreError> {
        Self::read_with(store, catalogue, run, &mut ParsedFile::default())
    }

    /// Reads the rows of the flow's run `run`, parsing its flow file only when its bytes differ
    /// from those `file` last parsed.
    fn read_with(
        store: &Store,
        catalogue: &Catalogue,
        run: RunRow,
        file: &mut ParsedFile,
    ) -> Result<Self, StoreError> {
        let block = block_of(store, catalogue, &run, file)?;
        let max_parallel = block.as_ref().map_or(1, |(_, max_parallel)| *max_parallel);
        let declared = block.map(|(declared, _)| declared);
        let instances = store.flow_instances(&run.run_id)?;
        let step_runs = store.flow_step_runs(&run.run_id)?;
        let own: Vec<&str> = step_runs.iter().map(|step| step.run_id.as_str()).collect();
        let mut runs = HashMap::new();
        let mut attempts = HashMap::new();
        let mut confirmations = HashMap::new();
        let mut ahead = HashMap::new();
        for step_run in &step_runs {
            let Some(row) = store.run(&step_run.run_id)? else {
                continue;
            };
            let recorded = store.poll_attempts(&step_run.run_id)?;
            if !recorded.is_empty() {
                attempts.insert(step_run.run_id.clone(), recorded);
            }
            match row.state.as_str() {
                "awaiting_confirmation" => {
                    if let Some(confirmation) = store.confirmation(&step_run.run_id)? {
                        confirmations.insert(step_run.run_id.clone(), confirmation);
                    }
                }
                "queued" => {
                    let outside: Vec<String> = store
                        .runs_ahead(&step_run.run_id)?
                        .into_iter()
                        .filter(|run_id| !own.contains(&run_id.as_str()))
                        .collect();
                    let mut waits_for: Vec<String> = if outside.is_empty() {
                        Vec::new()
                    } else {
                        super::runs_waited_for(
                            &store.records()?,
                            &row.command_id,
                            &outside,
                            &store.beside(&step_run.run_id, &outside)?,
                        )
                        .into_iter()
                        .cloned()
                        .collect()
                    };
                    // The other runs holding one of its `exclusive` names, each named once.
                    let names = store
                        .revision_source(&row.command_id, &row.full_file_revision)?
                        .flatten()
                        .map(|source| super::exclusive::names(&source))
                        .unwrap_or_default();
                    let others = store.other_runs_ahead(&step_run.run_id)?;
                    for holder in super::exclusive::holders(&names, &others) {
                        if !waits_for.iter().any(|named| named == holder) {
                            waits_for.push(holder.to_owned());
                        }
                    }
                    ahead.insert(step_run.run_id.clone(), waits_for);
                }
                _ => {}
            }
            runs.insert(step_run.run_id.clone(), row);
        }
        Ok(Self {
            offers: store.flow_offers(&run.run_id)?,
            run,
            declared,
            max_parallel,
            instances,
            step_runs,
            runs,
            attempts,
            confirmations,
            ahead,
            labels: ItemLabels::new(),
        })
    }

    /// Every row, in the order `run.steps` lists them.
    pub(crate) fn rows(&self) -> Vec<StepRow> {
        let Some(declared) = &self.declared else {
            return self
                .instances
                .iter()
                .map(|instance| self.row(instance, StepKind::Call, false))
                .collect();
        };
        let mut rows = Vec::new();
        for step in declared {
            let instances: Vec<&InstanceRow> = self
                .instances
                .iter()
                .filter(|row| row.instance.step == step.name)
                .collect();
            // Where it has an instance in each of its scope's items, or its one place.
            let places = if step.in_fan_out {
                self.scope_items(step)
            } else {
                vec![Vec::new()]
            };
            let mut listed: Vec<(Vec<u16>, Option<&InstanceRow>)> = instances
                .iter()
                .map(|row| (row.instance.items.clone(), Some(*row)))
                .collect();
            for at in places {
                if !instances.iter().any(|row| row.instance.items == at) {
                    listed.push((at, None));
                }
            }
            listed.sort_by(|a, b| a.0.cmp(&b.0));
            for (at, instance) in listed {
                rows.push(match instance {
                    Some(instance) => {
                        let whole = step.fans_out && at.len() < step.depth();
                        StepRow {
                            item_label: self.item_label(step, &at),
                            ..self.row(instance, step.kind, whole)
                        }
                    }
                    None => self.not_begun(step, &at),
                });
            }
        }
        rows
    }

    /// The label of the item the last index of `at` counts for an instance of `step`: its own
    /// fan-out's item for an item of its own, otherwise the item of the fan-out scope around it.
    fn item_label(&self, step: &Declared, at: &[u16]) -> Option<String> {
        let key = if step.fans_out && at.len() == step.depth() {
            (step.name.clone(), at.to_vec())
        } else {
            (step.scope.clone()?, vec![*at.first()?])
        };
        self.labels.get(&key).cloned()
    }

    /// The items path of each item of the fan-out scope around `step`, in item order, once its
    /// list was read.
    fn scope_items(&self, step: &Declared) -> Vec<Vec<u16>> {
        let mut items: Vec<Vec<u16>> = self
            .instances
            .iter()
            .filter(|row| {
                Some(row.instance.step.as_str()) == step.scope.as_deref()
                    && row.instance.items.len() == 1
            })
            .map(|row| row.instance.items.clone())
            .collect();
        items.sort();
        items
    }

    /// Whether `step` settled in the scope item `at`: its row there settled, or at the top level,
    /// where `at` is empty, every row of it, and it has one.
    fn settled(&self, step: &str, at: &[u16]) -> bool {
        let mut rows = self
            .instances
            .iter()
            .filter(|row| row.instance.step == step && (at.is_empty() || row.instance.items == at))
            .peekable();
        rows.peek().is_some() && rows.all(|row| row.lane == Lane::Settled)
    }

    /// What a service or an inner step not taken up in the scope item `at` waits on, once the
    /// steps of its list it follows settled there: the scope item's leases while it waits for
    /// them, and an inner step the item's services while one of them hasn't reported ready,
    /// naming their runs there. A scope item that hasn't begun is a step it waits on.
    fn waits_on_scope(&self, step: &Declared, at: &[u16]) -> Option<StepWaiting> {
        let scope = step.scope.as_deref()?;
        let waits = |on: WaitingOn, run_ids: Vec<String>| {
            Some(StepWaiting {
                on,
                until: None,
                run_ids,
            })
        };
        let Some(row) = self
            .instances
            .iter()
            .find(|row| row.instance.step == scope && row.instance.items == at)
        else {
            return waits(WaitingOn::Steps, Vec::new());
        };
        if row.lane == Lane::Settled {
            return None;
        }
        if row.lease_wait_at.is_some() {
            return waits(WaitingOn::Lease, Vec::new());
        }
        if step.kind == StepKind::Service {
            return None;
        }
        let services: Vec<&Declared> = self
            .declared
            .iter()
            .flatten()
            .filter(|other| {
                other.kind == StepKind::Service && other.scope.as_deref() == Some(scope)
            })
            .collect();
        let mut run_ids = Vec::new();
        let mut ready = true;
        for service in services {
            let latest = self
                .instances
                .iter()
                .find(|row| row.instance.step == service.name && row.instance.items == at)
                .and_then(|row| self.runs_of(&row.instance).last().copied());
            match latest {
                Some(run) if run.ready_at.is_some() => {}
                Some(run) => {
                    ready = false;
                    run_ids.push(run.run_id.clone());
                }
                None => ready = false,
            }
        }
        (!ready)
            .then(|| waits(WaitingOn::Readiness, run_ids))
            .flatten()
    }

    /// The pending row at `at` of a step not taken up there: it waits for the steps it follows
    /// while any of them hasn't settled there, and a clean-up step for every step of its list
    /// that isn't one; then a service or an inner step for its scope's item
    /// ([`Facts::waits_on_scope`]). A fan-out's is its row as a whole.
    fn not_begun(&self, step: &Declared, at: &[u16]) -> StepRow {
        let list = self
            .declared
            .iter()
            .flatten()
            .filter(|other| {
                step.always
                    && !other.always
                    && other.kind != StepKind::Service
                    && other.scope == step.scope
            })
            .map(|other| &other.name);
        let waiting = if step
            .follows
            .iter()
            .chain(list)
            .any(|followed| !self.settled(followed, at))
        {
            Some(StepWaiting {
                on: WaitingOn::Steps,
                until: None,
                run_ids: Vec::new(),
            })
        } else {
            self.waits_on_scope(step, at)
        };
        StepRow {
            step: step.name.clone(),
            kind: step.kind,
            items: at.to_vec(),
            item_label: self.item_label(step, at),
            fans_out: step.fans_out,
            lane: StepLane::Pending,
            waiting,
            settled: None,
            reason: None,
            failed: None,
            run_id: None,
            run_state: None,
            task_status: None,
            attempts: Vec::new(),
            offer_id: None,
            offer_state: None,
            handed_off_run_id: None,
            duplicate_of: None,
            began_at: None,
            settled_at: None,
        }
    }

    /// The runs of an instance that aren't detached, in attempt and claim order.
    fn runs_of(&self, instance: &Instance) -> Vec<&StepRunRow> {
        let mut runs: Vec<&StepRunRow> = self
            .step_runs
            .iter()
            .filter(|run| run.instance == *instance && !run.detached())
            .collect();
        runs.sort_by_key(|run| (run.attempt, run.claim));
        runs
    }

    fn attempts_of(&self, runs: &[&StepRunRow]) -> Vec<StepAttempt> {
        let mut attempts = Vec::new();
        for step_run in runs {
            if let Some(recorded) = self.attempts.get(&step_run.run_id) {
                attempts.extend(recorded.iter().map(|attempt| StepAttempt {
                    attempt: u64::from(attempt.attempt),
                    claim: attempt.claim,
                    run_id: attempt.run_id.clone(),
                    state: run_state(&attempt.state),
                    started_at: attempt.started_at.map(to_time),
                    ended_at: attempt.ended_at.map(to_time),
                    until_held: attempt.until_held,
                }));
            } else if let Some(row) = self.runs.get(&step_run.run_id) {
                attempts.push(StepAttempt {
                    attempt: u64::from(step_run.attempt),
                    claim: step_run.claim,
                    run_id: step_run.run_id.clone(),
                    state: run_state(&row.state),
                    started_at: row.started_at.map(to_time),
                    ended_at: row.ended_at.map(to_time),
                    until_held: None,
                });
            }
        }
        attempts
    }

    /// Whether a pending call step's instance waits for a place under its flow's `max_parallel`,
    /// counting each live instance of a call step, or, for an item of a fan-out, under its
    /// fan-out's, counting its items in the same scope item. A fan-out step's row as a whole holds
    /// no run and waits on its items. A fan-out scope's item waits for a place under its scope's
    /// `max_parallel` until it is among that many of the scope's items that haven't settled, in
    /// item order.
    fn at_max_parallel(&self, row: &InstanceRow) -> bool {
        let Some(step) = self
            .declared
            .iter()
            .flatten()
            .find(|step| step.name == row.instance.step)
        else {
            return false;
        };
        if step.kind == StepKind::Scope {
            let Some(max) = step.max_parallel.filter(|_| row.instance.items.len() == 1) else {
                return false;
            };
            let mut items: Vec<&InstanceRow> = self
                .instances
                .iter()
                .filter(|other| {
                    other.instance.step == step.name
                        && other.instance.items.len() == 1
                        && other.lane != Lane::Settled
                })
                .collect();
            items.sort_by(|a, b| a.instance.items.cmp(&b.instance.items));
            return !items
                .iter()
                .take(usize::try_from(max).unwrap_or(usize::MAX))
                .any(|other| other.instance.items == row.instance.items);
        }
        if step.kind != StepKind::Call || row.instance.items.len() < step.depth() {
            return false;
        }
        let calls: Vec<&str> = self
            .declared
            .iter()
            .flatten()
            .filter(|step| step.kind == StepKind::Call)
            .map(|step| step.name.as_str())
            .collect();
        let live = |of: &dyn Fn(&InstanceRow) -> bool| {
            self.instances
                .iter()
                .filter(|other| other.lane == Lane::Active && of(other))
                .count()
        };
        let flow_live = live(&|other| calls.contains(&other.instance.step.as_str()));
        let flow_max = usize::try_from(self.max_parallel).unwrap_or(usize::MAX);
        // The items of the same fan-out: the same step, one index below the same row as a whole.
        let whole = row.instance.items.split_last().map(|(_, whole)| whole);
        let items_full = step.fans_out
            && step.max_parallel.is_some_and(|max| {
                live(&|other| {
                    other.instance.step == step.name
                        && other.instance.items.split_last().map(|(_, whole)| whole) == whole
                }) >= usize::try_from(max).unwrap_or(usize::MAX)
            });
        flow_live >= flow_max || items_full
    }

    /// What an instance that hasn't settled waits on. A service's queued run waits for no place
    /// under the running cap, which it never takes.
    fn waiting(&self, row: &InstanceRow, kind: StepKind) -> Option<StepWaiting> {
        let waits = |on: WaitingOn, until: Option<i64>, run_ids: Vec<String>| {
            Some(StepWaiting {
                on,
                until: until.map(to_time),
                run_ids,
            })
        };
        match row.lane {
            Lane::Settled => None,
            Lane::Pending if row.lease_wait_at.is_some() => {
                waits(WaitingOn::Lease, None, Vec::new())
            }
            Lane::Pending => self
                .at_max_parallel(row)
                .then(|| waits(WaitingOn::MaxParallel, None, Vec::new()))
                .flatten(),
            Lane::Parked => match row.parked_on {
                Some(ParkedOn::Person) => waits(
                    WaitingOn::Person,
                    row.until.as_ref().map(|until| until.at),
                    Vec::new(),
                ),
                Some(ParkedOn::NextAttempt) => waits(
                    WaitingOn::NextAttempt,
                    row.until.as_ref().map(|until| until.at),
                    Vec::new(),
                ),
                None => None,
            },
            Lane::Active => {
                let run_id = row.active_run_id.as_ref()?;
                match self.runs.get(run_id)?.state.as_str() {
                    "awaiting_confirmation" => waits(
                        WaitingOn::Confirmation,
                        self.confirmations
                            .get(run_id)
                            .map(|confirmation| confirmation.expires_at),
                        vec![run_id.clone()],
                    ),
                    "queued" => match self.ahead.get(run_id) {
                        Some(ahead) if !ahead.is_empty() => {
                            waits(WaitingOn::RunAhead, None, ahead.clone())
                        }
                        _ if kind == StepKind::Service => None,
                        _ => waits(WaitingOn::RunningLimit, None, Vec::new()),
                    },
                    _ => None,
                }
            }
        }
    }

    fn row(&self, row: &InstanceRow, kind: StepKind, whole: bool) -> StepRow {
        let runs = self.runs_of(&row.instance);
        let latest = runs.last().and_then(|run| self.runs.get(&run.run_id));
        let offer = self
            .offers
            .iter()
            .rfind(|offer| offer.instance == row.instance);
        let handed_off = self
            .step_runs
            .iter()
            .find(|run| run.instance == row.instance && run.detached())
            .map(|run| run.run_id.clone());
        let duplicate_of = (row.duplicate_of_run_id.is_some()
            || row.duplicate_of_offer_id.is_some())
        .then(|| DuplicateOf {
            run_id: row.duplicate_of_run_id.clone(),
            offer_id: row.duplicate_of_offer_id.clone(),
        });
        StepRow {
            step: row.instance.step.clone(),
            kind,
            items: row.instance.items.clone(),
            item_label: None,
            fans_out: whole,
            lane: lane(row.lane),
            waiting: self.waiting(row, kind),
            settled: row.settlement.map(settled),
            reason: row
                .settlement
                .and_then(Settlement::reason)
                .map(str::to_owned),
            failed: row.settlement.map(Settlement::failed),
            run_id: latest.map(|run| run.run_id.clone()),
            run_state: latest.map(|run| run_state(&run.state)),
            task_status: latest
                .and_then(task_outcome)
                .and_then(|outcome| outcome.status),
            attempts: self.attempts_of(&runs),
            offer_id: offer.map(|offer| offer.offer_id.clone()),
            offer_state: offer.map(|offer| offer_state(offer.state)),
            handed_off_run_id: handed_off,
            duplicate_of,
            began_at: row.began_at.map(to_time),
            settled_at: row.settled_at.map(to_time),
        }
    }
}

/// The longest label an item's value gives, in characters (`spec/protocol/operations.md`, step
/// rows).
const LABEL_MAX: usize = 80;

/// The members of an object item whose value labels it, the first one present winning.
const LABEL_MEMBERS: [&str; 4] = ["label", "name", "title", "id"];

/// The label an item's value gives (`spec/protocol/operations.md`, step rows): a string itself,
/// a number or a boolean its JSON text, an object its first labelling member that holds a string
/// or a number; white space and control characters trimmed and each run of them inside one
/// space, and a label over [`LABEL_MAX`] characters cut to one fewer with an ellipsis. None for
/// any other value, or one with nothing left.
pub(crate) fn label_of(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(_) | Value::Bool(_) => value.to_string(),
        Value::Object(members) => {
            return LABEL_MEMBERS
                .iter()
                .find_map(|name| match members.get(*name)? {
                    held @ (Value::String(_) | Value::Number(_)) => label_of(held),
                    _ => None,
                });
        }
        Value::Null | Value::Array(_) => return None,
    };
    let blank = |c: char| c.is_whitespace() || c.is_control();
    let words: Vec<&str> = text.split(blank).filter(|word| !word.is_empty()).collect();
    let label = words.join(" ");
    if label.is_empty() {
        return None;
    }
    if label.chars().count() <= LABEL_MAX {
        return Some(label);
    }
    let cut: String = label.chars().take(LABEL_MAX - 1).collect();
    let mut cut = cut.trim_end().to_owned();
    cut.push('\u{2026}');
    Some(cut)
}

fn lane(lane: Lane) -> StepLane {
    match lane {
        Lane::Pending => StepLane::Pending,
        Lane::Parked => StepLane::Parked,
        Lane::Active => StepLane::Active,
        Lane::Settled => StepLane::Settled,
    }
}

fn settled(settlement: Settlement) -> StepSettled {
    match settlement {
        Settlement::Ran { .. } => StepSettled::Ran,
        Settlement::Skipped(_) => StepSettled::Skipped,
        Settlement::Offered(_) => StepSettled::Offered,
        Settlement::HandedOff => StepSettled::HandedOff,
        Settlement::Refused(_) => StepSettled::Refused,
    }
}

fn offer_state(state: overcoil_store::flows::OfferState) -> OfferState {
    use overcoil_store::flows::OfferState as Stored;
    match state {
        Stored::Open => OfferState::Open,
        Stored::Taken => OfferState::Taken,
        Stored::Dismissed => OfferState::Dismissed,
        Stored::Expired => OfferState::Expired,
        Stored::ChildChanged => OfferState::ChildChanged,
    }
}

/// The step rows of the flow's run `run_id` as the store holds them now, which a `run.watch` of
/// it compares to send `run.step`, with the flow file `file` as this read left it. Unlike
/// `run.steps`, the read closes no offer: a watch reports what commits wrote. No rows when the
/// run is gone or the store can't be read.
pub(crate) async fn rows_now(
    shared: &Arc<Shared>,
    run_id: &str,
    file: ParsedFile,
) -> (Option<Vec<StepRow>>, ParsedFile) {
    let catalogue = shared.catalogue();
    let labels = super::item_labels(shared, run_id).await;
    let run_id = run_id.to_owned();
    let read = shared
        .with_store(move |store| {
            let mut file = file;
            let rows = match store.run(&run_id) {
                Ok(Some(run)) => Facts::read_with(store, &catalogue, run, &mut file)
                    .ok()
                    .map(|facts| Facts { labels, ..facts }.rows()),
                _ => None,
            };
            (rows, file)
        })
        .await;
    read.unwrap_or_default()
}

/// `run.steps`: the step rows of a flow's run the caller reads, as it reads the run's record.
pub async fn run_steps(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(run_steps_inner(shared, caller, params).await)
}

async fn run_steps_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: RunStepsParams = parse_params(params)?;
    let paging = Paging::read(
        caller,
        "run.steps",
        &RunStepsParams {
            page: None,
            ..params.clone()
        },
        params.page.as_ref(),
    )?;
    let run = crate::ops::visible_run(shared, caller, params.run_id.clone()).await?;
    if !run.flow {
        return Err(not_a_flow());
    }
    let catalogue = shared.catalogue();
    let clock = shared.clock.flow_clock();
    let labels = super::item_labels(shared, run.run_id.as_str()).await;
    let held = Arc::clone(shared);
    let facts = shared
        .with_store(move |store| {
            // An offer that ended shows how it closed (`spec/storage/transactions.md`,
            // offer.close).
            super::person::close_offers(&held, store, &clock)?;
            Facts::read(store, &catalogue, run)
        })
        .await
        .map_err(internal)?
        .map_err(internal)?;
    let facts = Facts { labels, ..facts };
    let page = paging.take(facts.rows());
    to_map(&RunStepsResult {
        run_id: facts.run.run_id.clone(),
        state: run_state(&facts.run.state),
        items: page.items,
        next_cursor: page.next_cursor,
    })
}

/// The instances of `step` a `run.cancel` names: with `items`, the one instance at that items
/// path; otherwise every instance of the step the flow recorded. The step must be one the
/// flow's block declares, and `items` as long as its fan-out depth.
fn named_instances(
    facts: &Facts,
    step: &str,
    items: Option<&[u16]>,
) -> Result<Vec<Instance>, Box<ProtocolError>> {
    let recorded = facts
        .instances
        .iter()
        .filter(|row| row.instance.step == step)
        .map(|row| row.instance.clone());
    let depth = match &facts.declared {
        Some(declared) => declared
            .iter()
            .find(|declared| declared.name == step)
            .map(Declared::depth),
        None => facts
            .instances
            .iter()
            .filter(|row| row.instance.step == step)
            .map(|row| row.instance.items.len())
            .max(),
    };
    let Some(depth) = depth else {
        return Err(error::error(
            "invalid_params",
            format!("The flow declares no step {step}."),
            Some("/params/step"),
            json!({}),
        ));
    };
    match items {
        None => Ok(recorded.collect()),
        Some(items) if items.len() == depth => Ok(recorded
            .filter(|instance| instance.items == items)
            .collect()),
        Some(_) => Err(error::error(
            "invalid_params",
            format!("The step {step} is named by {depth} item indexes."),
            Some("/params/items"),
            json!({}),
        )),
    }
}

/// `run.cancel` with `step`: the runs in flight of the named instances of the flow's run, each
/// cancelled as `run.cancel` cancels a run, through one `flow.cancel` commit.
pub(crate) async fn cancel_step(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &RunCancelParams,
    step: &str,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let (run, origin, _) =
        crate::ops::reached_with_origin(shared, caller, params.run_id.clone()).await?;
    if let Err(capability) =
        observation::cancels(&caller.principal.capabilities, caller.requested(&origin))
    {
        return Err(error::error(
            "capability_denied",
            format!(
                "Cancelling a run another requested needs {}.",
                capability.as_str()
            ),
            None,
            json!({"capability": capability.as_str()}),
        ));
    }
    if !run.flow {
        return Err(not_a_flow());
    }
    let items = params.items.clone().flatten();
    let catalogue = shared.catalogue();
    let principal = caller.principal.principal_id.clone();
    let at = shared.now_ms();
    let held = Arc::clone(shared);
    let step = step.to_owned();
    let outcome = shared
        .with_store(move |store| {
            let facts = Facts::read(store, &catalogue, run)?;
            let instances = match named_instances(&facts, &step, items.as_deref()) {
                Ok(instances) => instances,
                Err(refusal) => return Ok(Err(refusal)),
            };
            let flow_run_id = facts.run.run_id.clone();
            let outcome = if instances.is_empty() {
                FlowCancelOutcome::NotRunning
            } else {
                store.cancel_flow(
                    &flow_run_id,
                    Some(&instances),
                    Some(&principal),
                    at,
                    &mut never,
                )?
            };
            let mut reached = Vec::new();
            if let FlowCancelOutcome::Cancelled {
                step_runs,
                already_requested,
                ..
            } = outcome
            {
                let live: Vec<String> = step_runs
                    .iter()
                    .filter(|run| !run.ended)
                    .map(|run| run.run_id.clone())
                    .collect();
                crate::flows::stop_runs(&held, &live);
                for run in step_runs.iter().filter(|run| run.ended) {
                    held.preparations
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&run.run_id);
                    executor::notify_ended(&held, store, &run.run_id);
                }
                held.executor.notify_one();
                for run in &step_runs {
                    reached.push((
                        run.run_id.clone(),
                        CancelOutcome::Requested,
                        Some(run.ended),
                    ));
                }
                for run_id in already_requested {
                    let before = store
                        .run(&run_id)?
                        .and_then(|row| row.cancel_before_dispatch);
                    reached.push((run_id, CancelOutcome::AlreadyRequested, before));
                }
            }
            // Each run of the named instances reached, in the order its instance is listed, with
            // its state now. The runs a `flow` step's sub-flow stopped with it are its own, which
            // `step_runs` doesn't list.
            let order = |run_id: &str| {
                facts
                    .step_runs
                    .iter()
                    .find(|step_run| step_run.run_id == run_id)
                    .and_then(|step_run| {
                        instances
                            .iter()
                            .position(|instance| *instance == step_run.instance)
                    })
            };
            reached.retain(|(run_id, _, _)| order(run_id).is_some());
            reached.sort_by_key(|(run_id, _, _)| order(run_id));
            let mut step_runs = Vec::with_capacity(reached.len());
            for (run_id, cancel, before_dispatch) in reached {
                let state = store.run(&run_id)?.map(|row| row.state).unwrap_or_default();
                step_runs.push(StepRunCancel {
                    run_id,
                    state: run_state(&state),
                    cancel,
                    before_dispatch,
                });
            }
            let state = store
                .run(&flow_run_id)?
                .map(|row| row.state)
                .unwrap_or_default();
            Ok(Ok((flow_run_id, state, step_runs)))
        })
        .await
        .map_err(internal)?
        .map_err(|error: StoreError| internal(error))?;
    let (run_id, state, step_runs) = outcome?;
    let cancel = if step_runs
        .iter()
        .any(|run| run.cancel == CancelOutcome::Requested)
    {
        CancelOutcome::Requested
    } else if step_runs.is_empty() {
        CancelOutcome::NotNeeded
    } else {
        CancelOutcome::AlreadyRequested
    };
    to_map(&RunCancelResult {
        run_id,
        state: run_state(&state),
        cancel,
        before_dispatch: None,
        step_runs: Some(step_runs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flow file whose block is `block`.
    fn flow_file(block: &str) -> String {
        format!(
            "---\novercoil: 2\nid: \"ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3\"\nname: rows-flow\ntitle: Rows flow\nrisk: low\ntimeout_seconds: 60\n---\n\n# Rows flow\n\n## Run\n\n```flow\n{block}```\n"
        )
    }

    fn graph(block: &str) -> FlowGraph {
        graph_of(parse_document(flow_file(block).as_bytes()).document)
            .unwrap_or_else(|| panic!("{block}"))
            .0
    }

    /// A file read again answers what its bytes hold as they are now: the same bytes what they
    /// parsed to, changed bytes what they parse to, and bytes that hold no flow no block.
    #[test]
    fn a_flow_file_read_again_answers_its_bytes_as_they_are() {
        let one = format!("steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n");
        let two = format!(
            "steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n  - id: second\n    command: {{id: \"{CHILD}\"}}\n"
        );
        let names = |parsed: &Parsed| -> Vec<String> {
            parsed
                .block
                .iter()
                .flat_map(|(declared, _)| declared.iter().map(|step| step.name.clone()))
                .collect()
        };
        let mut file = ParsedFile::default();
        let first = file.of(flow_file(&one).as_bytes());
        assert_eq!(names(&first), ["first"]);
        let digest = parse_document(flow_file(&one).as_bytes())
            .document
            .map(|document| document.executable_digest());
        assert_eq!(first.digest, digest);
        let again = file.of(flow_file(&one).as_bytes());
        assert_eq!((names(&again), again.digest), (names(&first), digest));
        assert_eq!(
            names(&file.of(flow_file(&two).as_bytes())),
            ["first", "second"]
        );
        let none = file.of(b"no flow here");
        assert!(none.block.is_none() && none.digest.is_none());
    }

    const CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    #[test]
    fn rows_follow_the_written_order_with_each_steps_list() {
        let declared = declared(&graph(&format!(
            "steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n  - id: second\n    command: {{id: \"{CHILD}\"}}\n  - id: third\n    needs: [first]\n    command: {{id: \"{CHILD}\"}}\n"
        )));
        assert_eq!(
            declared
                .iter()
                .map(|step| (
                    step.name.as_str(),
                    step.kind,
                    step.follows.clone(),
                    step.depth()
                ))
                .collect::<Vec<_>>(),
            [
                ("first", StepKind::Call, Vec::<String>::new(), 0),
                ("second", StepKind::Call, vec!["first".to_owned()], 0),
                ("third", StepKind::Call, vec!["first".to_owned()], 0),
            ]
        );
    }

    fn not_begun(steps: &[Declared], settled: &[&str]) -> Facts {
        let run = RunRow {
            flow: true,
            ..empty_run()
        };
        Facts {
            run,
            declared: Some(steps.to_vec()),
            max_parallel: 1,
            instances: settled
                .iter()
                .map(|step| InstanceRow {
                    instance: Instance::new("run_1", step, &[]),
                    lane: Lane::Settled,
                    parked_on: None,
                    parked_at: None,
                    until: None,
                    active_run_id: None,
                    lease_wait_at: None,
                    settlement: Some(Settlement::Ran { failed: false }),
                    duplicate_of_run_id: None,
                    duplicate_of_offer_id: None,
                    began_at: Some(1),
                    settled_at: Some(2),
                })
                .collect(),
            step_runs: Vec::new(),
            runs: HashMap::new(),
            attempts: HashMap::new(),
            offers: Vec::new(),
            confirmations: HashMap::new(),
            ahead: HashMap::new(),
            labels: ItemLabels::new(),
        }
    }

    fn empty_run() -> RunRow {
        RunRow {
            run_id: "run_1".to_owned(),
            command_id: String::new(),
            root_id: String::new(),
            path: String::new(),
            name: String::new(),
            title: None,
            requested_by: "principal".to_owned(),
            principal_id: None,
            schedule_id: None,
            verification_id: None,
            request_id: None,
            state: "running".to_owned(),
            requested_at: 0,
            started_at: None,
            ended_at: None,
            full_file_revision: String::new(),
            executable_digest: String::new(),
            schema_digest: String::new(),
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
            flow: false,
            outputs_accepted: None,
        }
    }

    #[test]
    fn a_step_not_taken_up_waits_only_while_a_step_it_follows_hasnt_settled() {
        let steps = declared(&graph(&format!(
            "steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n  - id: second\n    command: {{id: \"{CHILD}\"}}\n"
        )));
        let rows = not_begun(&steps, &[]).rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].lane, StepLane::Pending);
        assert_eq!(rows[0].waiting, None, "the first step follows nothing");
        assert_eq!(
            rows[1].waiting.as_ref().map(|waiting| waiting.on),
            Some(WaitingOn::Steps)
        );
        let rows = not_begun(&steps, &["first"]).rows();
        assert_eq!(rows[0].settled, Some(StepSettled::Ran));
        assert_eq!(rows[0].began_at.as_deref(), Some(to_time(1).as_str()));
        assert_eq!(rows[1].waiting, None, "what it follows settled");
    }

    /// A clean-up step not taken up waits for every step of its list that isn't one, and a
    /// pending instance waits for a place under its flow's or its fan-out's `max_parallel`.
    #[test]
    fn a_clean_up_step_and_a_pending_instance_say_what_they_wait_on() {
        let steps = declared(&graph(&format!(
            "steps:\n  - id: list\n    command: {{id: \"{CHILD}\"}}\n  - id: each\n    needs: []\n    for_each: {{over: {{literal: [a, b, c]}}, as: name, max_items: 3, max_parallel: 2}}\n    command: {{id: \"{CHILD}\"}}\n  - id: tidy\n    always: true\n    needs: []\n    command: {{id: \"{CHILD}\"}}\n"
        )));
        let row = |step: &str, items: &[u16], lane: Lane| InstanceRow {
            instance: Instance::new("run_1", step, items),
            lane,
            settlement: None,
            began_at: None,
            settled_at: None,
            ..not_begun(&[], &["x"]).instances[0].clone()
        };
        let mut facts = not_begun(&steps, &[]);
        facts.max_parallel = 3;
        facts.instances = vec![
            row("list", &[], Lane::Active),
            row("each", &[], Lane::Pending),
            row("each", &[0], Lane::Active),
            row("each", &[1], Lane::Active),
            row("each", &[2], Lane::Pending),
        ];
        let waiting = |facts: &Facts| -> Vec<(String, Vec<u16>, Option<WaitingOn>)> {
            facts
                .rows()
                .into_iter()
                .map(|row| (row.step, row.items, row.waiting.map(|waiting| waiting.on)))
                .collect()
        };
        assert_eq!(
            waiting(&facts),
            [
                ("list".to_owned(), vec![], None),
                ("each".to_owned(), vec![], None),
                ("each".to_owned(), vec![0], None),
                ("each".to_owned(), vec![1], None),
                ("each".to_owned(), vec![2], Some(WaitingOn::MaxParallel)),
                ("tidy".to_owned(), vec![], Some(WaitingOn::Steps)),
            ],
            "the fan-out's two places are taken, and the clean-up step waits for its list \
             though it needs nothing"
        );
        // With one item done the fan-out has a place, which the flow's own bound of two, both
        // taken, still keeps from it.
        facts.instances[3].lane = Lane::Settled;
        facts.instances[3].settlement = Some(Settlement::Ran { failed: false });
        facts.max_parallel = 2;
        assert_eq!(
            waiting(&facts)[4],
            ("each".to_owned(), vec![2], Some(WaitingOn::MaxParallel))
        );
        facts.max_parallel = 4;
        assert_eq!(waiting(&facts)[4], ("each".to_owned(), vec![2], None));
    }

    /// A string labels itself, a number or a boolean by its JSON text, an object by its first
    /// labelling member that holds a string or a number; white space and control characters are
    /// trimmed and folded, and a label over 80 characters is cut to 79 with an ellipsis.
    #[test]
    fn an_items_value_gives_its_label() {
        let cases = [
            (json!("Repository 1"), Some("Repository 1")),
            (
                json!("  harbor-core\n\t api \u{7}x "),
                Some("harbor-core api x"),
            ),
            (json!(482), Some("482")),
            (json!(true), Some("true")),
            (json!({"id": 7, "title": "Fix export"}), Some("Fix export")),
            (json!({"name": ["a"], "id": 7}), Some("7")),
            (json!({"label": "Ops", "name": "ignored"}), Some("Ops")),
            (json!({"other": "x"}), None),
            (json!(" \n "), None),
            (json!(null), None),
            (json!(["a"]), None),
        ];
        for (value, label) in cases {
            assert_eq!(label_of(&value).as_deref(), label, "{value}");
        }
        let long = "a".repeat(LABEL_MAX);
        assert_eq!(
            label_of(&json!(long)),
            Some(long.clone()),
            "80 characters fit"
        );
        let cut = label_of(&json!(format!("{long}b"))).unwrap();
        assert_eq!(cut.chars().count(), LABEL_MAX);
        assert!(cut.ends_with('\u{2026}'), "{cut}");
        let spaced = format!("{} bb", "a".repeat(LABEL_MAX - 2));
        assert_eq!(
            label_of(&json!(spaced)),
            Some(format!("{}\u{2026}", "a".repeat(LABEL_MAX - 2))),
            "the cut leaves no space before its ellipsis"
        );
    }

    /// A row's label is its own item's for an item of its own fan-out, a scope's included, and
    /// the scope item's for a service, an inner step and an inner fan-out's row as a whole; a
    /// row at no item has none, and neither has an item whose label wasn't read.
    #[test]
    fn a_row_takes_the_label_of_the_item_its_last_index_counts() {
        let steps = declared(&graph(&format!(
            "steps:\n  - id: list\n    command: {{id: \"{CHILD}\"}}\n  - id: splits\n    for_each: {{over: {{literal: [a, b]}}, as: split, max_items: 2}}\n    services:\n      - id: server\n        command: {{id: \"{CHILD}\"}}\n    steps:\n      - id: test\n        for_each: {{over: {{literal: [d, e]}}, as: case, max_items: 2}}\n        command: {{id: \"{CHILD}\"}}\n"
        )));
        let row = |step: &str, items: &[u16]| InstanceRow {
            instance: Instance::new("run_1", step, items),
            lane: Lane::Pending,
            settlement: None,
            began_at: None,
            settled_at: None,
            ..not_begun(&[], &["x"]).instances[0].clone()
        };
        let mut facts = not_begun(&steps, &["list"]);
        facts.instances.extend([
            row("splits", &[]),
            row("splits", &[0]),
            row("splits", &[1]),
            row("test", &[0]),
            row("test", &[0, 0]),
            row("test", &[0, 1]),
        ]);
        let label = |step: &str, items: &[u16], label: &str| {
            ((step.to_owned(), items.to_vec()), label.to_owned())
        };
        facts.labels = ItemLabels::from([label("splits", &[0], "a"), label("test", &[0, 0], "d")]);
        let labels: Vec<(String, Vec<u16>, Option<String>)> = facts
            .rows()
            .into_iter()
            .map(|row| (row.step, row.items, row.item_label))
            .collect();
        let a = || Some("a".to_owned());
        assert_eq!(
            labels,
            [
                ("list".to_owned(), vec![], None),
                ("splits".to_owned(), vec![], None),
                ("splits".to_owned(), vec![0], a()),
                ("splits".to_owned(), vec![1], None),
                ("server".to_owned(), vec![0], a()),
                ("server".to_owned(), vec![1], None),
                ("test".to_owned(), vec![0], a()),
                ("test".to_owned(), vec![0, 0], Some("d".to_owned())),
                ("test".to_owned(), vec![0, 1], None),
                ("test".to_owned(), vec![1], None),
            ]
        );
    }

    /// A fan-out scope's item waits for a place under the scope's `max_parallel` until it is
    /// among that many of its items that haven't settled; an inner fan-out's items count their
    /// places within their own scope item. A service and an inner step have a row in each scope
    /// item they weren't taken up in, waiting on that item: its leases, or its services'
    /// readiness, naming their runs there.
    #[test]
    fn a_fan_out_scopes_items_wait_for_their_places() {
        let steps = declared(&graph(&format!(
            "steps:\n  - id: splits\n    for_each: {{over: {{literal: [a, b, c, d]}}, as: split, max_items: 4, max_parallel: 3}}\n    leases: {{port: {{range: [5181, 5182]}}}}\n    services:\n      - id: server\n        command: {{id: \"{CHILD}\"}}\n    steps:\n      - id: test\n        for_each: {{over: {{literal: [d, e]}}, as: case, max_items: 2}}\n        command: {{id: \"{CHILD}\"}}\n"
        )));
        let row = |step: &str, items: &[u16], lane: Lane| InstanceRow {
            instance: Instance::new("run_1", step, items),
            lane,
            settlement: None,
            began_at: None,
            settled_at: None,
            ..not_begun(&[], &["x"]).instances[0].clone()
        };
        let mut facts = not_begun(&steps, &[]);
        facts.max_parallel = 8;
        let mut leasing = row("splits", &[2], Lane::Pending);
        leasing.lease_wait_at = Some(1);
        facts.instances = vec![
            row("splits", &[], Lane::Pending),
            row("splits", &[0], Lane::Pending),
            row("splits", &[1], Lane::Pending),
            leasing,
            row("splits", &[3], Lane::Pending),
            row("server", &[0], Lane::Active),
            row("server", &[1], Lane::Active),
            row("test", &[0], Lane::Pending),
            row("test", &[0, 0], Lane::Active),
            row("test", &[0, 1], Lane::Pending),
        ];
        let server_run = |run_id: &str, items: &[u16], ready_at: Option<i64>| StepRunRow {
            run_id: run_id.to_owned(),
            instance: Instance::new("run_1", "server", items),
            attempt: 1,
            claim: 1,
            dedupe_key: None,
            stopped_by: None,
            ready_at,
            ready_json: None,
            outputs_json: None,
            deliverables_json: None,
        };
        facts.step_runs = vec![
            server_run("run_s0", &[0], Some(1)),
            server_run("run_s1", &[1], None),
        ];
        type Waits = Option<(WaitingOn, Vec<String>)>;
        let waiting: Vec<(String, Vec<u16>, Waits)> = facts
            .rows()
            .into_iter()
            .map(|row| {
                (
                    row.step,
                    row.items,
                    row.waiting.map(|waiting| (waiting.on, waiting.run_ids)),
                )
            })
            .collect();
        let on = |on: WaitingOn, run_ids: &[&str]| {
            Some((on, run_ids.iter().map(|&id| id.to_owned()).collect()))
        };
        assert_eq!(
            waiting,
            [
                ("splits".to_owned(), vec![], None),
                ("splits".to_owned(), vec![0], None),
                ("splits".to_owned(), vec![1], None),
                ("splits".to_owned(), vec![2], on(WaitingOn::Lease, &[])),
                (
                    "splits".to_owned(),
                    vec![3],
                    on(WaitingOn::MaxParallel, &[])
                ),
                ("server".to_owned(), vec![0], None),
                ("server".to_owned(), vec![1], None),
                ("server".to_owned(), vec![2], on(WaitingOn::Lease, &[])),
                ("server".to_owned(), vec![3], None),
                ("test".to_owned(), vec![0], None),
                ("test".to_owned(), vec![0, 0], None),
                (
                    "test".to_owned(),
                    vec![0, 1],
                    on(WaitingOn::MaxParallel, &[])
                ),
                (
                    "test".to_owned(),
                    vec![1],
                    on(WaitingOn::Readiness, &["run_s1"])
                ),
                ("test".to_owned(), vec![2], on(WaitingOn::Lease, &[])),
                ("test".to_owned(), vec![3], on(WaitingOn::Readiness, &[])),
            ],
            "the scope's three places are its first three items', the inner fan-out's one place \
             in the first item is taken, and each item's members wait on that item"
        );
        assert!(
            facts
                .rows()
                .iter()
                .filter(|row| row.step == "test" && row.items.len() == 1)
                .all(|row| row.fans_out),
            "an inner fan-out's row in each scope item is its row as a whole"
        );
    }

    /// A queued step run with no run ahead of it waits for a place under the running cap, and a
    /// service's queued run waits on nothing, since it never takes one.
    #[test]
    fn a_queued_services_run_waits_for_no_place_under_the_running_cap() {
        let steps = declared(&graph(&format!(
            "steps:\n  - id: build\n    command: {{id: \"{CHILD}\"}}\n  - id: site\n    needs: []\n    services:\n      - id: server\n        command: {{id: \"{CHILD}\"}}\n    steps:\n      - id: check\n        command: {{id: \"{CHILD}\"}}\n"
        )));
        let active = |step: &str, run_id: &str| InstanceRow {
            instance: Instance::new("run_1", step, &[]),
            lane: Lane::Active,
            active_run_id: Some(run_id.to_owned()),
            settlement: None,
            began_at: Some(1),
            settled_at: None,
            ..not_begun(&[], &["x"]).instances[0].clone()
        };
        let mut facts = not_begun(&steps, &[]);
        facts.max_parallel = 2;
        facts.instances = vec![active("build", "run_b"), active("server", "run_s")];
        for run_id in ["run_b", "run_s"] {
            let queued = RunRow {
                run_id: run_id.to_owned(),
                state: "queued".to_owned(),
                ..empty_run()
            };
            facts.runs.insert(run_id.to_owned(), queued);
        }
        let waiting: Vec<(String, Option<WaitingOn>)> = facts
            .rows()
            .into_iter()
            .filter(|row| row.lane == StepLane::Active)
            .map(|row| (row.step, row.waiting.map(|waiting| waiting.on)))
            .collect();
        assert_eq!(
            waiting,
            [
                ("build".to_owned(), Some(WaitingOn::RunningLimit)),
                ("server".to_owned(), None),
            ]
        );
    }

    /// When the block can no longer be read, the rows are the recorded instances in the order
    /// they were recorded, each a call step, and a step cancel names a step by what was recorded.
    #[test]
    fn without_its_block_a_run_lists_what_it_recorded() {
        let mut facts = not_begun(&[], &["second", "first"]);
        facts.declared = None;
        assert_eq!(
            facts
                .rows()
                .iter()
                .map(|row| (row.step.as_str(), row.kind, row.lane, row.waiting.is_none()))
                .collect::<Vec<_>>(),
            [
                ("second", StepKind::Call, StepLane::Settled, true),
                ("first", StepKind::Call, StepLane::Settled, true),
            ]
        );
        assert_eq!(
            named_instances(&facts, "first", Some(&[])).unwrap(),
            [Instance::new("run_1", "first", &[])]
        );
        let refused = named_instances(&facts, "third", None).unwrap_err();
        assert_eq!(refused.field.as_deref(), Some("/params/step"));
    }

    #[test]
    fn a_step_cancel_names_a_declared_step_by_its_depth() {
        let steps = declared(&graph(&format!(
            "steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n"
        )));
        let facts = not_begun(&steps, &["first"]);
        assert_eq!(
            named_instances(&facts, "first", None).unwrap(),
            [Instance::new("run_1", "first", &[])]
        );
        assert_eq!(
            named_instances(&facts, "first", Some(&[])).unwrap(),
            [Instance::new("run_1", "first", &[])]
        );
        let refused = named_instances(&facts, "first", Some(&[0])).unwrap_err();
        assert_eq!(
            (refused.code.as_str(), refused.field.as_deref()),
            ("invalid_params", Some("/params/items"))
        );
        let refused = named_instances(&facts, "missing", None).unwrap_err();
        assert_eq!(
            (refused.code.as_str(), refused.field.as_deref()),
            ("invalid_params", Some("/params/step"))
        );
    }
}
