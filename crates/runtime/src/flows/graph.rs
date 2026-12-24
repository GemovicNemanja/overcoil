//! A flow's graph and the flows that use a command, as clients read them
//! (`spec/protocol/operations.md`, `command.graph` and `command.dependents`).
//!
//! **The graph** is read from the flow's current file and the catalogue: the block as written,
//! its steps, services and scopes in the order step rows list them ([`super::steps::declared`]),
//! each child once with what composition resolves of it and what the flow's approval in force
//! pins of it, every place the block reads a step's run, and the steps that share the scratch
//! folder. The agent routines are `check`'s textual reading of each child's script, never a
//! judgement that an edge is safe.
//!
//! **The dependents** of a command are the flows whose current, valid file names it as the child
//! of a step or service ([`Composition::used_by`]), and the flows whose approval in force pins
//! it, each with its review state, the steps that name the command, its pin and its schedules.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Composition, Entry, Member};
use overcoil_format::Document;
use overcoil_format::v2::{
    self, Condition, ConditionForm, FlowGraph, Source, SourceForm, StepBody,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    ChildRole, CommandDependentsParams, CommandDependentsResult, CommandGraphResult, CommandParams,
    CommandSummary, Dependent, EdgeVia, GraphChild, GraphEdge, GraphStep, Pin, ReviewState,
    StepKind,
};
use overcoil_store::chain::ChainRecord;
use overcoil_store::policy::{ChildPin, Payload};
use overcoil_store::profiles::ProfileRow;
use overcoil_store::reviews::ReviewNote;

use super::steps::declared;
use crate::chain::ChainView;
use crate::composite::facts::World;
use crate::error;
use crate::ops::{self, Answer, Caller, Paging, answer, parse_params, to_map};
use crate::schedules;
use crate::server::Shared;
use crate::unapproved::Read as Conditions;

/// What a graph and a list of dependents are read from: the chain, the rejection notes, the
/// archived commands, the stored profiles and the conditions of a run without approval, in one
/// hold on the store.
struct Read {
    records: Vec<ChainRecord>,
    notes: Vec<ReviewNote>,
    archived: Vec<String>,
    profiles: Vec<ProfileRow>,
    /// What says which changed children of a flow need no approval.
    conditions: Option<Conditions>,
}

async fn read(shared: &Arc<Shared>) -> Result<Read, Box<ProtocolError>> {
    let held = Arc::clone(shared);
    shared
        .with_store(move |store| {
            let records = store.records()?;
            Ok::<_, overcoil_store::chain::StoreError>(Read {
                conditions: Conditions::of(&held, store, &records)?,
                records,
                notes: store.review_notes()?,
                archived: store.archived_commands()?,
                profiles: store.profiles()?,
            })
        })
        .await
        .map_err(ops::internal)?
        .map_err(|e| ops::internal(e.to_string()))
}

/// `invalid_params` with reason `not_a_flow` for a command that is no flow.
fn not_a_flow(entry: &Entry) -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        format!(
            "{} is not a flow.",
            entry.name.clone().unwrap_or_else(|| entry.source_name())
        ),
        Some("/params/command"),
        json!({"reason": "not_a_flow"}),
    )
}

/// A block's field without the `/run` its pointer starts with: the member's pointer in the
/// block.
fn in_block(field: &str) -> String {
    field.strip_prefix("/run").unwrap_or(field).to_owned()
}

/// What a flow's approval in force pins of a child, and whether the child is still as it was
/// pinned. One that changed can leave the flow approved: its `review_state` says whether the flow
/// needs review (`spec/policy/flows.md`, when a pin holds).
fn pin_of(world: &World<'_>, flow_id: &str, child: &str) -> Option<Pin> {
    let admission = world.chain().admission_in_force(flow_id)?.payload;
    let pin: ChildPin = admission
        .flow?
        .children
        .into_iter()
        .find(|pin| pin.command_id == child)?;
    let facts: BTreeMap<String, _> = world
        .child_facts(child, 1)
        .map(|facts| (child.to_owned(), facts))
        .into_iter()
        .collect();
    Some(Pin {
        generation: pin.generation,
        executable_digest: pin.executable_digest.clone(),
        holds: world.pin_matches(&pin, &facts),
    })
}

/// The present catalogue entry a member's file is.
fn entry_of<'a>(catalogue: &'a Catalogue, member: &Member) -> Option<&'a Entry> {
    catalogue
        .entries
        .iter()
        .find(|entry| entry.root.name == member.root && entry.path == member.path)
}

/// Whether a resolved child is an agent routine as `check` detects one in its script: never a
/// flow, which runs no script of its own.
fn agent_routine(catalogue: &Catalogue, member: &Member) -> bool {
    let Some(entry) = entry_of(catalogue, member) else {
        return false;
    };
    let command = match &member.document {
        Document::V1(command) => Some((**command).clone()),
        Document::V2(command) => command.version_1(),
    };
    command.is_some_and(|command| {
        overcoil_engine::findings::is_agent_routine(&entry.bytes, &command).unwrap_or(false)
    })
}

/// Whether a child feeds an agent's data: it is an agent routine, or a sub-flow from which a
/// chain of `flow` steps reaches one.
fn feeds_agent(
    catalogue: &Catalogue,
    composition: &Composition,
    child: &str,
    seen: &mut BTreeSet<String>,
) -> bool {
    if !seen.insert(child.to_owned()) {
        return false;
    }
    let Some(member) = composition.resolve(child) else {
        return false;
    };
    let Some(flow) = member.flow() else {
        return agent_routine(catalogue, member);
    };
    let v2::Run::Flow(block) = &flow.run else {
        return false;
    };
    children_of(&block.graph)
        .into_iter()
        .any(|(id, role)| match role {
            ChildRole::Flow => feeds_agent(catalogue, composition, &id, seen),
            ChildRole::Command | ChildRole::Service => composition
                .resolve(&id)
                .is_some_and(|member| agent_routine(catalogue, member)),
        })
}

/// Every child the block names, with the role its first step gives it, in written order.
fn children_of(graph: &FlowGraph) -> Vec<(String, ChildRole)> {
    let mut children: Vec<(String, ChildRole)> = Vec::new();
    let mut add = |id: &str, role: ChildRole| {
        if !children.iter().any(|(known, _)| known == id) {
            children.push((id.to_owned(), role));
        }
    };
    for step in &graph.steps {
        match &step.body {
            StepBody::Command(child) => add(&child.id, ChildRole::Command),
            StepBody::Flow(child) => add(&child.id, ChildRole::Flow),
            StepBody::Scope(scope) => {
                for service in &scope.services {
                    add(&service.command.id, ChildRole::Service);
                }
                for inner in &scope.steps {
                    match &inner.body {
                        StepBody::Command(child) => add(&child.id, ChildRole::Command),
                        StepBody::Flow(child) => add(&child.id, ChildRole::Flow),
                        StepBody::Scope(_) => {}
                    }
                }
            }
        }
    }
    children
}

/// The steps and services a source reads the run of.
fn read_by(source: &Source) -> Option<&str> {
    match &source.form {
        SourceForm::Output { from, .. }
        | SourceForm::Collect { from, .. }
        | SourceForm::Deliverable { from, .. } => Some(from.name.as_str()),
        SourceForm::Ready { service, .. } => Some(service.name.as_str()),
        SourceForm::Literal(_)
        | SourceForm::Input(_)
        | SourceForm::Each { .. }
        | SourceForm::Lease(_) => None,
    }
}

/// The steps a condition reads, in written order, each once.
fn condition_reads<'a>(condition: &'a Condition, read: &mut Vec<&'a str>) {
    match &condition.form {
        ConditionForm::Process { step, .. }
        | ConditionForm::Task { step, .. }
        | ConditionForm::Assert { step, .. } => {
            if !read.contains(&step.name.as_str()) {
                read.push(&step.name);
            }
        }
        ConditionForm::All(conditions) | ConditionForm::Any(conditions) => {
            for condition in conditions {
                condition_reads(condition, read);
            }
        }
        ConditionForm::Not(condition) => condition_reads(condition, read),
        ConditionForm::Input { .. } => {}
    }
}

/// An edge before its `agent_fed`, with where the reading member starts in the file.
struct Reading {
    at: u64,
    from: String,
    to: Option<String>,
    via: EdgeVia,
    field: String,
}

/// Every place the block reads a step's run, in written order: bindings, conditions, `for_each`
/// lists, `dedupe_key`s and the flow's own outputs.
fn reads(graph: &FlowGraph) -> Vec<Reading> {
    let mut found = Vec::new();
    let mut source = |source: &Source, to: Option<&str>, via: EdgeVia| {
        if let Some(from) = read_by(source) {
            found.push(Reading {
                at: source.span.start,
                from: from.to_owned(),
                to: to.map(str::to_owned),
                via,
                field: in_block(&source.field),
            });
        }
    };
    for step in graph.all_steps() {
        let to = Some(step.id.name.as_str());
        for binding in step.inputs.iter().flat_map(|inputs| &inputs.bindings) {
            source(&binding.source, to, EdgeVia::Binding);
        }
        if let Some(over) = step.for_each.as_ref().map(|for_each| &for_each.over) {
            source(over, to, EdgeVia::ForEach);
        }
        if let Some(key) = step.detach.as_ref().map(|detach| &detach.dedupe_key) {
            source(key, to, EdgeVia::DedupeKey);
        }
    }
    for service in graph.services() {
        for binding in service.inputs.iter().flat_map(|inputs| &inputs.bindings) {
            source(&binding.source, Some(&service.id.name), EdgeVia::Binding);
        }
    }
    for output in &graph.outputs {
        source(&output.source, None, EdgeVia::Output);
    }
    for step in graph.all_steps() {
        if let Some(condition) = &step.when {
            let mut read = Vec::new();
            condition_reads(condition, &mut read);
            for from in read {
                found.push(Reading {
                    at: condition.span.start,
                    from: from.to_owned(),
                    to: Some(step.id.name.clone()),
                    via: EdgeVia::Condition,
                    field: in_block(&condition.field),
                });
            }
        }
    }
    found.sort_by_key(|reading| reading.at);
    found
}

/// `command.graph`: a flow's graph, read from its current file and the catalogue; it runs
/// nothing.
pub async fn command_graph(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(graph(shared, caller, params).await)
}

async fn graph(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: CommandParams = parse_params(params)?;
    let catalogue = shared.catalogue();
    let (entry, _) = ops::resolve_identified(caller, &catalogue, &params.command)?;
    if !entry.is_present() {
        return Err(ops::unavailable(
            &catalogue,
            entry,
            "The command file cannot be read now.",
        ));
    }
    let (Some(command), Some(block)) = (entry.version_2.as_deref(), entry.flow()) else {
        return Err(if entry.command.is_some() || entry.version_2.is_some() {
            not_a_flow(entry)
        } else {
            error::simple("command_invalid", "The command file is invalid.")
        });
    };
    let read = read(shared).await?;
    let composition = Composition::from_catalogue(&catalogue);
    let key = shared.commitment_key();
    let world = World {
        catalogue: &catalogue,
        composition: &composition,
        records: &read.records,
        profiles: &read.profiles,
        key: &key,
        without_approval: read.conditions.as_ref().map(Conditions::view),
    };
    let pins_changed = world.flows_back_to_review();
    let chain = ChainView::new(&read.records);
    let flow_id = command.frontmatter.id.clone();
    let declared = declared(&block.graph);
    let steps: Vec<GraphStep> = declared
        .iter()
        .map(|step| GraphStep {
            step: step.name.clone(),
            kind: step.kind,
            scope: step.scope.clone(),
            child: step.child.clone(),
            follows: step.follows.clone(),
            always: step.always,
            detached: step.detached,
        })
        .collect();
    let mut by_id: BTreeMap<String, ChildRole> = BTreeMap::new();
    for (id, role) in children_of(&block.graph) {
        by_id.entry(id).or_insert(role);
    }
    let children: Vec<GraphChild> = by_id
        .into_iter()
        .map(|(command_id, kind)| {
            let pin = pin_of(&world, &flow_id, &command_id);
            match composition.resolve(&command_id) {
                Some(member) => {
                    let present = entry_of(&catalogue, member);
                    GraphChild {
                        resolved: true,
                        name: Some(member.name().to_owned()),
                        title: present.and_then(|entry| entry.title.clone()),
                        risk: Some(member.risk().into()),
                        review_state: present.and_then(|entry| {
                            ops::review(&chain, &read.notes, &read.archived, &pins_changed, entry).0
                        }),
                        agent_routine: Some(agent_routine(&catalogue, member)),
                        command_id,
                        kind,
                        pin,
                    }
                }
                None => GraphChild {
                    command_id,
                    kind,
                    resolved: false,
                    name: None,
                    title: None,
                    risk: None,
                    review_state: None,
                    agent_routine: None,
                    pin,
                },
            }
        })
        .collect();
    let child_of: BTreeMap<&str, &str> = declared
        .iter()
        .filter_map(|step| Some((step.name.as_str(), step.child.as_deref()?)))
        .collect();
    let edges: Vec<GraphEdge> = reads(&block.graph)
        .into_iter()
        .map(|reading| GraphEdge {
            agent_fed: child_of.get(reading.from.as_str()).is_some_and(|child| {
                feeds_agent(&catalogue, &composition, child, &mut BTreeSet::new())
            }),
            from: reading.from,
            to: reading.to,
            via: reading.via,
            field: reading.field,
        })
        .collect();
    let scratch: Vec<String> = declared
        .iter()
        .filter(|step| step.kind != StepKind::Scope && !step.detached)
        .map(|step| step.name.clone())
        .collect();
    to_map(&CommandGraphResult {
        command: ops::summary(entry),
        full_file_revision: entry.full_file_revision.clone().unwrap_or_default(),
        executable_digest: entry.executable_digest.clone().unwrap_or_default(),
        flow: match &block.value {
            Value::Object(value) => value.clone(),
            _ => Map::new(),
        },
        steps,
        children,
        edges,
        scratch,
    })
}

/// `command.dependents`: the flows that use a command, a page at a time.
pub async fn command_dependents(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(dependents(shared, caller, params).await)
}

async fn dependents(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: CommandDependentsParams = parse_params(params)?;
    let paging = Paging::read(
        caller,
        "command.dependents",
        &CommandDependentsParams {
            page: None,
            ..params.clone()
        },
        params.page.as_ref(),
    )?;
    let catalogue = shared.catalogue();
    let (entry, _) = ops::resolve_identified(caller, &catalogue, &params.command)?;
    let command_id = entry.id.clone().unwrap_or_default();
    let read = read(shared).await?;
    let schedules = schedules::cores(shared).await?;
    let composition = Composition::from_catalogue(&catalogue);
    let key = shared.commitment_key();
    let world = World {
        catalogue: &catalogue,
        composition: &composition,
        records: &read.records,
        profiles: &read.profiles,
        key: &key,
        without_approval: read.conditions.as_ref().map(Conditions::view),
    };
    let pins_changed = world.flows_back_to_review();
    let chain = ChainView::new(&read.records);
    // Each flow's file names the command, or its approval in force pins it.
    let mut named: BTreeMap<String, Vec<String>> = composition
        .used_by(&command_id)
        .into_iter()
        .map(|dependent| (dependent.flow.id().to_owned(), dependent.steps))
        .collect();
    for record in &read.records {
        if let Payload::Admission(admission) = &record.payload
            && admission.flow.is_some()
            && pin_of(&world, &admission.command_id, &command_id).is_some()
        {
            named.entry(admission.command_id.clone()).or_default();
        }
    }
    // A flow the catalogue lists no file for, such as one whose file is now invalid, is named
    // from the source its approval in force admitted, whose bytes are kept while it is in force.
    let unlisted: Vec<(String, String, String)> = named
        .keys()
        .filter(|flow_id| catalogue.by_id(flow_id).is_empty())
        .filter_map(|flow_id| {
            let admission = chain.admission_in_force(flow_id)?.payload;
            Some((
                flow_id.clone(),
                admission.source.root,
                admission.full_file_revision,
            ))
        })
        .collect();
    let admitted: BTreeMap<String, (String, String, Option<String>)> = shared
        .with_store(move |store| {
            let mut found = BTreeMap::new();
            for (flow_id, root, revision) in unlisted {
                let Some(Some(bytes)) = store.revision_source(&flow_id, &revision)? else {
                    continue;
                };
                if let Some(Document::V2(command)) =
                    overcoil_format::parse_document(&bytes).document
                {
                    let frontmatter = command.frontmatter;
                    found.insert(flow_id, (root, frontmatter.name, Some(frontmatter.title)));
                }
            }
            Ok::<_, overcoil_store::chain::StoreError>(found)
        })
        .await
        .map_err(ops::internal)?
        .map_err(|e| ops::internal(e.to_string()))?;
    let mut items: Vec<((String, String, String), Dependent)> = named
        .into_iter()
        .filter_map(|(flow_id, steps)| {
            let entries = catalogue.by_id(&flow_id);
            let (root, name, title, review_state) = match entries
                .iter()
                .find(|entry| entry.is_present())
                .or_else(|| entries.first())
            {
                Some(flow) => (
                    flow.root.name.clone(),
                    flow.name.clone()?,
                    flow.title.clone(),
                    ops::review(&chain, &read.notes, &read.archived, &pins_changed, flow).0,
                ),
                // Its approval is in force and no file holds what it admitted.
                None => {
                    let (root, name, title) = admitted.get(&flow_id)?.clone();
                    (root, name, title, Some(ReviewState::NeedsReview))
                }
            };
            let key = (root.clone(), name.clone(), flow_id.clone());
            Some((
                key,
                Dependent {
                    review_state,
                    pin: pin_of(&world, &flow_id, &command_id),
                    schedules: schedules
                        .iter()
                        .filter(|schedule| schedule.command_id == flow_id)
                        .map(|schedule| schedule.schedule_id.clone())
                        .collect(),
                    flow: CommandSummary {
                        id: flow_id,
                        root,
                        name,
                        title,
                    },
                    steps,
                },
            ))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let page = paging.take(items.into_iter().map(|(_, item)| item).collect());
    to_map(&CommandDependentsResult {
        command_id,
        items: page.items,
        next_cursor: page.next_cursor,
    })
}
