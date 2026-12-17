//! What the coordinator runs of a flow: its call steps, services and scopes, each call step's and
//! service's child by its ID, the bindings it passes, the steps it follows, its condition,
//! whether it is a clean-up step, its fan-out and what a failure does to its list; each scope's
//! services, leases and inner steps; the flow's `max_parallel`; and what the flow's end reads of
//! them: its `result`, its `outputs` and the steps it keeps.
//!
//! The plan lists every step, service and scope of the block once, in the order `command.graph`
//! lists them: each top-level step, and after a scope its services and then its inner steps. Each
//! names the scope whose list holds it, none at the top level; a service names its scope though
//! it is in no list.
//!
//! The coordinator runs a flow whose call steps are command steps of a version 1 command or a
//! version 2 work command, and `flow` steps whose child is a sub-flow, ordered by `needs` or by
//! default within their list, each with its `when`, `on_failure`, `always`, bounded `for_each`,
//! `poll`, `retry` and `detach`, and the person in front of it with
//! `wait_seconds`, binding literals, the flow's own inputs, an earlier step's outputs, collected
//! outputs and deliverables, its fan-out's item and its scope's, and its scope's readiness values
//! and leases; and scopes with their services and leases, each item of a scope with `for_each`
//! running all of it. A flow block that uses any other member is one this runtime does not run:
//! [`plan`] names the first such member, and the flow's valid-definition gate refuses it as a
//! format version it doesn't run, so nothing of it starts.

use serde_json::Value as JsonValue;

use overcoil_engine::example::{Assertion, AssertionCheck};
use overcoil_format::v2::{
    self, ConditionForm, DEFAULT_OFFER_SECONDS, FlowStep, Kind, OnFailure, Person, SourceForm,
    StepBody,
};
use overcoil_store::flows::LeaseRange;

/// Where a step's binding, or its fan-out's list, takes its value from.
#[derive(Debug, Clone, PartialEq)]
pub enum Binding {
    /// A value written in the flow block.
    Literal(JsonValue),
    /// The flow's own parameter of this name.
    Input(String),
    /// The value at a JSON Pointer in an earlier step's outputs.
    Output { step: String, pointer: String },
    /// The values at a JSON Pointer in the outputs of every item of an earlier fan-out step, in
    /// item order, leaving out the items whose value isn't available.
    Collect { step: String, pointer: String },
    /// The resolved path of the first deliverable with a label in an earlier step's result.
    Deliverable { step: String, label: String },
    /// The value at a JSON Pointer in the current item of the fan-out named `item`: the step's
    /// own, or the scope's around it.
    Each { item: String, pointer: String },
    /// The value at a JSON Pointer in the readiness value of a service of the step's scope.
    Ready { service: String, pointer: String },
    /// The integer the step's scope leased under this name.
    Lease(String),
}

/// A step's condition (`spec/format/flows.md`, conditions).
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    /// The step's run ended in one of these run states.
    Process {
        step: String,
        states: Vec<String>,
    },
    /// The step's task outcome has one of these statuses.
    Task {
        step: String,
        statuses: Vec<String>,
    },
    /// The assertion holds over the step's outputs.
    Assert {
        step: String,
        assertion: Assertion,
    },
    /// The assertion holds over the flow's own parameter.
    Input {
        input: String,
        assertion: Assertion,
    },
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
}

/// A step's fan-out: its list, read from `over`, the name `each` bindings give its item, how long
/// it may be and how many of its items may be live at once.
#[derive(Debug, Clone, PartialEq)]
pub struct FanOut {
    pub over: Binding,
    pub item: String,
    pub max_items: u32,
    pub max_parallel: u32,
}

/// One of the flow's own outputs: its name, and the step and pointer it reads, from every item
/// of a fan-out step when it collects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanOutput {
    pub name: String,
    pub step: String,
    pub pointer: String,
    pub collect: bool,
}

/// A step's poll: its child runs again every `every_ms` until `until` holds over an attempt's
/// outputs, or `max_ms` has passed since its first attempt started.
#[derive(Debug, Clone, PartialEq)]
pub struct Poll {
    pub every_ms: i64,
    pub max_ms: i64,
    pub until: Assertion,
}

/// A step's retry: its child runs again after `delay_ms` when an attempt ends in one of `states`,
/// up to `attempts` more times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retry {
    pub attempts: u32,
    pub states: Vec<String>,
    pub delay_ms: i64,
}

/// A step's hand-off (`spec/protocol/operations.md`, detached runs): its child runs as a run of
/// its own that the flow doesn't wait for, deduplicated by the string form of `dedupe_key`, and
/// at most `max_live` of the step's hand-offs are live at once and `max_per_day` start each day.
#[derive(Debug, Clone, PartialEq)]
pub struct Detach {
    pub dedupe_key: Binding,
    pub max_live: u32,
    pub max_per_day: u32,
}

/// What a planned step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanKind {
    /// A call step, which runs its child.
    Call,
    /// A scope's service, which runs its child until its scope ends.
    Service,
    /// A scope, which runs no child: its services, then its inner steps.
    Scope,
}

/// One call step, service or scope.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanStep {
    pub name: String,
    pub kind: PlanKind,
    /// The scope whose list holds it, or whose service it is; none at the top level.
    pub scope: Option<String>,
    /// The child's command ID; empty for a scope.
    pub child: String,
    /// Whether the child is a sub-flow, which the step runs as a flow's run of its own under the
    /// flow's run (`spec/policy/flows.md`, terms).
    pub sub_flow: bool,
    /// The child parameters the step binds, in written order.
    pub bindings: Vec<(String, Binding)>,
    pub on_failure: OnFailure,
    /// The steps it follows: its `needs`, or the step written before it.
    pub follows: Vec<String>,
    pub when: Option<Condition>,
    /// Whether it is a clean-up step.
    pub always: bool,
    pub for_each: Option<FanOut>,
    /// The person in front of its child (`spec/policy/flows.md`, person steps).
    pub person: Option<Person>,
    /// How long a waiting step stays parked on the person, in seconds.
    pub wait_seconds: Option<u32>,
    /// How long an offer the step makes stays open, in seconds: its `offer_seconds`, or 24 hours
    /// when it leaves it out (`spec/format/flows.md`, people and hand-offs).
    pub offer_seconds: u32,
    pub poll: Option<Poll>,
    pub retry: Option<Retry>,
    /// A command step's hand-off.
    pub detach: Option<Detach>,
    /// A scope's leases, each a name and its range, in written order.
    pub leases: Vec<LeaseRange>,
}

impl PlanStep {
    /// A top-level call step that runs `child` with nothing else declared, after the step
    /// written before it.
    pub fn new(name: &str, child: &str) -> Self {
        Self {
            name: name.to_owned(),
            kind: PlanKind::Call,
            scope: None,
            child: child.to_owned(),
            sub_flow: false,
            bindings: Vec::new(),
            on_failure: OnFailure::Stop,
            follows: Vec::new(),
            when: None,
            always: false,
            for_each: None,
            person: None,
            wait_seconds: None,
            offer_seconds: DEFAULT_OFFER_SECONDS,
            poll: None,
            retry: None,
            detach: None,
            leases: Vec::new(),
        }
    }

    /// Whether it runs a child: a call step or a service.
    pub fn runs_a_child(&self) -> bool {
        self.kind != PlanKind::Scope
    }
}

/// The steps, services and scopes of a flow the coordinator runs, in the order `command.graph`
/// lists them; how many of its step runs may be live at once; the steps its `result` names; its
/// own outputs, in written order; and the steps `keep` names.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub steps: Vec<PlanStep>,
    pub max_parallel: u32,
    pub result: Vec<String>,
    pub outputs: Vec<PlanOutput>,
    pub keep: Vec<String>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            steps: Vec::new(),
            max_parallel: 1,
            result: Vec::new(),
            outputs: Vec::new(),
            keep: Vec::new(),
        }
    }
}

impl Plan {
    /// The distinct children the steps and services name, ordered by command ID, as a flow's
    /// pins are.
    pub fn children(&self) -> Vec<String> {
        let mut children: Vec<String> = self
            .steps
            .iter()
            .filter(|step| step.runs_a_child())
            .map(|step| step.child.clone())
            .collect();
        children.sort();
        children.dedup();
        children
    }

    /// The step, service or scope of this name.
    pub fn step(&self, name: &str) -> Option<&PlanStep> {
        self.steps.iter().find(|step| step.name == name)
    }

    /// The steps of the list `scope` holds, the top-level list for none, in written order: its
    /// call steps and scopes, never a service.
    pub fn list<'a>(&'a self, scope: Option<&'a str>) -> impl Iterator<Item = &'a PlanStep> {
        self.steps
            .iter()
            .filter(move |step| step.kind != PlanKind::Service && step.scope.as_deref() == scope)
    }

    /// The services of the scope `scope`, in written order.
    pub fn services_of<'a>(&'a self, scope: &'a str) -> impl Iterator<Item = &'a PlanStep> {
        self.steps.iter().filter(move |step| {
            step.kind == PlanKind::Service && step.scope.as_deref() == Some(scope)
        })
    }

    /// The scope around a step or a service.
    pub fn scope_of(&self, step: &PlanStep) -> Option<&PlanStep> {
        self.step(step.scope.as_deref()?)
    }

    /// Whether a step runs as a clean-up step: it is one, or it is a service or an inner step
    /// of a scope that is one (`spec/format/flows.md`, clean-up steps).
    pub fn cleanup(&self, step: &PlanStep) -> bool {
        step.always || self.scope_of(step).is_some_and(|scope| scope.always)
    }

    /// Whether a step's caller gate reads its flow's stops as a clean-up step's, leaving out a
    /// cancellation and a withdrawn requester: a clean-up step without `detach`. A detached inner
    /// step of a clean-up scope hands off only while its flow runs and nothing has stopped it
    /// (`spec/policy/flows.md`, the flow-run caller), so any stop skips it.
    pub fn reads_stops_as_cleanup(&self, step: &PlanStep) -> bool {
        self.cleanup(step) && step.detach.is_none()
    }

    /// Whether the scope around `step` fans out, so each of its instances sits in one item of
    /// the scope (`spec/protocol/operations.md`, step rows).
    pub fn in_fan_out(&self, step: &PlanStep) -> bool {
        self.scope_of(step)
            .is_some_and(|scope| scope.for_each.is_some())
    }

    /// How many indexes the items path of an instance of `step` that holds its work has: one for
    /// the fan-out scope around it, and one for its own `for_each`. A step with `for_each` has
    /// its row as a whole one index shorter.
    pub fn depth(&self, step: &PlanStep) -> usize {
        usize::from(self.in_fan_out(step)) + usize::from(step.for_each.is_some())
    }

    /// The scope item an instance of `step` sits in: the leading index of its items path inside
    /// a fan-out scope, none outside one.
    pub fn at_of<'a>(&self, step: &PlanStep, items: &'a [u16]) -> &'a [u16] {
        let depth = usize::from(self.in_fan_out(step)).min(items.len());
        items.get(..depth).unwrap_or_default()
    }

    /// Where a reader sitting in the scope item `at` finds the instance of `step` it reads: in
    /// that item when `step` sits in a fan-out scope, which is then the reader's own scope, as
    /// `needs`, a condition and a binding that doesn't collect only read (`spec/format/flows.md`,
    /// references); at no item otherwise.
    pub fn at_for<'a>(&self, step: &PlanStep, at: &'a [u16]) -> &'a [u16] {
        if self.in_fan_out(step) { at } else { &[] }
    }
}

/// The member of a flow block this runtime does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported(pub &'static str);

/// A binding's source as the coordinator reads it.
fn binding(form: &SourceForm) -> Binding {
    match form {
        SourceForm::Literal(value) => Binding::Literal(value.clone()),
        SourceForm::Input(name) => Binding::Input(name.name.clone()),
        SourceForm::Output { from, pointer } => Binding::Output {
            step: from.name.clone(),
            pointer: pointer.clone(),
        },
        SourceForm::Collect { from, pointer } => Binding::Collect {
            step: from.name.clone(),
            pointer: pointer.clone(),
        },
        SourceForm::Deliverable { from, label } => Binding::Deliverable {
            step: from.name.clone(),
            label: label.clone(),
        },
        SourceForm::Each { item, pointer } => Binding::Each {
            item: item.name.clone(),
            pointer: pointer.clone(),
        },
        SourceForm::Ready { service, pointer } => Binding::Ready {
            service: service.name.clone(),
            pointer: pointer.clone(),
        },
        SourceForm::Lease(name) => Binding::Lease(name.name.clone()),
    }
}

/// The bindings of a step's or service's `inputs`, in written order.
fn bindings(inputs: Option<&v2::Inputs>) -> Vec<(String, Binding)> {
    inputs
        .iter()
        .flat_map(|inputs| &inputs.bindings)
        .map(|each| (each.parameter.name.clone(), binding(&each.source.form)))
        .collect()
}

/// The steps a step of a list follows: its `needs`, or the step written before it in its list.
fn follows(step: &FlowStep, before: Option<&FlowStep>) -> Vec<String> {
    match &step.needs {
        Some(needs) => needs.iter().map(|name| name.name.clone()).collect(),
        None => before
            .map(|before| before.id.name.clone())
            .into_iter()
            .collect(),
    }
}

/// An assertion of a condition or a poll's `until`, as the saved-example vocabulary checks it.
fn assertion_of(assertion: &v2::Assertion, member: &'static str) -> Result<Assertion, Unsupported> {
    Ok(Assertion {
        check: AssertionCheck::ALL
            .iter()
            .copied()
            .find(|check| check.as_str() == assertion.check)
            .ok_or(Unsupported(member))?,
        path: assertion.path.clone(),
        artifact: None,
        value: assertion.value.clone(),
        min: assertion.min,
        max: assertion.max,
        pattern: assertion.pattern.clone(),
    })
}

/// A condition as the coordinator evaluates it.
fn condition(form: &ConditionForm) -> Result<Condition, Unsupported> {
    Ok(match form {
        ConditionForm::Process { step, states } => Condition::Process {
            step: step.name.clone(),
            states: states.clone(),
        },
        ConditionForm::Task { step, statuses } => Condition::Task {
            step: step.name.clone(),
            statuses: statuses.clone(),
        },
        ConditionForm::Assert { step, assertion } => Condition::Assert {
            step: step.name.clone(),
            assertion: assertion_of(assertion, "when")?,
        },
        ConditionForm::Input { input, assertion } => Condition::Input {
            input: input.name.clone(),
            assertion: assertion_of(assertion, "when")?,
        },
        ConditionForm::All(all) => Condition::All(
            all.iter()
                .map(|each| condition(&each.form))
                .collect::<Result<_, _>>()?,
        ),
        ConditionForm::Any(any) => Condition::Any(
            any.iter()
                .map(|each| condition(&each.form))
                .collect::<Result<_, _>>()?,
        ),
        ConditionForm::Not(not) => Condition::Not(Box::new(condition(&not.form)?)),
    })
}

/// A call step of the list `scope` holds, written after `before`, or the first member it uses
/// that the coordinator does not run.
fn call_step(
    step: &FlowStep,
    before: Option<&FlowStep>,
    scope: Option<&str>,
) -> Result<PlanStep, Unsupported> {
    let (child, sub_flow) = match &step.body {
        StepBody::Command(child) => (child.id.clone(), false),
        StepBody::Flow(child) => (child.id.clone(), true),
        StepBody::Scope(_) => return Err(Unsupported("steps")),
    };
    Ok(PlanStep {
        kind: PlanKind::Call,
        scope: scope.map(str::to_owned),
        sub_flow,
        bindings: bindings(step.inputs.as_ref()),
        on_failure: step.on_failure,
        follows: follows(step, before),
        when: step
            .when
            .as_ref()
            .map(|when| condition(&when.form))
            .transpose()?,
        always: step.always,
        for_each: fan_out(step),
        person: step.person,
        wait_seconds: step.wait_seconds,
        offer_seconds: step.offer_seconds.unwrap_or(DEFAULT_OFFER_SECONDS),
        poll: step
            .poll
            .as_ref()
            .map(|poll| {
                Ok(Poll {
                    every_ms: i64::from(poll.every_seconds) * 1_000,
                    max_ms: i64::from(poll.max_seconds) * 1_000,
                    until: assertion_of(&poll.until, "poll")?,
                })
            })
            .transpose()?,
        retry: step.retry.as_ref().map(|retry| Retry {
            attempts: retry.attempts,
            states: retry.states.clone(),
            delay_ms: i64::from(retry.delay_seconds) * 1_000,
        }),
        detach: step.detach.as_ref().map(|detach| Detach {
            dedupe_key: binding(&detach.dedupe_key.form),
            max_live: detach.max_live,
            max_per_day: detach.max_per_day,
        }),
        ..PlanStep::new(&step.id.name, &child)
    })
}

/// A step's or a scope's fan-out, when it has `for_each`.
fn fan_out(step: &FlowStep) -> Option<FanOut> {
    step.for_each.as_ref().map(|fan| FanOut {
        over: binding(&fan.over.form),
        item: fan.item.name.clone(),
        max_items: fan.max_items,
        max_parallel: fan.max_parallel,
    })
}

/// The plan of a valid flow, or the first member it uses that the coordinator does not run.
pub fn plan(flow: &v2::Command) -> Result<Plan, Unsupported> {
    let v2::Run::Flow(block) = &flow.run else {
        return Err(Unsupported("runner"));
    };
    if flow.kind != Kind::Flow {
        return Err(Unsupported("runner"));
    }
    let graph = &block.graph;
    let mut outputs = Vec::with_capacity(graph.outputs.len());
    for output in &graph.outputs {
        let (from, pointer, collect) = match &output.source.form {
            SourceForm::Output { from, pointer } => (from, pointer, false),
            SourceForm::Collect { from, pointer } => (from, pointer, true),
            _ => return Err(Unsupported("outputs")),
        };
        outputs.push(PlanOutput {
            name: output.name.name.clone(),
            step: from.name.clone(),
            pointer: pointer.clone(),
            collect,
        });
    }
    let mut steps: Vec<PlanStep> = Vec::with_capacity(graph.steps.len());
    for (index, step) in graph.steps.iter().enumerate() {
        let before = index.checked_sub(1).and_then(|i| graph.steps.get(i));
        let StepBody::Scope(scope) = &step.body else {
            steps.push(call_step(step, before, None)?);
            continue;
        };
        let name = step.id.name.clone();
        steps.push(PlanStep {
            kind: PlanKind::Scope,
            child: String::new(),
            follows: follows(step, before),
            when: step
                .when
                .as_ref()
                .map(|when| condition(&when.form))
                .transpose()?,
            on_failure: step.on_failure,
            always: step.always,
            for_each: fan_out(step),
            leases: scope
                .leases
                .iter()
                .map(|lease| LeaseRange {
                    name: lease.name.name.clone(),
                    low: lease.low,
                    high: lease.high,
                })
                .collect(),
            ..PlanStep::new(&name, "")
        });
        for service in &scope.services {
            steps.push(PlanStep {
                kind: PlanKind::Service,
                scope: Some(name.clone()),
                bindings: bindings(service.inputs.as_ref()),
                ..PlanStep::new(&service.id.name, &service.command.id)
            });
        }
        for (inner_index, inner) in scope.steps.iter().enumerate() {
            let inner_before = inner_index.checked_sub(1).and_then(|i| scope.steps.get(i));
            steps.push(call_step(inner, inner_before, Some(&name))?);
        }
    }
    Ok(Plan {
        steps,
        max_parallel: flow.frontmatter.max_parallel.unwrap_or(1),
        result: graph.result.iter().map(|name| name.name.clone()).collect(),
        outputs,
        keep: graph.keep.iter().map(|name| name.name.clone()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_format::{Document, parse_document};

    fn flow(block: &str) -> v2::Command {
        let text = format!(
            "---\novercoil: 2\nid: \"ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3\"\nname: plan-flow\ntitle: Plan flow\nrisk: low\ntimeout_seconds: 60\nparams:\n  - name: word\n    type: text\n---\n\n# Plan flow\n\n## Run\n\n```flow\n{block}```\n"
        );
        let parsed = parse_document(text.as_bytes());
        match parsed.document {
            Some(Document::V2(command)) => *command,
            _ => panic!("{:?}", parsed.diagnostics),
        }
    }

    const CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    const SERVICE: &str = "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb1";

    #[test]
    fn sequential_command_steps_plan_in_written_order() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: {{input: word}}}}\n  - id: second\n    on_failure: continue\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\nresult: [second, first]\n"
        )))
        .unwrap();
        assert_eq!(plan.children(), [CHILD]);
        assert_eq!(plan.result, ["second", "first"]);
        assert_eq!(
            plan.steps
                .iter()
                .map(|step| (step.name.as_str(), step.on_failure))
                .collect::<Vec<_>>(),
            [("first", OnFailure::Stop), ("second", OnFailure::Continue)]
        );
        assert_eq!(
            plan.steps[0].bindings,
            [("word".to_owned(), Binding::Input("word".to_owned()))]
        );
        assert_eq!(
            plan.steps[1].bindings,
            [("word".to_owned(), Binding::Literal(JsonValue::from("hi")))]
        );
    }

    #[test]
    fn bindings_from_earlier_steps_outputs_and_keep_plan() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: first\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n  - id: second\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: {{from: first, output: /words/0}}, path: {{from: first, deliverable: report}}}}\noutputs:\n  said: {{from: second, output: /said}}\nkeep: [first]\n"
        )))
        .unwrap();
        assert_eq!(
            plan.steps[1].bindings,
            [
                (
                    "word".to_owned(),
                    Binding::Output {
                        step: "first".to_owned(),
                        pointer: "/words/0".to_owned()
                    }
                ),
                (
                    "path".to_owned(),
                    Binding::Deliverable {
                        step: "first".to_owned(),
                        label: "report".to_owned()
                    }
                ),
            ]
        );
        assert_eq!(
            plan.outputs,
            [PlanOutput {
                name: "said".to_owned(),
                step: "second".to_owned(),
                pointer: "/said".to_owned(),
                collect: false,
            }]
        );
        assert_eq!(plan.keep, ["first"]);
    }

    #[test]
    fn order_conditions_clean_up_and_fan_out_plan() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: list\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n  - id: side\n    needs: []\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n  - id: each\n    needs: [list]\n    when: {{all: [{{step: list, process: [succeeded]}}, {{not: {{step: list, assert: {{check: count, path: /names, max: 0}}}}}}]}}\n    on_failure: continue\n    for_each: {{over: {{from: list, output: /names}}, as: name, max_items: 10, max_parallel: 2}}\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: {{each: name, path: \"\"}}}}\n  - id: tidy\n    always: true\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\noutputs:\n  said: {{from: each, collect: /said}}\n"
        )))
        .unwrap();
        assert_eq!(plan.max_parallel, 1);
        let follows: Vec<(&str, Vec<String>)> = plan
            .steps
            .iter()
            .map(|step| (step.name.as_str(), step.follows.clone()))
            .collect();
        assert_eq!(
            follows,
            [
                ("list", vec![]),
                ("side", vec![]),
                ("each", vec!["list".to_owned()]),
                ("tidy", vec!["each".to_owned()]),
            ]
        );
        let each = plan.step("each").unwrap();
        assert_eq!(
            each.for_each,
            Some(FanOut {
                over: Binding::Output {
                    step: "list".to_owned(),
                    pointer: "/names".to_owned()
                },
                item: "name".to_owned(),
                max_items: 10,
                max_parallel: 2,
            })
        );
        assert_eq!(
            each.bindings,
            [(
                "word".to_owned(),
                Binding::Each {
                    item: "name".to_owned(),
                    pointer: String::new()
                }
            )]
        );
        let Some(Condition::All(all)) = &each.when else {
            panic!("{:?}", each.when);
        };
        assert_eq!(
            all[0],
            Condition::Process {
                step: "list".to_owned(),
                states: vec!["succeeded".to_owned()]
            }
        );
        let Condition::Not(not) = &all[1] else {
            panic!("{:?}", all[1]);
        };
        let Condition::Assert { assertion, .. } = not.as_ref() else {
            panic!("{not:?}");
        };
        assert_eq!(
            (assertion.check, assertion.max),
            (AssertionCheck::Count, Some(0))
        );
        assert!(plan.step("tidy").unwrap().always);
        assert_eq!(
            plan.outputs,
            [PlanOutput {
                name: "said".to_owned(),
                step: "each".to_owned(),
                pointer: "/said".to_owned(),
                collect: true,
            }]
        );
    }

    #[test]
    fn a_flow_step_plans_its_sub_flow_as_its_child() {
        const SUB: &str = "5c4b3a2d-1e0f-4a9b-8c7d-6e5f4a3b2c1d";
        let plan = plan(&flow(&format!(
            "steps:\n  - id: nested\n    flow: {{id: \"{SUB}\"}}\n    inputs: {{word: {{input: word}}}}\n  - id: after\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: {{from: nested, output: /said}}}}\nkeep: [nested]\n"
        )))
        .unwrap();
        assert_eq!(
            plan.steps
                .iter()
                .map(|step| (step.name.as_str(), step.child.as_str(), step.sub_flow))
                .collect::<Vec<_>>(),
            [("nested", SUB, true), ("after", CHILD, false)]
        );
        assert_eq!(plan.children(), [CHILD, SUB]);
        assert_eq!(plan.keep, ["nested"]);
    }

    /// An inner step of a scope may be a `flow` step too: its sub-flow runs in the scope's list,
    /// binding the scope's readiness value.
    #[test]
    fn a_flow_step_inside_a_scope_plans_its_sub_flow_in_the_scopes_list() {
        const SUB: &str = "5c4b3a2d-1e0f-4a9b-8c7d-6e5f4a3b2c1d";
        let plan = plan(&flow(&format!(
            "steps:\n  - id: site\n    services:\n      - id: server\n        command: {{id: \"{SERVICE}\"}}\n    steps:\n      - id: nested\n        flow: {{id: \"{SUB}\"}}\n        inputs: {{word: {{service: server, ready: /word}}}}\n"
        )))
        .unwrap();
        let nested = plan.step("nested").unwrap();
        assert_eq!(
            (
                nested.kind,
                nested.scope.as_deref(),
                nested.child.as_str(),
                nested.sub_flow
            ),
            (PlanKind::Call, Some("site"), SUB, true)
        );
        assert_eq!(plan.children(), [SUB, SERVICE]);
    }

    #[test]
    fn person_steps_plan_with_their_wait_and_offer_lifetime() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: offered\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    person: offer\n  - id: offered_longer\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    person: offer\n    offer_seconds: 604800\n  - id: waits\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    person: wait\n    wait_seconds: 600\n  - id: plain\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n"
        )))
        .unwrap();
        let people: Vec<(Option<Person>, Option<u32>, u32)> = plan
            .steps
            .iter()
            .map(|step| (step.person, step.wait_seconds, step.offer_seconds))
            .collect();
        assert_eq!(
            people,
            [
                (Some(Person::Offer), None, 86_400),
                (Some(Person::Offer), None, 604_800),
                (Some(Person::Wait), Some(600), 86_400),
                (None, None, 86_400)
            ]
        );
    }

    #[test]
    fn polls_and_retries_plan_in_milliseconds() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: watch\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    poll: {{every_seconds: 10, max_seconds: 60, until: {{check: equals, path: /done, value: true}}}}\n  - id: build\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    retry: {{attempts: 2, states: [failed, timed_out], delay_seconds: 5}}\n  - id: plain\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    retry: {{attempts: 1, states: [failed]}}\n"
        )))
        .unwrap();
        let watch = plan.step("watch").unwrap();
        let poll = watch.poll.as_ref().unwrap();
        assert_eq!((poll.every_ms, poll.max_ms), (10_000, 60_000));
        assert_eq!(
            (
                poll.until.check,
                poll.until.path.as_str(),
                &poll.until.value
            ),
            (
                AssertionCheck::Equals,
                "/done",
                &Some(JsonValue::Bool(true))
            )
        );
        assert_eq!(watch.retry, None);
        assert_eq!(
            plan.step("build").unwrap().retry,
            Some(Retry {
                attempts: 2,
                states: vec!["failed".to_owned(), "timed_out".to_owned()],
                delay_ms: 5_000,
            })
        );
        assert_eq!(plan.step("build").unwrap().poll, None);
        assert_eq!(
            plan.step("plain").unwrap().retry.as_ref().unwrap().delay_ms,
            0
        );
    }

    #[test]
    fn a_detached_step_plans_its_key_and_caps() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: hand\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    detach: {{dedupe_key: {{input: word}}, max_live: 2, max_per_day: 6}}\n  - id: plain\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n"
        )))
        .unwrap();
        assert_eq!(
            plan.step("hand").unwrap().detach,
            Some(Detach {
                dedupe_key: Binding::Input("word".to_owned()),
                max_live: 2,
                max_per_day: 6,
            })
        );
        assert_eq!(plan.step("plain").unwrap().detach, None);
        // A scope's inner step hands off as a top-level one does.
        let scoped = super::plan(&flow(&format!(
            "steps:\n  - id: site\n    leases: {{port: {{range: [1, 2]}}}}\n    steps:\n      - id: hand\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: hi}}\n        detach: {{dedupe_key: {{lease: port}}, max_live: 1, max_per_day: 3}}\n"
        )))
        .unwrap();
        let hand = scoped.step("hand").unwrap();
        assert_eq!(hand.scope.as_deref(), Some("site"));
        assert_eq!(
            hand.detach,
            Some(Detach {
                dedupe_key: Binding::Lease("port".to_owned()),
                max_live: 1,
                max_per_day: 3,
            })
        );
        // In a clean-up scope it is a clean-up step, yet reads every stop of its flow, as its
        // hand-off does; a step of that scope without `detach` reads them as a clean-up step.
        let cleaning = super::plan(&flow(&format!(
            "steps:\n  - id: site\n    always: true\n    leases: {{port: {{range: [1, 2]}}}}\n    steps:\n      - id: hand\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: hi}}\n        detach: {{dedupe_key: {{lease: port}}, max_live: 1, max_per_day: 3}}\n      - id: tidy\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: hi}}\n"
        )))
        .unwrap();
        let (hand, tidy) = (
            cleaning.step("hand").unwrap(),
            cleaning.step("tidy").unwrap(),
        );
        assert!(cleaning.cleanup(hand) && cleaning.cleanup(tidy));
        assert!(!cleaning.reads_stops_as_cleanup(hand));
        assert!(cleaning.reads_stops_as_cleanup(tidy));
        // A clean-up scope with `for_each` plans the same rule for every item: its detached inner
        // step reads every stop, one item deep, its key reading the scope's item.
        let fanned = super::plan(&flow(&format!(
            "steps:\n  - id: sites\n    always: true\n    for_each: {{over: {{literal: [a, b]}}, as: site, max_items: 2}}\n    steps:\n      - id: hand\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: hi}}\n        detach: {{dedupe_key: {{each: site, path: \"\"}}, max_live: 1, max_per_day: 3}}\n      - id: tidy\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: hi}}\n"
        )))
        .unwrap();
        let (hand, tidy) = (fanned.step("hand").unwrap(), fanned.step("tidy").unwrap());
        assert!(fanned.in_fan_out(hand) && fanned.depth(hand) == 1);
        assert_eq!(
            hand.detach.as_ref().map(|detach| &detach.dedupe_key),
            Some(&Binding::Each {
                item: "site".to_owned(),
                pointer: String::new()
            })
        );
        assert!(fanned.cleanup(hand) && !fanned.reads_stops_as_cleanup(hand));
        assert!(fanned.reads_stops_as_cleanup(tidy));
    }

    #[test]
    fn a_scope_plans_its_services_then_its_inner_steps_in_their_own_list() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: before\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n  - id: site\n    leases: {{port: {{range: [5181, 5190]}}, slot: {{range: [2, 2]}}}}\n    services:\n      - id: server\n        command: {{id: \"{SERVICE}\"}}\n        inputs: {{port: {{lease: port}}}}\n    steps:\n      - id: check\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: {{service: server, ready: /port}}}}\n      - id: tidy\n        needs: []\n        always: true\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: {{lease: slot}}}}\n  - id: after\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: {{from: check, output: /said}}}}\n"
        )))
        .unwrap();
        type Listed<'a> = (&'a str, PlanKind, Option<&'a str>, &'a str, Vec<String>);
        let listed: Vec<Listed<'_>> = plan
            .steps
            .iter()
            .map(|step| {
                (
                    step.name.as_str(),
                    step.kind,
                    step.scope.as_deref(),
                    step.child.as_str(),
                    step.follows.clone(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("before", PlanKind::Call, None, CHILD, vec![]),
                ("site", PlanKind::Scope, None, "", vec!["before".to_owned()]),
                ("server", PlanKind::Service, Some("site"), SERVICE, vec![]),
                ("check", PlanKind::Call, Some("site"), CHILD, vec![]),
                ("tidy", PlanKind::Call, Some("site"), CHILD, vec![]),
                (
                    "after",
                    PlanKind::Call,
                    None,
                    CHILD,
                    vec!["site".to_owned()]
                ),
            ]
        );
        assert_eq!(plan.children(), [CHILD, SERVICE]);
        let site = plan.step("site").unwrap();
        assert_eq!(
            site.leases,
            [
                LeaseRange {
                    name: "port".to_owned(),
                    low: 5181,
                    high: 5190
                },
                LeaseRange {
                    name: "slot".to_owned(),
                    low: 2,
                    high: 2
                },
            ]
        );
        assert_eq!(
            plan.step("server").unwrap().bindings,
            [("port".to_owned(), Binding::Lease("port".to_owned()))]
        );
        assert_eq!(
            plan.step("check").unwrap().bindings,
            [(
                "word".to_owned(),
                Binding::Ready {
                    service: "server".to_owned(),
                    pointer: "/port".to_owned()
                }
            )]
        );
        assert_eq!(
            plan.list(None)
                .map(|step| step.name.as_str())
                .collect::<Vec<_>>(),
            ["before", "site", "after"]
        );
        assert_eq!(
            plan.list(Some("site"))
                .map(|step| step.name.as_str())
                .collect::<Vec<_>>(),
            ["check", "tidy"]
        );
        assert_eq!(
            plan.services_of("site")
                .map(|step| step.name.as_str())
                .collect::<Vec<_>>(),
            ["server"]
        );
        for (name, cleanup) in [("server", false), ("check", false), ("tidy", true)] {
            assert_eq!(plan.cleanup(plan.step(name).unwrap()), cleanup, "{name}");
        }
        // A clean-up scope's services and inner steps run as clean-up steps do; a step outside
        // it doesn't.
        let mut cleaning = plan.clone();
        for step in &mut cleaning.steps {
            step.always |= step.name == "site";
        }
        for (name, cleanup) in [("server", true), ("check", true), ("after", false)] {
            assert_eq!(
                cleaning.cleanup(cleaning.step(name).unwrap()),
                cleanup,
                "{name}"
            );
        }
    }

    /// A `flow` step with `detach` plans as a sub-flow handed off, with its key and caps.
    #[test]
    fn a_detached_flow_step_plans_its_sub_flow_and_its_hand_off() {
        let block = format!(
            "steps:\n  - id: a\n    flow: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n    detach: {{dedupe_key: {{input: word}}, max_live: 1, max_per_day: 2}}\n"
        );
        let planned = plan(&flow(&block)).unwrap();
        let step = planned.step("a").unwrap();
        assert!(step.sub_flow);
        assert_eq!(
            step.detach,
            Some(Detach {
                dedupe_key: Binding::Input("word".to_owned()),
                max_live: 1,
                max_per_day: 2,
            })
        );
        assert!(!planned.reads_stops_as_cleanup(step));
    }

    /// A waiting step with its own `for_each` inside a fan-out scope is planned two levels out,
    /// which `decision.answer_wait` names by its `scope_item` and `item`.
    #[test]
    fn a_waiting_fan_out_inside_a_fan_out_scope_is_planned_two_levels_out() {
        let block = format!(
            "steps:\n  - id: splits\n    for_each: {{over: {{literal: [a]}}, as: split, max_items: 1}}\n    steps:\n      - id: ask\n        for_each: {{over: {{literal: [b]}}, as: case, max_items: 1}}\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: hi}}\n        person: wait\n        wait_seconds: 60\n"
        );
        let planned = plan(&flow(&block)).unwrap();
        assert_eq!(planned.depth(planned.step("ask").unwrap()), 2);
    }

    /// A scope with `for_each` plans its fan-out, and its members sit in its items: each
    /// instance's items path leads with the scope's item, an inner fan-out's item after it, and
    /// an `each` binding names the item it reads.
    #[test]
    fn a_scope_with_for_each_plans_its_fan_out_and_its_members_sit_in_its_items() {
        let plan = plan(&flow(&format!(
            "steps:\n  - id: splits\n    for_each: {{over: {{literal: [a, b]}}, as: split, max_items: 2}}\n    leases: {{port: {{range: [5181, 5190]}}}}\n    services:\n      - id: server\n        command: {{id: \"{SERVICE}\"}}\n        inputs: {{port: {{lease: port}}}}\n    steps:\n      - id: test\n        for_each: {{over: {{each: split, path: \"\"}}, as: case, max_items: 3, max_parallel: 2}}\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: {{each: case, path: /name}}}}\n      - id: sum\n        command: {{id: \"{CHILD}\"}}\n        inputs: {{word: {{each: split, path: \"\"}}}}\n  - id: after\n    command: {{id: \"{CHILD}\"}}\n    inputs: {{word: hi}}\n"
        )))
        .unwrap();
        let splits = plan.step("splits").unwrap();
        assert_eq!(
            splits.for_each,
            Some(FanOut {
                over: Binding::Literal(serde_json::json!(["a", "b"])),
                item: "split".to_owned(),
                max_items: 2,
                max_parallel: 1,
            })
        );
        let test = plan.step("test").unwrap();
        assert_eq!(
            test.for_each.as_ref().map(|fan| &fan.over),
            Some(&Binding::Each {
                item: "split".to_owned(),
                pointer: String::new()
            })
        );
        assert_eq!(
            test.bindings,
            [(
                "word".to_owned(),
                Binding::Each {
                    item: "case".to_owned(),
                    pointer: "/name".to_owned()
                }
            )]
        );
        let depths: Vec<(&str, bool, usize)> = plan
            .steps
            .iter()
            .map(|step| (step.name.as_str(), plan.in_fan_out(step), plan.depth(step)))
            .collect();
        assert_eq!(
            depths,
            [
                ("splits", false, 1),
                ("server", true, 1),
                ("test", true, 2),
                ("sum", true, 1),
                ("after", false, 0),
            ]
        );
        let sum = plan.step("sum").unwrap();
        assert_eq!(plan.at_of(test, &[1, 2]), [1]);
        assert_eq!(plan.at_of(test, &[1]), [1]);
        assert_eq!(plan.at_of(splits, &[1]), [] as [u16; 0]);
        assert_eq!(plan.at_for(sum, &[1]), [1]);
        let after = plan.step("after").unwrap();
        assert_eq!(plan.at_for(after, &[1]), [] as [u16; 0]);
    }
}
