//! Composition: the checks of `spec/format/composition.md` that read the commands a version 2
//! flow names, and the index of which flows use each command.
//!
//! A [`Composition`] holds every valid command file the catalogue holds, of format version 1 or
//! 2, as the scan parsed it. It resolves a child by ID, computes how deep
//! each flow's sub-flows nest, checks a flow against its children ([`Composition::check`]) and
//! lists the flows whose files name a command ([`Composition::used_by`]). It reads files'
//! declarations alone and runs nothing: whether a version 2 file may run is decided elsewhere.

mod check;
mod types;

pub(crate) use check::from_version_1;

use std::collections::{BTreeMap, BTreeSet};

use overcoil_format::v2::{self, Kind, StepBody};
use overcoil_format::{Diagnostic, Document};

use crate::entry::Catalogue;
use check::Checked;

/// How many flows a chain of `flow` steps may hold below a flow
/// (`spec/format/composition.md`, sub-flows).
pub const MAX_FLOW_DEPTH: u32 = 3;

/// A valid command file of format version 1 or 2, with where the catalogue found it.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub root: String,
    /// The path inside the root, with `/` separators.
    pub path: String,
    pub document: Document,
}

impl Member {
    /// The command ID the file declares.
    pub fn id(&self) -> &str {
        match &self.document {
            Document::V1(command) => &command.frontmatter.id,
            Document::V2(command) => &command.frontmatter.id,
        }
    }

    /// The command name the file declares.
    pub fn name(&self) -> &str {
        match &self.document {
            Document::V1(command) => &command.frontmatter.name,
            Document::V2(command) => &command.frontmatter.name,
        }
    }

    /// The kind the file declares; a version 1 command is a work command.
    pub fn kind(&self) -> Kind {
        match &self.document {
            Document::V1(_) => Kind::Work,
            Document::V2(command) => command.kind,
        }
    }

    /// The `risk` the file declares.
    pub fn risk(&self) -> overcoil_format::Risk {
        match &self.document {
            Document::V1(command) => command.frontmatter.risk,
            Document::V2(command) => command.frontmatter.risk,
        }
    }

    /// The parameters the file declares, in version 2's shape, which declares every version 1
    /// type the same way.
    pub fn params(&self) -> Vec<v2::Parameter> {
        match &self.document {
            Document::V1(command) => command
                .frontmatter
                .params
                .iter()
                .flatten()
                .map(check::from_version_1)
                .collect(),
            Document::V2(command) => command.frontmatter.params.clone().unwrap_or_default(),
        }
    }

    /// The flow, when the file is one.
    pub fn flow(&self) -> Option<&v2::Command> {
        match &self.document {
            Document::V2(command) if command.kind == Kind::Flow => Some(command),
            _ => None,
        }
    }
}

/// A flow whose file names a command as the child of a step or service.
#[derive(Debug, Clone, PartialEq)]
pub struct Dependent<'a> {
    pub flow: &'a Member,
    /// The steps and services that name the command, in written order: each step, and a scope's
    /// services and inner steps after it.
    pub steps: Vec<String>,
}

/// How many flows the longest chain of `flow` steps below a flow holds, or none when a chain
/// reaches a cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Depth {
    Finite(u32),
    Unbounded,
}

impl Depth {
    /// Whether a flow of this depth is too deep to be a step's child: its parent's depth would
    /// pass [`MAX_FLOW_DEPTH`].
    pub(crate) fn too_deep_for_a_child(self) -> bool {
        !matches!(self, Self::Finite(depth) if depth < MAX_FLOW_DEPTH)
    }
}

/// The members, which IDs resolve, and each resolved flow's depth.
#[derive(Debug, Clone, Default)]
pub(crate) struct Index {
    members: Vec<Member>,
    /// Every ID valid files claim, with the members claiming it.
    claims: BTreeMap<String, Vec<usize>>,
    depths: BTreeMap<String, Depth>,
}

impl Index {
    fn new(members: Vec<Member>) -> Self {
        let mut claims: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (position, member) in members.iter().enumerate() {
            claims
                .entry(member.id().to_owned())
                .or_default()
                .push(position);
        }
        let mut index = Self {
            members,
            claims,
            depths: BTreeMap::new(),
        };
        index.depths = index.compute_depths();
        index
    }

    /// The one valid file that claims an ID; `None` when none does or several do.
    pub(crate) fn resolve(&self, id: &str) -> Option<&Member> {
        match self.claims.get(id).map(Vec::as_slice) {
            Some([one]) => self.members.get(*one),
            _ => None,
        }
    }

    /// How many valid files claim an ID.
    pub(crate) fn claimants(&self, id: &str) -> usize {
        self.claims.get(id).map_or(0, Vec::len)
    }

    /// The depth of a flow the index resolves; `None` for any other ID.
    pub(crate) fn depth(&self, id: &str) -> Option<Depth> {
        self.depths.get(id).copied()
    }

    /// The IDs a resolved flow's `flow` steps name that resolve to flows, in written order.
    fn flow_children(&self, id: &str) -> Vec<&str> {
        let Some(flow) = self.resolve(id).and_then(Member::flow) else {
            return Vec::new();
        };
        flow_step_children(flow)
            .into_iter()
            .filter(|child| self.resolve(child).and_then(Member::flow).is_some())
            .collect()
    }

    /// Whether a chain of `flow` steps leads from one resolved flow to another, through at
    /// least one step.
    pub(crate) fn reaches(&self, from: &str, to: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut pending = vec![from];
        while let Some(id) = pending.pop() {
            for child in self.flow_children(id) {
                if child == to {
                    return true;
                }
                if seen.insert(child) {
                    pending.push(child);
                }
            }
        }
        false
    }

    /// Every resolved flow's depth, by a walk that keeps its own stack, so a long chain of
    /// files never deepens the call stack.
    fn compute_depths(&self) -> BTreeMap<String, Depth> {
        enum Mark {
            Open,
            Done(Depth),
        }
        struct Frame<'a> {
            id: &'a str,
            children: Vec<&'a str>,
            next: usize,
            depth: Depth,
        }
        let deeper = |found: Depth, child: Depth| match (found, child) {
            (Depth::Finite(found), Depth::Finite(child)) => {
                Depth::Finite(found.max(child.saturating_add(1)))
            }
            _ => Depth::Unbounded,
        };
        let mut marks: BTreeMap<&str, Mark> = BTreeMap::new();
        let flows: Vec<&str> = self
            .claims
            .keys()
            .map(String::as_str)
            .filter(|id| self.resolve(id).and_then(Member::flow).is_some())
            .collect();
        for start in flows {
            if marks.contains_key(start) {
                continue;
            }
            marks.insert(start, Mark::Open);
            let mut stack = vec![Frame {
                id: start,
                children: self.flow_children(start),
                next: 0,
                depth: Depth::Finite(0),
            }];
            while let Some(frame) = stack.last_mut() {
                if let Some(child) = frame.children.get(frame.next).copied() {
                    frame.next += 1;
                    match marks.get(child) {
                        // A child still open is on the current chain: a cycle.
                        Some(Mark::Open) => frame.depth = Depth::Unbounded,
                        Some(Mark::Done(depth)) => frame.depth = deeper(frame.depth, *depth),
                        None => {
                            marks.insert(child, Mark::Open);
                            stack.push(Frame {
                                id: child,
                                children: self.flow_children(child),
                                next: 0,
                                depth: Depth::Finite(0),
                            });
                        }
                    }
                } else if let Some(done) = stack.pop() {
                    marks.insert(done.id, Mark::Done(done.depth));
                    if let Some(parent) = stack.last_mut() {
                        parent.depth = deeper(parent.depth, done.depth);
                    }
                }
            }
        }
        marks
            .into_iter()
            .filter_map(|(id, mark)| match mark {
                Mark::Done(depth) => Some((id.to_owned(), depth)),
                Mark::Open => None,
            })
            .collect()
    }
}

/// Every child ID a flow names, in its steps, scoped steps and services, each once, in written
/// order: the commands a reader must hold to compose it.
pub fn named_children(flow: &v2::Command) -> Vec<String> {
    let v2::Run::Flow(block) = &flow.run else {
        return Vec::new();
    };
    let mut named: Vec<String> = Vec::new();
    let mut name = |id: &str| {
        if !named.iter().any(|known| known == id) {
            named.push(id.to_owned());
        }
    };
    for step in block.graph.all_steps() {
        if let StepBody::Command(child) | StepBody::Flow(child) = &step.body {
            name(&child.id);
        }
    }
    for service in block.graph.services() {
        name(&service.command.id);
    }
    named
}

/// The IDs a flow's `flow` steps name, in written order.
fn flow_step_children(flow: &v2::Command) -> Vec<&str> {
    let v2::Run::Flow(block) = &flow.run else {
        return Vec::new();
    };
    block
        .graph
        .all_steps()
        .into_iter()
        .filter_map(|step| match &step.body {
            StepBody::Flow(child) => Some(child.id.as_str()),
            _ => None,
        })
        .collect()
}

/// The valid command files the catalogue holds, checked for composition.
#[derive(Debug, Clone, Default)]
pub struct Composition {
    index: Index,
    /// Each resolved flow whose sub-flows nest less deep than [`MAX_FLOW_DEPTH`], the only
    /// flows a step's child can be: whether it has a composition error, and its outputs type
    /// when it has none.
    checked: BTreeMap<String, Checked>,
    /// Each named child ID, with the members whose flows name it and the steps that do.
    dependents: BTreeMap<String, Vec<(usize, Vec<String>)>>,
}

impl Composition {
    /// A composition over these files. Two files that claim one ID both stay, and neither
    /// resolves.
    pub fn new(members: Vec<Member>) -> Self {
        let index = Index::new(members);
        let mut checked = BTreeMap::new();
        // A flow's check reads its sub-flows', which nest less deep, so check by depth.
        for depth in 0..MAX_FLOW_DEPTH {
            for (id, _) in index
                .depths
                .iter()
                .filter(|(_, found)| **found == Depth::Finite(depth))
            {
                if let Some(flow) = index.resolve(id).and_then(Member::flow) {
                    let result = check::run(&index, &checked, flow).checked;
                    checked.insert(id.clone(), result);
                }
            }
        }
        let dependents = dependents(&index.members);
        Self {
            index,
            checked,
            dependents,
        }
    }

    /// A composition over every present file the catalogue read as a valid command of format
    /// version 1 or 2, whatever its catalogue state: an identity conflict included.
    pub fn from_catalogue(catalogue: &Catalogue) -> Self {
        let members = catalogue
            .entries
            .iter()
            .filter(|entry| entry.is_present())
            .filter_map(|entry| {
                let document = match (&entry.command, &entry.version_2) {
                    (Some(command), _) => Document::V1(Box::new(command.clone())),
                    (None, Some(command)) => Document::V2(command.clone()),
                    (None, None) => return None,
                };
                Some(Member {
                    root: entry.root.name.clone(),
                    path: entry.path.clone(),
                    document,
                })
            })
            .collect();
        Self::new(members)
    }

    /// Every member, in the order given.
    pub fn members(&self) -> &[Member] {
        &self.index.members
    }

    /// The child an ID names: the one valid file that claims it, or `None` when no valid file
    /// does or several do (`child_unresolved`).
    pub fn resolve(&self, id: &str) -> Option<&Member> {
        self.index.resolve(id)
    }

    /// A flow's composition diagnostics against the members, sorted by span start, span end and
    /// code. A file that is no flow has none.
    pub fn check(&self, flow: &v2::Command) -> Vec<Diagnostic> {
        check::run(&self.index, &self.checked, flow).diagnostics
    }

    /// The value schema composition types each source with that a flow's steps and services
    /// bind or fan out over, by the source's field, none for a source whose type isn't known
    /// ([`check::source_schemas`]). A literal is its values, which a list of one type gives a
    /// schema that lists them.
    pub fn source_schemas(&self, flow: &v2::Command) -> BTreeMap<String, Option<v2::ValueSchema>> {
        check::source_schemas(&self.index, &self.checked, flow)
    }

    /// A flow's outputs type, as a step of a parent flow reads it: an object with one required
    /// member per output, or `Some(None)` when it declares none. `None` when the ID resolves to no
    /// flow, or to one with a composition error, whose outputs have no known type.
    pub fn flow_outputs(&self, id: &str) -> Option<Option<v2::ValueSchema>> {
        match &self.checked.get(id)?.outputs {
            check::Outputs::None => Some(None),
            check::Outputs::Schema(schema) => Some(Some(schema.clone())),
            check::Outputs::Unknown => None,
        }
    }

    /// The flows whose files name a command as the child of a step or service, ordered by root
    /// name, flow name, flow ID and path. A flow that reaches the command only through a
    /// sub-flow is listed for the sub-flow.
    pub fn used_by(&self, command_id: &str) -> Vec<Dependent<'_>> {
        let mut found: Vec<Dependent<'_>> = self
            .dependents
            .get(command_id)
            .into_iter()
            .flatten()
            .filter_map(|(position, steps)| {
                self.index.members.get(*position).map(|flow| Dependent {
                    flow,
                    steps: steps.clone(),
                })
            })
            .collect();
        found.sort_by(|a, b| {
            (&a.flow.root, a.flow.name(), a.flow.id(), &a.flow.path).cmp(&(
                &b.flow.root,
                b.flow.name(),
                b.flow.id(),
                &b.flow.path,
            ))
        });
        found
    }
}

/// Every child ID the flows name, with each flow and the steps and services that name it.
fn dependents(members: &[Member]) -> BTreeMap<String, Vec<(usize, Vec<String>)>> {
    let mut index: BTreeMap<String, Vec<(usize, Vec<String>)>> = BTreeMap::new();
    for (position, member) in members.iter().enumerate() {
        let Some(v2::Run::Flow(block)) = member.flow().map(|flow| &flow.run) else {
            continue;
        };
        let mut named: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for step in &block.graph.steps {
            let mut name = |child: &v2::ChildRef, user: &v2::FlowName| {
                named
                    .entry(child.id.clone())
                    .or_default()
                    .push(user.name.clone());
            };
            match &step.body {
                StepBody::Command(child) | StepBody::Flow(child) => name(child, &step.id),
                StepBody::Scope(scope) => {
                    for service in &scope.services {
                        name(&service.command, &service.id);
                    }
                    for inner in &scope.steps {
                        if let StepBody::Command(child) | StepBody::Flow(child) = &inner.body {
                            name(child, &inner.id);
                        }
                    }
                }
            }
        }
        for (id, steps) in named {
            index.entry(id).or_default().push((position, steps));
        }
    }
    index
}
