//! The flow facts a version's page reads (`spec/policy/decisions.md`, approving a flow): whether
//! `command.show` describes a flow, its graph (`command.graph`) and each resolved child's
//! `command.show`, the file of each child whose pin no longer holds with the file its pin names,
//! and how many flows use a command (`command.dependents`), so a version's tap re-acknowledges
//! the flows that pin it.

use std::collections::BTreeMap;

use overcoil_protocol::ops::{
    ChildRole, CommandGraphResult, CommandRunner, CommandShowResult, CommandSourceResult,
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
    /// Each resolved child's `command.show`, and an agent routine's source, by command ID.
    pub children: BTreeMap<String, ChildFacts>,
}

#[derive(Debug)]
pub(crate) struct ChildFacts {
    pub show: CommandShowResult,
    /// For a child whose pin no longer holds, its current file and the file its approval
    /// covered, so the page shows what changed in it; none for any other child.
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

    /// The children a waiting flow's file names, each once, in the graph's order, which orders
    /// the window's pages (`decision::pages`); none for any other command, and none when the
    /// runtime doesn't serve `command.graph` or refuses it, since the page waits either way.
    pub(super) fn read_flow_children(
        &mut self,
        show: &CommandShowResult,
    ) -> Result<Vec<String>, ActionError> {
        let Some(id) = show.core.id.as_deref().filter(|_| is_flow(show)) else {
            return Ok(Vec::new());
        };
        Ok(match graph_of(&self.read_graph(id)?) {
            Some(graph) => graph
                .children
                .iter()
                .filter(|child| child.resolved)
                .map(|child| child.command_id.clone())
                .collect(),
            None => Vec::new(),
        })
    }

    /// What a flow's review reads: its graph, each resolved child's `command.show` with an agent
    /// routine's source, and each sub-flow's own graph. Any other command has none.
    pub(super) fn read_flow_review(
        &mut self,
        show: &CommandShowResult,
    ) -> Result<Option<FlowReviewModel>, ActionError> {
        let Some(id) = show.core.id.clone().filter(|_| is_flow(show)) else {
            return Ok(None);
        };
        let graph = self.read_graph(&id)?;
        let mut children = BTreeMap::new();
        let mut sub_graphs = BTreeMap::new();
        if let Graph::Read(read) = &graph {
            for child in read.children.iter().filter(|child| child.resolved) {
                let Some(shown) = lenient(ops::command_show(&mut self.client, &child.command_id))?
                else {
                    continue;
                };
                let unheld = child.pin.as_ref().is_some_and(|pin| !pin.holds);
                let changed = if unheld && child.kind != ChildRole::Flow {
                    let source = lenient(ops::command_source(&mut self.client, &child.command_id))?;
                    let approved = self.approved_source(&child.command_id, &shown, None)?;
                    Some(ChangedChild { source, approved })
                } else {
                    None
                };
                children.insert(
                    child.command_id.clone(),
                    ChildFacts {
                        show: shown,
                        changed,
                    },
                );
                if child.kind == ChildRole::Flow
                    && let Graph::Read(sub) = self.read_graph(&child.command_id)?
                {
                    sub_graphs.insert(child.command_id.clone(), *sub);
                }
            }
        }
        Ok(Some(FlowReviewModel { graph, children }))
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
