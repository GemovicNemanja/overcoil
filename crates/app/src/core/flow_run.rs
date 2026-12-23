//! A flow's run as the step rows `run.steps` reports, with the flow's graph (`command.graph`) for
//! each step's number, child and member of the flow block, and the runs a row names read with
//! `run.status`: what the menu, a waiting step's page and a flow's result read of a running flow.

use std::collections::BTreeMap;

use overcoil_protocol::ops::{
    ArtifactEntry, CommandGraphResult, GraphStep, PendingPerson, ResultGetResult, Run, RunState,
    StepKind, StepLane, StepRow, StepSettled, TaskStatus,
};
use serde_json::{Map, Value as Json};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::ApprovalChannel;
use super::error::ActionError;
use super::{AppCore, result, strings};

/// What the core read of a flow's run beside its record.
#[derive(Debug)]
pub(crate) struct FlowRunModel {
    pub graph: Graph,
    /// The run's step rows; empty when the runtime didn't give them.
    pub steps: Vec<StepRow>,
    /// The runs the rows name, by run ID, as `run.status` gave them.
    pub runs: BTreeMap<String, Run>,
    /// When the core last read the rows, by its clock: the timeline's "now".
    pub read_at: i64,
    /// A sub-flow's parent's graph, read while the parent's stop names a command.
    pub parent_graph: Option<Box<CommandGraphResult>>,
    /// The open offers its steps made, as `offer.list` lists them for this run; empty when the
    /// runtime doesn't serve it.
    pub offers: Vec<PendingPerson>,
    /// `result.get` of each step run that ran, by run ID, which the outline's lines read: its
    /// process outcome, summary and accepted outputs. Read once each, since an ended run's
    /// result doesn't change.
    pub results: BTreeMap<String, ResultGetResult>,
    /// `artifact.list` of each step run whose result names deliverables, by run ID, read once
    /// the flow's run ended, for the file its summary opens.
    pub kept: BTreeMap<String, Vec<ArtifactEntry>>,
}

impl FlowRunModel {
    /// Prefer the concrete failure to a fan-out or scope recording the same failure. A
    /// fan-out refused before expanding has its own cause, so it keeps its place in order.
    fn failed_row(&self) -> Option<&StepRow> {
        let mut failed = self.steps.iter().filter(|row| row.failed == Some(true));
        failed
            .clone()
            .find(|row| {
                row.settled == Some(StepSettled::Refused)
                    || (!row.fans_out && row.kind != StepKind::Scope)
            })
            .or_else(|| failed.next())
    }

    pub(super) fn failed_step(&self) -> Option<String> {
        let row = self.failed_row()?;
        let child = row.run_id.as_ref().and_then(|id| self.runs.get(id));
        let read = row.run_id.as_ref().and_then(|id| self.results.get(id));
        let state = child
            .map(|run| run.state)
            .or(row.run_state)
            .or_else(|| read.map(|r| r.state));
        let process = child
            .and_then(|run| run.process_outcome.as_ref())
            .or_else(|| read.and_then(|r| r.process_outcome.as_ref()));
        let task = read
            .and_then(|r| r.task_outcome.as_ref())
            .or_else(|| child.and_then(|run| run.task_outcome.as_ref()));
        let refused = row.settled == Some(StepSettled::Refused);
        let spawn_error = process.and_then(|outcome| outcome.spawn_error.as_deref());
        let started = !refused && state != Some(RunState::Rejected) && spawn_error.is_none();
        let reason = if refused {
            row.reason
                .as_deref()
                .and_then(strings::step_refused_reason)
                .map(str::to_owned)
        } else if state == Some(RunState::Rejected) {
            child
                .and_then(|run| run.rejection.as_ref())
                .map(|error| error.message.clone())
        } else if let Some(error) = spawn_error {
            Some(error.to_owned())
        } else {
            let summary = read.and_then(result::reported).and_then(result::summary);
            match state {
                Some(RunState::TimedOut) => Some(strings::STEP_TIMEOUT.to_owned()),
                Some(RunState::Cancelled) => Some(strings::STEP_CANCELLED.to_owned()),
                Some(RunState::InterruptedUnknown) => Some(strings::STEP_INTERRUPTED.to_owned()),
                _ if task.is_some_and(|outcome| outcome.outputs_accepted == Some(false)) => {
                    Some(strings::STEP_OUTPUTS_MISSING.to_owned())
                }
                _ if summary.is_some() => summary,
                Some(RunState::Succeeded)
                    if task.and_then(|t| t.status).or(row.task_status)
                        == Some(TaskStatus::Failed) =>
                {
                    Some(strings::STEP_TASK_FAILED.to_owned())
                }
                Some(RunState::Failed) => process.and_then(|outcome| {
                    result::process_line(
                        outcome,
                        RunState::Failed,
                        child.and_then(|run| run.accepted_exit_codes.as_deref()),
                    )
                }),
                _ => None,
            }
        };
        // Item labels can be derived from inputs. Copy only the ordinal to the clipboard.
        let item = row
            .items
            .last()
            .map(|index| strings::item_label(None, *index));
        Some(strings::result_step_failed(
            &row.step,
            item.as_deref(),
            started,
            reason.as_deref(),
        ))
    }
}

/// The flow's graph, or why there is none.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Graph {
    Read(Box<CommandGraphResult>),
    /// The runtime doesn't serve `command.graph`.
    Unserved,
    /// The runtime refused it: the flow's file can't be read now.
    Unread,
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Reads what a flow's run shows beside its record: its graph, its step rows and the runs
    /// they name. Any other run has none.
    pub(super) fn read_flow(&mut self, run: &Run) -> Result<Option<FlowRunModel>, ActionError> {
        if run.flow.is_none() {
            return Ok(None);
        }
        let graph = match ops::served(ops::command_graph(&mut self.client, &run.command.id)) {
            Ok(Some(graph)) => Graph::Read(Box::new(graph)),
            Ok(None) => Graph::Unserved,
            Err(ClientError::Refused(_)) => Graph::Unread,
            Err(other) => return Err(other.into()),
        };
        let mut flow = FlowRunModel {
            graph,
            steps: Vec::new(),
            runs: BTreeMap::new(),
            read_at: 0,
            parent_graph: None,
            offers: Vec::new(),
            results: BTreeMap::new(),
            kept: BTreeMap::new(),
        };
        self.read_flow_rows(run, &mut flow)?;
        Ok(Some(flow))
    }

    fn read_flow_rows(&mut self, run: &Run, flow: &mut FlowRunModel) -> Result<(), ActionError> {
        flow.steps = match ops::served(ops::run_steps(&mut self.client, &run.run_id)) {
            Ok(rows) => rows.unwrap_or_default(),
            Err(ClientError::Refused(_)) => Vec::new(),
            Err(other) => return Err(other.into()),
        };
        let went_on = run
            .flow
            .as_ref()
            .is_some_and(|facts| facts.continued_past_failure == Some(true));
        // The waiting steps the person opened, whose runs say how they answered.
        let opened: Vec<String> = {
            let shape = Shape::new(match &flow.graph {
                Graph::Read(graph) => Some(graph.as_ref()),
                Graph::Unserved | Graph::Unread => None,
            });
            flow.steps
                .iter()
                .filter(|row| waits_for_person(&shape, &row.step))
                .filter_map(|row| row.run_id.clone())
                .collect()
        };
        let mut named: Vec<String> = opened;
        if result::ended(run.state)
            && let Some(id) = flow.failed_row().and_then(|row| row.run_id.as_ref())
        {
            named.push(id.clone());
        }
        for row in &flow.steps {
            if row.lane == StepLane::Active
                && let Some(run_id) = &row.run_id
            {
                named.push(run_id.clone());
            }
            if let Some(waiting) = &row.waiting {
                named.extend(waiting.run_ids.iter().cloned());
            }
            // A hand-off's run, which its item's line says started and how it stands.
            if let Some(run_id) = &row.handed_off_run_id {
                named.push(run_id.clone());
            }
            if let Some(run_id) = row
                .duplicate_of
                .as_ref()
                .and_then(|held| held.run_id.as_ref())
            {
                named.push(run_id.clone());
            }
            if went_on
                && row.items.is_empty()
                && row.failed == Some(true)
                && let Some(run_id) = &row.run_id
            {
                named.push(run_id.clone());
            }
        }
        if let Some(parent) = &run.parent {
            named.push(parent.run_id.clone());
        }
        let mut runs = self.read_runs_named(named)?;
        // The flow runs that handed off the runs holding a deduplicated hand-off's key.
        let handed_off_by: Vec<String> = flow
            .steps
            .iter()
            .filter_map(|row| row.duplicate_of.as_ref()?.run_id.as_ref())
            .filter_map(|run_id| runs.get(run_id)?.parent.as_ref())
            .map(|parent| parent.run_id.clone())
            .filter(|run_id| !runs.contains_key(run_id))
            .collect();
        runs.extend(self.read_runs_named(handed_off_by)?);
        flow.parent_graph = self.read_parent_graph(run, &runs, flow.parent_graph.take())?;
        flow.runs = runs;
        flow.offers = if flow.steps.iter().any(|row| row.offer_id.is_some()) {
            match ops::served(ops::offer_list(&mut self.client, Some(&run.run_id))) {
                Ok(listed) => listed.unwrap_or_default(),
                Err(ClientError::Refused(_)) => Vec::new(),
                Err(other) => return Err(other.into()),
            }
        } else {
            Vec::new()
        };
        self.read_step_results(run, flow)?;
        flow.read_at = self.config.clock.now();
        Ok(())
    }

    /// `result.get` of each step run that ran and hasn't been read, and once the flow's run
    /// ended, `artifact.list` of each whose result names deliverables. A run the runtime refuses
    /// or doesn't serve is left out.
    fn read_step_results(&mut self, run: &Run, flow: &mut FlowRunModel) -> Result<(), ActionError> {
        let ran: Vec<String> = flow
            .steps
            .iter()
            .filter(|row| row.settled == Some(StepSettled::Ran))
            .filter_map(|row| row.run_id.clone())
            .collect();
        for run_id in ran {
            if !flow.results.contains_key(&run_id) {
                match ops::served(ops::result_get(&mut self.client, &run_id)) {
                    Ok(Some(read)) => {
                        flow.results.insert(run_id.clone(), read);
                    }
                    Ok(None) | Err(ClientError::Refused(_)) => {}
                    Err(other) => return Err(other.into()),
                }
            }
            let delivers = flow
                .results
                .get(&run_id)
                .and_then(|read| read.result.as_ref())
                .and_then(|reported| reported.get("deliverables"))
                .and_then(Json::as_array)
                .is_some_and(|listed| !listed.is_empty());
            if delivers && result::ended(run.state) && !flow.kept.contains_key(&run_id) {
                match self.list_artifacts(&run_id) {
                    Ok(Some(listed)) => {
                        flow.kept.insert(run_id, listed);
                    }
                    Ok(None) | Err(ActionError::Client(ClientError::Refused(_))) => {}
                    Err(other) => return Err(other),
                }
            }
        }
        Ok(())
    }

    /// `run.status` of each run named, once each. A run the person can't read, or one the
    /// runtime no longer has, is left out.
    fn read_runs_named(
        &mut self,
        mut named: Vec<String>,
    ) -> Result<BTreeMap<String, Run>, ActionError> {
        named.sort();
        named.dedup();
        let mut runs = BTreeMap::new();
        for run_id in named {
            match ops::run_status(&mut self.client, &run_id) {
                Ok(status) => {
                    runs.insert(run_id, status.run);
                }
                Err(ClientError::Refused(_)) => {}
                Err(other) => return Err(other.into()),
            }
        }
        Ok(runs)
    }

    /// A sub-flow's parent's graph while the parent's first stop names a command of its own
    /// steps, kept from the last read while it is the same flow's; none for any other run.
    fn read_parent_graph(
        &mut self,
        run: &Run,
        runs: &BTreeMap<String, Run>,
        kept: Option<Box<CommandGraphResult>>,
    ) -> Result<Option<Box<CommandGraphResult>>, ActionError> {
        let Some(parent) = run
            .parent
            .as_ref()
            .filter(|parent| !parent.detached)
            .and_then(|parent| runs.get(&parent.run_id))
        else {
            return Ok(None);
        };
        let names_a_step = parent
            .flow
            .as_ref()
            .and_then(|facts| facts.stop.as_ref())
            .and_then(|stop| stop.command_id.as_deref())
            .is_some_and(|id| id != parent.command.id);
        if !names_a_step {
            return Ok(None);
        }
        if let Some(kept) = kept.filter(|graph| graph.command.id == parent.command.id) {
            return Ok(Some(kept));
        }
        match ops::served(ops::command_graph(&mut self.client, &parent.command.id)) {
            Ok(graph) => Ok(graph.map(Box::new)),
            Err(ClientError::Refused(_)) => Ok(None),
            Err(other) => Err(other.into()),
        }
    }
}

/// One entry of a flow's block as the graph or a preview lists it, in written order: what its
/// number in the outline depends on.
pub(super) struct OutlineEntry<'a> {
    pub(super) name: &'a str,
    /// The scope around it; none at the top level.
    pub(super) scope: Option<&'a str>,
    /// The steps of its list it follows, by its `needs` or by default.
    pub(super) follows: &'a [String],
    /// Whether it is a clean-up step.
    pub(super) always: bool,
    /// Whether it is a service, which starts in written order and so never branches.
    pub(super) service: bool,
}

/// An entry's number in the outline, and the branch it is lettered in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OutlineNumber {
    /// "1", "3.1", "4a", "3.2b"; empty for one whose scope isn't listed before it.
    pub(super) number: String,
    /// The branch it sits in, counted from 1 in the outline's order: the steps that share its
    /// number, and a branching scope's inner entries with them. None outside one.
    pub(super) branch: Option<u64>,
}

/// Each entry's number in the outline, for entries in the outline's order: a top-level one counted
/// from 1, one in a scope counted under the scope's number, "3.1", and none for one whose scope
/// isn't listed before it. Scopes don't nest, so only a top-level entry numbers others.
///
/// Steps written one after another in the same list that follow the same steps, neither a
/// service nor one a clean-up step where the other isn't, run beside each other: they are
/// branches, and share one number with a letter each, "4a", "4b". A step's default is to follow
/// the one written before it, so only `needs` makes branches.
pub(super) fn outline_numbers(entries: &[OutlineEntry<'_>]) -> Vec<OutlineNumber> {
    // Each entry's first branch-mate: the entry that starts the run it joins, or itself.
    let mut first: Vec<usize> = Vec::with_capacity(entries.len());
    let mut last_in_list: BTreeMap<Option<&str>, usize> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let joins = last_in_list.get(&entry.scope).copied().filter(|&before| {
            let other = &entries[before];
            !entry.service
                && !other.service
                && entry.always == other.always
                && same_steps(entry.follows, other.follows)
        });
        first.push(joins.map_or(index, |before| first[before]));
        last_in_list.insert(entry.scope, index);
    }
    let mut size: BTreeMap<usize, usize> = BTreeMap::new();
    for &start in &first {
        *size.entry(start).or_default() += 1;
    }
    let mut top = 0;
    let mut branches = 0;
    // The number each run of branches takes, its letters so far and its branch, by its first entry.
    let mut runs: BTreeMap<usize, (String, usize, Option<u64>)> = BTreeMap::new();
    // Each listed scope's number, how many runs it numbered, and the branch it sits in.
    let mut scopes: BTreeMap<&str, (String, usize, Option<u64>)> = BTreeMap::new();
    let mut numbers = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let start = first[index];
        if start == index {
            let base = match entry.scope {
                None => {
                    top += 1;
                    Some((top.to_string(), None))
                }
                Some(scope) => scopes.get_mut(scope).map(|(number, count, branch)| {
                    *count += 1;
                    (format!("{number}.{count}"), *branch)
                }),
            };
            let Some((base, around)) = base else {
                numbers.push(OutlineNumber::default());
                continue;
            };
            let branch = if size.get(&start).copied().unwrap_or(1) > 1 {
                branches += 1;
                Some(branches)
            } else {
                None
            };
            // A branching scope's inner entries sit in its branch, whatever their own.
            runs.insert(start, (base, 0, around.or(branch)));
        }
        let Some((base, letters, branch)) = runs.get_mut(&start) else {
            numbers.push(OutlineNumber::default());
            continue;
        };
        let number = if size.get(&start).copied().unwrap_or(1) > 1 {
            *letters += 1;
            format!("{base}{}", branch_letter(*letters))
        } else {
            base.clone()
        };
        if entry.scope.is_none() {
            scopes.insert(entry.name, (number.clone(), 0, *branch));
        }
        numbers.push(OutlineNumber {
            number,
            branch: *branch,
        });
    }
    numbers
}

/// Whether two entries follow the same steps, in whatever order their `needs` lists them.
fn same_steps(one: &[String], other: &[String]) -> bool {
    let mut one: Vec<&String> = one.iter().collect();
    let mut other: Vec<&String> = other.iter().collect();
    one.sort();
    other.sort();
    one == other
}

/// A branch's letter by its place among its run, from 1: "a" to "z", then "aa".
fn branch_letter(place: usize) -> String {
    let mut letters = Vec::new();
    let mut rest = place;
    while rest > 0 {
        rest -= 1;
        letters.push(char::from(b'a' + (rest % 26) as u8));
        rest /= 26;
    }
    letters.iter().rev().collect()
}

/// What the graph says of each step: its place, its child, and its member of the flow block.
pub(super) struct Shape<'g> {
    pub(super) graph: Option<&'g CommandGraphResult>,
    /// Each step's graph entry and its number, by its name.
    steps: BTreeMap<&'g str, (&'g GraphStep, OutlineNumber)>,
    /// Each step's and service's member of the flow block, by its name.
    members: BTreeMap<String, &'g Map<String, Json>>,
}

impl<'g> Shape<'g> {
    pub(super) fn new(graph: Option<&'g CommandGraphResult>) -> Self {
        let mut steps = BTreeMap::new();
        let mut members = BTreeMap::new();
        if let Some(graph) = graph {
            let entries: Vec<OutlineEntry<'_>> = graph
                .steps
                .iter()
                .map(|step| OutlineEntry {
                    name: &step.step,
                    scope: step.scope.as_deref(),
                    follows: &step.follows,
                    always: step.always,
                    service: step.kind == StepKind::Service,
                })
                .collect();
            let numbers = outline_numbers(&entries);
            for (step, number) in graph.steps.iter().zip(numbers) {
                steps.insert(step.step.as_str(), (step, number));
            }
            collect_members(graph.flow.get("steps"), &mut members);
        }
        Self {
            graph,
            steps,
            members,
        }
    }

    pub(super) fn step(&self, name: &str) -> Option<&'g GraphStep> {
        self.steps.get(name).map(|(step, _)| *step)
    }

    pub(super) fn number(&self, name: &str) -> String {
        self.steps
            .get(name)
            .map(|(_, number)| number.number.clone())
            .unwrap_or_default()
    }

    pub(super) fn scope_of(&self, name: &str) -> Option<&'g str> {
        self.step(name).and_then(|step| step.scope.as_deref())
    }

    pub(super) fn member(&self, name: &str) -> Option<&'g Map<String, Json>> {
        self.members.get(name).copied()
    }

    pub(super) fn child(&self, name: &str) -> Option<&'g overcoil_protocol::ops::GraphChild> {
        let graph = self.graph?;
        let id = self.step(name)?.child.as_deref()?;
        graph.children.iter().find(|child| child.command_id == id)
    }

    /// The child's title, or the step's name.
    pub(super) fn title(&self, name: &str) -> String {
        self.child(name)
            .and_then(|child| child.title.clone())
            .unwrap_or_else(|| name.to_owned())
    }
}

/// Every step and service member of a list of steps, inner steps and services included.
pub(super) fn collect_members<'g>(
    steps: Option<&'g Json>,
    into: &mut BTreeMap<String, &'g Map<String, Json>>,
) {
    for step in steps.and_then(Json::as_array).into_iter().flatten() {
        let Some(member) = step.as_object() else {
            continue;
        };
        if let Some(id) = member.get("id").and_then(Json::as_str) {
            into.insert(id.to_owned(), member);
        }
        collect_members(member.get("steps"), into);
        collect_members(member.get("services"), into);
    }
}

/// Whether the step is a waiting step: `person: wait` in its flow's block.
pub(super) fn waits_for_person(shape: &Shape<'_>, step: &str) -> bool {
    shape
        .member(step)
        .and_then(|member| member.get("person"))
        .and_then(Json::as_str)
        == Some("wait")
}

#[cfg(test)]
mod tests {
    use super::{OutlineEntry, OutlineNumber, branch_letter, outline_numbers};

    /// An entry of `scope` named `name` that follows `follows`.
    fn entry<'a>(name: &'a str, scope: Option<&'a str>, follows: &'a [String]) -> OutlineEntry<'a> {
        OutlineEntry {
            name,
            scope,
            follows,
            always: false,
            service: false,
        }
    }

    fn steps(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn numbered(numbers: &[OutlineNumber]) -> Vec<(&str, Option<u64>)> {
        numbers
            .iter()
            .map(|number| (number.number.as_str(), number.branch))
            .collect()
    }

    #[test]
    fn steps_that_follow_the_same_steps_share_a_number_with_a_letter_each() {
        let (none, one, two, three) = (steps(&[]), steps(&["a"]), steps(&["b"]), steps(&["c"]));
        let four = steps(&["c"]);
        let after = steps(&["d", "e"]);
        let numbers = outline_numbers(&[
            entry("a", None, &none),
            entry("b", None, &one),
            entry("c", None, &two),
            entry("d", None, &three),
            entry("e", None, &four),
            entry("f", None, &after),
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1", None),
                ("2", None),
                ("3", None),
                ("4a", Some(1)),
                ("4b", Some(1)),
                ("5", None)
            ]
        );
    }

    #[test]
    fn the_order_of_needs_doesnt_matter_and_a_step_between_ends_the_run() {
        let (none, both, reversed, other) = (
            steps(&[]),
            steps(&["a", "b"]),
            steps(&["b", "a"]),
            steps(&["a"]),
        );
        let numbers = outline_numbers(&[
            entry("a", None, &none),
            entry("b", None, &none),
            entry("c", None, &both),
            entry("d", None, &reversed),
            entry("e", None, &other),
            entry("f", None, &both),
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1a", Some(1)),
                ("1b", Some(1)),
                ("2a", Some(2)),
                ("2b", Some(2)),
                ("3", None),
                ("4", None)
            ]
        );
    }

    #[test]
    fn services_and_clean_up_steps_beside_other_steps_never_branch() {
        let none = steps(&[]);
        let numbers = outline_numbers(&[
            entry("scope", None, &none),
            OutlineEntry {
                service: true,
                ..entry("server", Some("scope"), &none)
            },
            OutlineEntry {
                service: true,
                ..entry("db", Some("scope"), &none)
            },
            entry("check", Some("scope"), &none),
            OutlineEntry {
                always: true,
                ..entry("tidy", None, &none)
            },
            OutlineEntry {
                always: true,
                ..entry("report", None, &none)
            },
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1", None),
                ("1.1", None),
                ("1.2", None),
                ("1.3", None),
                ("2a", Some(1)),
                ("2b", Some(1))
            ]
        );
    }

    #[test]
    fn a_branching_scopes_inner_steps_sit_in_its_branch_and_number_under_it() {
        let (none, one) = (steps(&[]), steps(&["a"]));
        let numbers = outline_numbers(&[
            entry("a", None, &none),
            entry("scope", None, &one),
            entry("inner", Some("scope"), &none),
            entry("beside", Some("scope"), &none),
            entry("b", None, &one),
            entry("lost", Some("unknown"), &none),
        ]);
        assert_eq!(
            numbered(&numbers),
            [
                ("1", None),
                ("2a", Some(1)),
                ("2a.1a", Some(1)),
                ("2a.1b", Some(1)),
                ("2b", Some(1)),
                ("", None)
            ]
        );
    }

    #[test]
    fn letters_run_past_z() {
        assert_eq!(
            [1, 2, 26, 27, 52, 53].map(branch_letter),
            ["a", "b", "z", "aa", "az", "ba"]
        );
    }
}
