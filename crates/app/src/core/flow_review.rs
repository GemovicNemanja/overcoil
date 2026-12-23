//! The flow facts a version's page reads (`spec/policy/decisions.md`, approving a flow): whether
//! `command.show` describes a flow, its graph (`command.graph`) and each resolved child's
//! `command.show`, and through each sub-flow with no approval in force the same of what it runs,
//! at any depth, the file of each child whose pin no longer holds with the file its pin names,
//! and how many flows use a command (`command.dependents`), so a version's tap re-acknowledges
//! the flows that pin it.

use std::collections::{BTreeMap, BTreeSet};

use overcoil_protocol::ops::{
    ChildRole, CommandGraphResult, CommandRunner, CommandShowResult, CommandSourceResult,
    GraphChild, ReviewState,
};
use serde_json::{Map, Value as Json};

use crate::client::{ClientError, ProtocolClient, ops};

use super::AppCore;
use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::flow_run::Graph;
use super::model::ApprovedSource;

/// What a flow's review read beside the command's own facts.
#[derive(Debug)]
pub(crate) struct FlowReviewModel {
    pub graph: Graph,
    /// The graph of each sub-flow with no approval in force that admits it, at any depth, by its
    /// command ID: the flow's tap may approve what it runs.
    pub inner: BTreeMap<String, CommandGraphResult>,
    /// The `command.show` of each resolved child of the flow and of each flow in `inner`, by
    /// command ID.
    pub children: BTreeMap<String, ChildFacts>,
}

impl FlowReviewModel {
    /// Every command and flow below the sub-flow `id` that `inner` reaches, each once, in the
    /// written order of the steps, a sub-flow before what it runs; none for any other child.
    pub(crate) fn below(&self, id: &str) -> Vec<&str> {
        let mut found = Vec::new();
        self.collect_below(id, &mut BTreeSet::from([id.to_owned()]), &mut found);
        found
    }

    fn collect_below<'f>(
        &'f self,
        id: &str,
        seen: &mut BTreeSet<String>,
        found: &mut Vec<&'f str>,
    ) {
        for child in self.inner.get(id).into_iter().flat_map(children_in_order) {
            if seen.insert(child.to_owned()) {
                found.push(child);
                self.collect_below(child, seen, found);
            }
        }
    }

    /// The commands whose file or approval moved since the flow was approved, each once in
    /// written order: each child whose pin no longer holds, and for a sub-flow in its place what
    /// changed inside it, after the sub-flow itself when its own file changed too.
    pub(crate) fn changed(&self) -> Vec<&str> {
        let mut found = Vec::new();
        if let Some(graph) = graph_of(&self.graph) {
            self.collect_changed(graph, &mut BTreeSet::new(), &mut found);
        }
        found
    }

    fn collect_changed<'f>(
        &'f self,
        graph: &'f CommandGraphResult,
        seen: &mut BTreeSet<&'f str>,
        found: &mut Vec<&'f str>,
    ) {
        for id in children_in_order(graph) {
            let unheld = graph.children.iter().any(|child| {
                child.command_id == id && child.pin.as_ref().is_some_and(|pin| !pin.holds)
            });
            if !unheld || !seen.insert(id) {
                continue;
            }
            let at = found.len();
            if let Some(inner) = self.inner.get(id) {
                self.collect_changed(inner, seen, found);
            }
            let own_file = self
                .children
                .get(id)
                .is_some_and(|facts| facts.changed.is_some());
            if own_file || found.len() == at {
                found.insert(at, id);
            }
        }
    }
}

/// The child of each step and service of a flow, in written order.
fn children_in_order(graph: &CommandGraphResult) -> impl Iterator<Item = &str> {
    graph.steps.iter().filter_map(|step| step.child.as_deref())
}

#[derive(Debug)]
pub(crate) struct ChildFacts {
    pub show: CommandShowResult,
    /// For a child whose pin no longer holds, its current file and the file its approval
    /// covered, so the page shows what changed in it; none for any other child, and for a
    /// sub-flow whose own file is the one its approval covered.
    pub changed: Option<ChangedChild>,
}

/// A changed child's current file, when the runtime served it, and the file its approval
/// covered.
#[derive(Debug)]
pub(crate) struct ChangedChild {
    pub source: Option<CommandSourceResult>,
    pub approved: ApprovedSource,
}

/// An answer, or none when the runtime refused it.
fn lenient<R>(result: Result<R, ClientError>) -> Result<Option<R>, ActionError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ClientError::Refused(_)) => Ok(None),
        Err(other) => Err(other.into()),
    }
}

/// Whether `command.show` describes a flow.
pub(crate) fn is_flow(show: &CommandShowResult) -> bool {
    show.authored
        .as_ref()
        .is_some_and(|authored| authored.runner == CommandRunner::Flow)
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    fn read_graph(&mut self, command: &str) -> Result<Graph, ActionError> {
        match ops::served(ops::command_graph(&mut self.client, command)) {
            Ok(Some(graph)) => Ok(Graph::Read(Box::new(graph))),
            Ok(None) => Ok(Graph::Unserved),
            Err(ClientError::Refused(_)) => Ok(Graph::Unread),
            Err(other) => Err(other.into()),
        }
    }

    /// The commands a waiting flow runs, which order the window's pages (`decision::pages`): the
    /// children its file names and those of each sub-flow below it, each once, with the revision
    /// of each sub-flow's file they were read from. None for any other command, and none when the
    /// runtime doesn't serve `command.graph` or refuses it, since the page waits either way.
    pub(super) fn read_flow_children(
        &mut self,
        show: &CommandShowResult,
    ) -> Result<(Vec<String>, BTreeMap<String, String>), ActionError> {
        let mut children = Vec::new();
        let mut flows = BTreeMap::new();
        let mut waiting: Vec<String> = show
            .core
            .id
            .iter()
            .filter(|_| is_flow(show))
            .cloned()
            .collect();
        let mut seen: BTreeSet<String> = waiting.iter().cloned().collect();
        while let Some(id) = waiting.pop() {
            let graph = self.read_graph(&id)?;
            for child in graph_of(&graph)
                .into_iter()
                .flat_map(|graph| &graph.children)
            {
                if !child.resolved || !seen.insert(child.command_id.clone()) {
                    continue;
                }
                children.push(child.command_id.clone());
                if child.kind == ChildRole::Flow {
                    if let Some(revision) = self.file_revision(&child.command_id) {
                        flows.insert(child.command_id.clone(), revision);
                    }
                    waiting.push(child.command_id.clone());
                }
            }
        }
        Ok((children, flows))
    }

    /// The full-file revision the command list holds for a command.
    pub(super) fn file_revision(&self, command_id: &str) -> Option<String> {
        self.model
            .command(command_id)
            .and_then(|entry| entry.core.full_file_revision.clone())
    }

    /// What a flow's review reads: its graph, each resolved child's `command.show`, and the same
    /// of each sub-flow with no approval in force, at any depth, since the flow's tap may approve
    /// what it runs. Any other command has none.
    pub(super) fn read_flow_review(
        &mut self,
        show: &CommandShowResult,
    ) -> Result<Option<FlowReviewModel>, ActionError> {
        let Some(id) = show.core.id.clone().filter(|_| is_flow(show)) else {
            return Ok(None);
        };
        let graph = self.read_graph(&id)?;
        let mut children = BTreeMap::new();
        let mut inner = BTreeMap::new();
        let mut waiting: Vec<GraphChild> = graph_of(&graph)
            .map(|graph| graph.children.clone())
            .unwrap_or_default();
        while let Some(child) = waiting.pop() {
            if !child.resolved || child.command_id == id {
                continue;
            }
            self.read_child(&child, &mut children)?;
            let approved = children
                .get(&child.command_id)
                .is_none_or(|facts| facts.show.core.review_state == Some(ReviewState::Approved));
            if child.kind == ChildRole::Flow
                && !approved
                && !inner.contains_key(&child.command_id)
                && let Graph::Read(sub) = self.read_graph(&child.command_id)?
            {
                waiting.extend(sub.children.iter().cloned());
                inner.insert(child.command_id, *sub);
            }
        }
        Ok(Some(FlowReviewModel {
            graph,
            inner,
            children,
        }))
    }

    /// Reads one child's facts into `children`, with what changed in its file when the graph
    /// that names it says its pin no longer holds.
    fn read_child(
        &mut self,
        child: &GraphChild,
        children: &mut BTreeMap<String, ChildFacts>,
    ) -> Result<(), ActionError> {
        let id = &child.command_id;
        if !children.contains_key(id) {
            let Some(show) = lenient(ops::command_show(&mut self.client, id))? else {
                return Ok(());
            };
            children.insert(
                id.clone(),
                ChildFacts {
                    show,
                    changed: None,
                },
            );
        }
        let unheld = child.pin.as_ref().is_some_and(|pin| !pin.holds);
        let Some(facts) = children
            .get_mut(id)
            .filter(|facts| unheld && facts.changed.is_none())
        else {
            return Ok(());
        };
        // A sub-flow's pin also breaks when only something it runs changed.
        let core = &facts.show.core;
        let same_file = core.approval.as_ref().is_some_and(|approval| {
            core.executable_digest.as_ref() == Some(&approval.executable_digest)
        });
        if child.kind == ChildRole::Flow && same_file {
            return Ok(());
        }
        let source = lenient(ops::command_source(&mut self.client, id))?;
        let approved = self.approved_source(id, &facts.show, None)?;
        facts.changed = Some(ChangedChild { source, approved });
        Ok(())
    }

    /// How many flows use a command; none when the runtime doesn't serve `command.dependents` or
    /// refuses it.
    pub(super) fn read_used_by(
        &mut self,
        show: &CommandShowResult,
    ) -> Result<Option<usize>, ActionError> {
        let Some(id) = show.core.id.as_deref() else {
            return Ok(None);
        };
        Ok(
            lenient(ops::served(ops::command_dependents(&mut self.client, id)))?
                .flatten()
                .map(|items| items.len()),
        )
    }
}

/// The graph a model read, when it read one.
pub(crate) fn graph_of(graph: &Graph) -> Option<&CommandGraphResult> {
    match graph {
        Graph::Read(graph) => Some(graph.as_ref()),
        Graph::Unserved | Graph::Unread => None,
    }
}

/// The pointer a binding reads of the step it names: its output, collection or deliverable.
pub(crate) fn output_of(binding: &Map<String, Json>) -> &str {
    ["output", "collect", "deliverable"]
        .into_iter()
        .find_map(|key| binding.get(key).and_then(Json::as_str))
        .unwrap_or_default()
}
