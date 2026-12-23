//! One flow's composition check: its children, sub-flows, parameters, types, assertions,
//! people and fan-out bounds (`spec/format/composition.md`).

use std::collections::BTreeMap;

use overcoil_format::v2::{
    self, Assertion, ChildRef, Condition, ConditionForm, Detach, FlowGraph, FlowService, FlowStep,
    ForEach, Inputs, Kind, Lease, Parameter, Source, SourceForm, StepBody, ValueSchema,
};
use overcoil_format::{ByteSpan, Diagnostic, DiagnosticCode, Document, Risk, RunSetting, Severity};
use serde_json::Value;

use super::types::{Type, fits, fits_parameter};
use super::{Depth, Index, Member};

/// Guards the walk from a fan-out item to the list it comes from. Items nest one scope deep, so
/// a valid flow never comes close.
const MAX_ITEM_NESTING: u8 = 4;

/// What a flow's check tells the flows that use it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Checked {
    /// Whether the flow has a composition error.
    pub(crate) errors: bool,
    /// The flow's outputs type: an object with one required member per output, or no outputs
    /// when it declares none. Unknown when the flow has a composition error, since no step reads
    /// such a sub-flow's outputs.
    pub(crate) outputs: Outputs,
}

pub(crate) struct Outcome {
    /// Sorted by span start, span end and code.
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) checked: Checked,
}

/// Checks a flow against the index. Sub-flows a step names are read from `checked`, which holds
/// every resolved flow shallow enough to be a child.
pub(crate) fn run(
    index: &Index,
    checked: &BTreeMap<String, Checked>,
    flow: &v2::Command,
) -> Outcome {
    let v2::Run::Flow(block) = &flow.run else {
        return Outcome {
            diagnostics: Vec::new(),
            checked: Checked {
                errors: false,
                outputs: Outputs::Unknown,
            },
        };
    };
    let mut checker = Checker::new(index, checked, flow, &block.graph);
    checker.children();
    checker.parameters();
    checker.types();
    let outputs = checker.outputs_type();
    let mut diagnostics = checker.diagnostics;
    diagnostics.sort_by(|a, b| {
        (a.span.start, a.span.end, a.code.as_str()).cmp(&(
            b.span.start,
            b.span.end,
            b.code.as_str(),
        ))
    });
    let errors = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    Outcome {
        diagnostics,
        checked: Checked {
            errors,
            outputs: if errors { Outputs::Unknown } else { outputs },
        },
    }
}

/// The value schema composition types each source with that a flow's steps and services bind or
/// fan out over, by the source's field (`spec/format/composition.md`, type checks): a declared
/// type as itself, and known values as the schema of their one type that lists them. A source
/// whose type isn't known, or whose known values share no one type, has none.
pub(crate) fn source_schemas(
    index: &Index,
    checked: &BTreeMap<String, Checked>,
    flow: &v2::Command,
) -> BTreeMap<String, Option<ValueSchema>> {
    let v2::Run::Flow(block) = &flow.run else {
        return BTreeMap::new();
    };
    let mut checker = Checker::new(index, checked, flow, &block.graph);
    checker.children();
    let mut found = BTreeMap::new();
    let mut add = |source: &Source| {
        let schema = match checker.source_type(source, 0) {
            Read::Known(Type::Schema(schema)) => Some(schema),
            Read::Known(Type::Values(values)) => listing(&values),
            Read::Unknown | Read::Unresolved => None,
        };
        found.insert(source.field.clone(), schema);
    };
    for step in block.graph.all_steps() {
        for binding in step.inputs.iter().flat_map(|inputs| &inputs.bindings) {
            add(&binding.source);
        }
        if let Some(for_each) = &step.for_each {
            add(&for_each.over);
        }
    }
    for service in block.graph.services() {
        for binding in service.inputs.iter().flat_map(|inputs| &inputs.bindings) {
            add(&binding.source);
        }
    }
    found
}

/// The schema of one type that lists every value: strings, integers or booleans, each in order
/// and once; none for values of another type or of several.
fn listing(values: &[Value]) -> Option<ValueSchema> {
    if values.is_empty() {
        return None;
    }
    let mut unique: Vec<&Value> = Vec::new();
    for value in values {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    if let Some(strings) = unique
        .iter()
        .map(|value| value.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    {
        return Some(ValueSchema::String {
            values: Some(strings),
            min_length: None,
            max_length: None,
            pattern: None,
        });
    }
    if let Some(integers) = unique
        .iter()
        .map(|value| value.as_i64())
        .collect::<Option<Vec<_>>>()
    {
        return Some(ValueSchema::Integer {
            values: Some(integers),
            minimum: None,
            maximum: None,
        });
    }
    unique
        .iter()
        .all(|value| value.is_boolean())
        .then_some(ValueSchema::Boolean {})
}

/// What composition reads from a child's file: its kind, `risk`, `params`, `outputs` and
/// `ready`. A version 1 command is a work command with no outputs.
#[derive(Debug, Clone)]
struct Child<'a> {
    id: &'a str,
    kind: Kind,
    risk: Risk,
    /// The file's run setting in force: its `run`, or the default its `risk` gives.
    run: RunSetting,
    name: &'a str,
    params: Vec<Parameter>,
    outputs: Option<&'a ValueSchema>,
    ready: Option<&'a ValueSchema>,
}

impl<'a> Child<'a> {
    fn of(member: &'a Member) -> Self {
        match &member.document {
            Document::V1(command) => Self {
                id: &command.frontmatter.id,
                kind: Kind::Work,
                risk: command.frontmatter.risk,
                run: command.frontmatter.run_setting(),
                name: &command.frontmatter.name,
                params: member.params(),
                outputs: None,
                ready: None,
            },
            Document::V2(command) => Self {
                id: &command.frontmatter.id,
                kind: command.kind,
                risk: command.frontmatter.risk,
                run: command.frontmatter.run_setting(),
                name: &command.frontmatter.name,
                params: member.params(),
                outputs: command.frontmatter.outputs.as_ref(),
                ready: command.frontmatter.ready.as_ref(),
            },
        }
    }

    /// Whether every run of the child asks for a confirmation because its author marked it
    /// `confirm` or `high` and left it to ask: such a child with `run: automatic` runs as
    /// any automatic child does (`spec/format/composition.md`, people).
    fn asks_for_its_risk(&self) -> bool {
        self.risk != Risk::Low && self.run == RunSetting::TouchId
    }

    /// The child's `risk` as a message names it: `high` for either word the file may write it
    /// with, and `confirm`, which asks on every run, as the file does.
    fn risk_word(&self) -> &'static str {
        match self.risk {
            Risk::Destructive => "high",
            other => other.as_str(),
        }
    }

    fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.params
            .iter()
            .find(|parameter| parameter.name() == name)
    }
}

/// How far a step or service is checked once its child is resolved.
#[derive(Debug, Clone)]
enum Status<'a> {
    /// Unresolved, of the wrong kind, leading back or too deep: no further check.
    Blocked,
    /// A sub-flow with composition errors of its own: its parameters are checked, but no type.
    Untyped(Child<'a>),
    Typed(Child<'a>),
}

/// What a source reads.
enum Read {
    Known(Type),
    /// Its type depends on a step or list that isn't type-checked, which already blocks the flow.
    Unknown,
    /// A pointer resolves nowhere.
    Unresolved,
}

/// A step's or a flow's outputs, as a binding or an assertion reads them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outputs {
    Unknown,
    /// The command declares no outputs, so no pointer resolves in them.
    None,
    Schema(ValueSchema),
}

struct Checker<'a> {
    index: &'a Index,
    checked: &'a BTreeMap<String, Checked>,
    flow: &'a v2::Command,
    graph: &'a FlowGraph,
    /// Every step by name, with the scope around it.
    steps: BTreeMap<&'a str, (&'a FlowStep, Option<&'a FlowStep>)>,
    /// Every fan-out item by name, with the step or scope that fans out.
    items: BTreeMap<&'a str, &'a FlowStep>,
    leases: BTreeMap<&'a str, &'a Lease>,
    /// Every call step and service by name.
    statuses: BTreeMap<&'a str, Status<'a>>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Checker<'a> {
    fn new(
        index: &'a Index,
        checked: &'a BTreeMap<String, Checked>,
        flow: &'a v2::Command,
        graph: &'a FlowGraph,
    ) -> Self {
        let mut steps = BTreeMap::new();
        let mut items = BTreeMap::new();
        let mut leases = BTreeMap::new();
        for step in &graph.steps {
            steps.insert(step.id.name.as_str(), (step, None));
            if let Some(for_each) = &step.for_each {
                items.insert(for_each.item.name.as_str(), step);
            }
            if let StepBody::Scope(scope) = &step.body {
                for lease in &scope.leases {
                    leases.insert(lease.name.name.as_str(), lease);
                }
                for inner in &scope.steps {
                    steps.insert(inner.id.name.as_str(), (inner, Some(step)));
                    if let Some(for_each) = &inner.for_each {
                        items.insert(for_each.item.name.as_str(), inner);
                    }
                }
            }
        }
        Self {
            index,
            checked,
            flow,
            graph,
            steps,
            items,
            leases,
            statuses: BTreeMap::new(),
            diagnostics: Vec::new(),
        }
    }

    fn report(
        &mut self,
        code: DiagnosticCode,
        span: ByteSpan,
        field: String,
        message: impl Into<String>,
    ) {
        let severity = match code {
            DiagnosticCode::ChildNameMismatch | DiagnosticCode::FanOutTooLarge => Severity::Warning,
            _ => Severity::Error,
        };
        self.diagnostics.push(Diagnostic {
            code,
            severity,
            span,
            field: Some(field),
            message: Some(message.into()),
        });
    }

    /// Whether a chain of `flow` steps leads from a resolved flow back to this one.
    fn leads_back(&self, id: &str) -> bool {
        let own = self.flow.frontmatter.id.as_str();
        id == own || self.index.reaches(id, own)
    }

    // Children and sub-flows.

    fn children(&mut self) {
        let graph = self.graph;
        let on_cycle = graph.all_steps().into_iter().any(|step| match &step.body {
            StepBody::Flow(child) => {
                self.index
                    .resolve(&child.id)
                    .and_then(Member::flow)
                    .is_some()
                    && self.leads_back(&child.id)
            }
            _ => false,
        });
        // Only the first step whose child leads back, or is too deep, is reported.
        let mut chain_reported = false;
        for step in graph.all_steps() {
            match &step.body {
                StepBody::Scope(scope) => {
                    for service in &scope.services {
                        let status = self.service(service);
                        self.statuses.insert(service.id.name.as_str(), status);
                    }
                }
                StepBody::Command(child) => {
                    let status = self.call(step, child, Kind::Work, on_cycle, &mut chain_reported);
                    self.statuses.insert(step.id.name.as_str(), status);
                }
                StepBody::Flow(child) => {
                    let status = self.call(step, child, Kind::Flow, on_cycle, &mut chain_reported);
                    self.statuses.insert(step.id.name.as_str(), status);
                }
            }
        }
    }

    /// Resolves a child and checks its kind, reporting what doesn't resolve or suit.
    fn resolve(&mut self, reference: &ChildRef, kind: Kind) -> Option<Child<'a>> {
        let index = self.index;
        let Some(member) = index.resolve(&reference.id) else {
            self.report(
                DiagnosticCode::ChildUnresolved,
                reference.id_span,
                format!("{}/id", reference.field),
                if index.claimants(&reference.id) == 0 {
                    format!(
                        "No valid command file claims {}. Write that command, or name one that exists.",
                        reference.id
                    )
                } else {
                    format!(
                        "Several valid command files claim {}, so it names none of them. Name a command exactly one valid file claims.",
                        reference.id
                    )
                },
            );
            return None;
        };
        let child = Child::of(member);
        if child.kind != kind {
            self.report(
                DiagnosticCode::ChildConflict,
                reference.span,
                reference.field.clone(),
                format!(
                    "This names a {}, but it takes a {}.",
                    kind_noun(child.kind),
                    kind_noun(kind)
                ),
            );
            return None;
        }
        if let Some(hint) = &reference.name
            && hint.name != child.name
        {
            self.report(
                DiagnosticCode::ChildNameMismatch,
                hint.span,
                hint.field.clone(),
                format!(
                    "The command with this ID is named {}; the hint is never its name.",
                    child.name
                ),
            );
        }
        Some(child)
    }

    fn call(
        &mut self,
        step: &FlowStep,
        reference: &ChildRef,
        kind: Kind,
        on_cycle: bool,
        chain_reported: &mut bool,
    ) -> Status<'a> {
        let Some(child) = self.resolve(reference, kind) else {
            return Status::Blocked;
        };
        if let Some(retry) = &step.retry
            && child.risk != Risk::Low
        {
            self.report(
                DiagnosticCode::ChildConflict,
                retry.key_span,
                format!("{}/retry", step.field),
                format!(
                    "Only a low-risk child is retried, and this one\u{2019}s risk is {}.",
                    child.risk_word()
                ),
            );
        }
        if kind == Kind::Flow {
            if self.leads_back(child.id) {
                if !*chain_reported {
                    *chain_reported = true;
                    self.report(
                        DiagnosticCode::FlowCycle,
                        reference.id_span,
                        format!("{}/id", reference.field),
                        "This sub-flow leads back to the flow through its own flow steps.",
                    );
                }
                return Status::Blocked;
            }
            let depth = self.index.depth(child.id).unwrap_or(Depth::Unbounded);
            if depth.too_deep_for_a_child() {
                if !on_cycle && !*chain_reported {
                    *chain_reported = true;
                    self.report(
                        DiagnosticCode::FlowDepthExceeded,
                        reference.id_span,
                        format!("{}/id", reference.field),
                        format!(
                            "Sub-flows nest at most {} deep, and this one makes the flow deeper.",
                            super::MAX_FLOW_DEPTH
                        ),
                    );
                }
                return Status::Blocked;
            }
        }
        if child.asks_for_its_risk() && step.person.is_none() {
            self.report(
                DiagnosticCode::PersonStepRequired,
                reference.span,
                reference.field.clone(),
                format!(
                    "The child\u{2019}s risk is {} and it asks for Touch ID on every run; say with `person` what happens when nobody is there.",
                    child.risk_word()
                ),
            );
        }
        if kind == Kind::Flow
            && self
                .checked
                .get(child.id)
                .is_none_or(|checked| checked.errors)
        {
            self.report(
                DiagnosticCode::ChildConflict,
                reference.span,
                reference.field.clone(),
                "This sub-flow has composition errors of its own.",
            );
            return Status::Untyped(child);
        }
        Status::Typed(child)
    }

    fn service(&mut self, service: &FlowService) -> Status<'a> {
        let Some(child) = self.resolve(&service.command, Kind::Service) else {
            return Status::Blocked;
        };
        if child.asks_for_its_risk() {
            self.report(
                DiagnosticCode::ChildConflict,
                service.command.span,
                service.command.field.clone(),
                format!(
                    "A service runs with nobody in front of it, so a service whose risk is {} says `run: automatic`.",
                    child.risk_word()
                ),
            );
        }
        Status::Typed(child)
    }

    // Parameters.

    fn parameters(&mut self) {
        let graph = self.graph;
        for step in graph.all_steps() {
            match &step.body {
                StepBody::Command(reference) | StepBody::Flow(reference) => {
                    self.bind(&step.id.name, step.inputs.as_ref(), reference);
                }
                StepBody::Scope(scope) => {
                    for service in &scope.services {
                        self.bind(&service.id.name, service.inputs.as_ref(), &service.command);
                    }
                }
            }
        }
    }

    fn bind(&mut self, name: &str, inputs: Option<&Inputs>, reference: &ChildRef) {
        let (child, typed) = match self.statuses.get(name).cloned() {
            Some(Status::Typed(child)) => (child, true),
            Some(Status::Untyped(child)) => (child, false),
            _ => return,
        };
        for binding in inputs.iter().flat_map(|inputs| &inputs.bindings) {
            match child.parameter(&binding.parameter.name) {
                None => self.report(
                    DiagnosticCode::BindingUnknown,
                    binding.parameter.span,
                    binding.parameter.field.clone(),
                    "The child declares no parameter of this name.",
                ),
                Some(parameter) if typed => self.binding(&binding.source, parameter),
                Some(_) => {}
            }
        }
        for parameter in &child.params {
            let bound = inputs.is_some_and(|inputs| {
                inputs
                    .bindings
                    .iter()
                    .any(|binding| binding.parameter.name == parameter.name())
            });
            if bound || has_default(parameter) {
                continue;
            }
            let (span, field) = match inputs {
                Some(inputs) => (inputs.key_span, inputs.field.clone()),
                None => (reference.span, reference.field.clone()),
            };
            self.report(
                DiagnosticCode::BindingMissing,
                span,
                field,
                format!(
                    "The child\u{2019}s parameter {} has no default, so the step binds it.",
                    parameter.name()
                ),
            );
        }
    }

    fn binding(&mut self, source: &Source, parameter: &Parameter) {
        if is_sensitive(parameter) != self.sensitive_input(source) {
            let message = if is_sensitive(parameter) {
                "A sensitive parameter is bound only with a sensitive flow parameter."
            } else {
                "A sensitive flow parameter is bound only to a sensitive parameter."
            };
            self.mismatch(source, message);
            return;
        }
        if let SourceForm::Deliverable { .. } = source.form {
            if !matches!(parameter, Parameter::Text { .. } | Parameter::Path { .. }) {
                self.mismatch(source, "A deliverable binds only a text or path parameter.");
            }
            return;
        }
        match self.source_type(source, 0) {
            Read::Known(found) if !fits_parameter(&found, parameter) => self.mismatch(
                source,
                format!(
                    "This value doesn\u{2019}t fit the {} parameter it binds.",
                    parameter.parameter_type()
                ),
            ),
            Read::Unresolved => self.unresolved(source),
            Read::Known(_) | Read::Unknown => {}
        }
    }

    fn mismatch(&mut self, source: &Source, message: impl Into<String>) {
        self.report(
            DiagnosticCode::BindingTypeMismatch,
            source.span,
            source.field.clone(),
            message,
        );
    }

    fn unresolved(&mut self, source: &Source) {
        self.mismatch(
            source,
            "The pointer resolves nowhere in what this reads, so no value could be there.",
        );
    }

    // Types: lists, keys, conditions, polls and the flow's outputs.

    fn types(&mut self) {
        let graph = self.graph;
        for step in graph.all_steps() {
            let typed = match &step.body {
                StepBody::Scope(_) => true,
                _ => matches!(
                    self.statuses.get(step.id.name.as_str()),
                    Some(Status::Typed(_))
                ),
            };
            if !typed {
                continue;
            }
            if let Some(for_each) = &step.for_each {
                self.over(step, for_each);
            }
            if let Some(detach) = &step.detach {
                self.dedupe_key(detach);
            }
            if let Some(condition) = &step.when {
                self.condition(condition);
            }
            if let Some(poll) = &step.poll {
                let outputs = self.outputs(&step.id.name);
                self.assertion(outputs, &poll.until);
            }
        }
        for output in &graph.outputs {
            if let Read::Unresolved = self.source_type(&output.source, 0) {
                self.unresolved(&output.source);
            }
        }
    }

    fn over(&mut self, step: &FlowStep, for_each: &ForEach) {
        if self.sensitive_input(&for_each.over) {
            self.mismatch(
                &for_each.over,
                "A sensitive flow parameter is bound only to a sensitive parameter.",
            );
            return;
        }
        match self.source_type(&for_each.over, 0) {
            Read::Unresolved => self.unresolved(&for_each.over),
            Read::Unknown => {}
            Read::Known(found) => match found.max_items() {
                None => self.mismatch(&for_each.over, "A fan-out goes over a list."),
                Some(longest) if longest > u64::from(for_each.max_items) => self.report(
                    DiagnosticCode::FanOutTooLarge,
                    for_each.max_items_span,
                    format!("{}/for_each/max_items", step.field),
                    format!(
                        "The list may hold {longest} items, above max_items {}; a longer list fails the step.",
                        for_each.max_items
                    ),
                ),
                Some(_) => {}
            },
        }
    }

    fn dedupe_key(&mut self, detach: &Detach) {
        let source = &detach.dedupe_key;
        if self.sensitive_input(source) {
            self.mismatch(
                source,
                "A sensitive flow parameter is bound only to a sensitive parameter.",
            );
            return;
        }
        match self.source_type(source, 0) {
            Read::Unresolved => self.unresolved(source),
            Read::Known(found) if !found.is_key() => {
                self.mismatch(source, "A dedupe_key is a string or an integer.");
            }
            Read::Known(_) | Read::Unknown => {}
        }
    }

    fn condition(&mut self, condition: &Condition) {
        match &condition.form {
            ConditionForm::Assert { step, assertion } => {
                let outputs = self.outputs(&step.name);
                self.assertion(outputs, assertion);
            }
            ConditionForm::Input { input, assertion } => {
                let Some(parameter) = self.flow_parameter(&input.name) else {
                    return;
                };
                if is_sensitive(parameter) {
                    self.report(
                        DiagnosticCode::AssertionTypeMismatch,
                        assertion.span,
                        assertion.field.clone(),
                        "A condition never reads a sensitive flow parameter.",
                    );
                    return;
                }
                self.assertion(Outputs::Schema(parameter.value_schema()), assertion);
            }
            ConditionForm::All(conditions) | ConditionForm::Any(conditions) => {
                for condition in conditions {
                    self.condition(condition);
                }
            }
            ConditionForm::Not(condition) => self.condition(condition),
            ConditionForm::Process { .. } | ConditionForm::Task { .. } => {}
        }
    }

    fn assertion(&mut self, outputs: Outputs, assertion: &Assertion) {
        let target = match &outputs {
            Outputs::Unknown => return,
            Outputs::None => None,
            Outputs::Schema(schema) => schema.resolve(&assertion.path),
        };
        let Some(target) = target else {
            self.report(
                DiagnosticCode::AssertionTypeMismatch,
                assertion.span,
                assertion.field.clone(),
                "The path resolves nowhere in the value the assertion reads.",
            );
            return;
        };
        if !suits(target, assertion) {
            self.report(
                DiagnosticCode::AssertionTypeMismatch,
                assertion.span,
                assertion.field.clone(),
                format!(
                    "The check {} doesn\u{2019}t suit what the path points at.",
                    assertion.check
                ),
            );
        }
    }

    /// The flow's outputs type: none when it declares no outputs, and unknown unless every
    /// output's type is known.
    fn outputs_type(&self) -> Outputs {
        if self.graph.outputs.is_empty() {
            return Outputs::None;
        }
        let mut properties = BTreeMap::new();
        let mut required = Vec::new();
        for output in &self.graph.outputs {
            let Read::Known(Type::Schema(schema)) = self.source_type(&output.source, 0) else {
                return Outputs::Unknown;
            };
            properties.insert(output.name.name.clone(), schema);
            required.push(output.name.name.clone());
        }
        Outputs::Schema(ValueSchema::Object {
            properties: Some(properties),
            required: Some(required),
        })
    }

    // What sources read.

    fn flow_parameter(&self, name: &str) -> Option<&'a Parameter> {
        self.flow
            .frontmatter
            .params
            .iter()
            .flatten()
            .find(|parameter| parameter.name() == name)
    }

    fn sensitive_input(&self, source: &Source) -> bool {
        match &source.form {
            SourceForm::Input(name) => self.flow_parameter(&name.name).is_some_and(is_sensitive),
            _ => false,
        }
    }

    fn outputs(&self, step: &str) -> Outputs {
        match self.statuses.get(step) {
            Some(Status::Typed(child)) => match child.kind {
                Kind::Work => child
                    .outputs
                    .map_or(Outputs::None, |schema| Outputs::Schema(schema.clone())),
                Kind::Flow => self
                    .checked
                    .get(child.id)
                    .map_or(Outputs::Unknown, |checked| checked.outputs.clone()),
                Kind::Service => Outputs::Unknown,
            },
            _ => Outputs::Unknown,
        }
    }

    fn read_outputs(&self, step: &str, pointer: &str) -> Read {
        match self.outputs(step) {
            Outputs::Unknown => Read::Unknown,
            Outputs::None => Read::Unresolved,
            Outputs::Schema(schema) => schema.resolve(pointer).map_or(Read::Unresolved, |found| {
                Read::Known(Type::Schema(found.clone()))
            }),
        }
    }

    /// The `max_items` of the fan-out a step's outputs come from: its own, or its scope's.
    fn fan_out_bound(&self, step: &str) -> Option<u32> {
        let (step, scope) = self.steps.get(step)?;
        step.for_each
            .as_ref()
            .or_else(|| scope.and_then(|scope| scope.for_each.as_ref()))
            .map(|for_each| for_each.max_items)
    }

    /// The type of a fan-out item: the elements of its list's type.
    fn item_type(&self, item: &str, nesting: u8) -> Option<Type> {
        let owner = self.items.get(item)?;
        let for_each = owner.for_each.as_ref()?;
        match self.source_type(&for_each.over, nesting.saturating_add(1)) {
            Read::Known(found) => found.items(),
            Read::Unknown | Read::Unresolved => None,
        }
    }

    fn source_type(&self, source: &Source, nesting: u8) -> Read {
        if nesting > MAX_ITEM_NESTING {
            return Read::Unknown;
        }
        let known = |found: Option<Type>| found.map_or(Read::Unresolved, Read::Known);
        match &source.form {
            SourceForm::Literal(value) => Read::Known(Type::Values(vec![value.clone()])),
            SourceForm::Input(name) => self
                .flow_parameter(&name.name)
                .map_or(Read::Unknown, |parameter| {
                    Read::Known(Type::Schema(parameter.value_schema()))
                }),
            SourceForm::Output { from, pointer } => self.read_outputs(&from.name, pointer),
            SourceForm::Collect { from, pointer } => match self.read_outputs(&from.name, pointer) {
                Read::Known(Type::Schema(items)) => match self.fan_out_bound(&from.name) {
                    Some(max_items) => Read::Known(Type::Schema(ValueSchema::Array {
                        items: Box::new(items),
                        min_items: None,
                        max_items: u64::from(max_items),
                    })),
                    None => Read::Unknown,
                },
                Read::Known(Type::Values(_)) | Read::Unknown => Read::Unknown,
                Read::Unresolved => Read::Unresolved,
            },
            SourceForm::Deliverable { .. } => Read::Known(Type::Schema(ValueSchema::String {
                values: None,
                min_length: None,
                max_length: None,
                pattern: None,
            })),
            SourceForm::Each { item, pointer } => match self.item_type(&item.name, nesting) {
                Some(found) => known(found.resolve(pointer)),
                None => Read::Unknown,
            },
            SourceForm::Ready { service, pointer } => {
                match self.statuses.get(service.name.as_str()) {
                    Some(Status::Typed(child)) => known(
                        child
                            .ready
                            .and_then(|ready| ready.resolve(pointer))
                            .map(|found| Type::Schema(found.clone())),
                    ),
                    _ => Read::Unknown,
                }
            }
            SourceForm::Lease(name) => {
                self.leases
                    .get(name.name.as_str())
                    .map_or(Read::Unknown, |lease| {
                        Read::Known(Type::Schema(ValueSchema::Integer {
                            values: None,
                            minimum: Some(i64::from(lease.low)),
                            maximum: Some(i64::from(lease.high)),
                        }))
                    })
            }
        }
    }
}

/// Whether an assertion's check suits the schema its path resolves to
/// (`spec/format/composition.md`, assertions).
fn suits(target: &ValueSchema, assertion: &Assertion) -> bool {
    match assertion.check.as_str() {
        "exists" => true,
        "equals" | "not_equals" => assertion
            .value
            .as_ref()
            .is_some_and(|value| fits(&Type::Values(vec![value.clone()]), target)),
        "contains" => match (target, &assertion.value) {
            (ValueSchema::String { .. }, Some(Value::String(_))) => true,
            (ValueSchema::Array { items, .. }, Some(value)) => items.accepts(value),
            _ => false,
        },
        "count" => matches!(
            target,
            ValueSchema::String { .. } | ValueSchema::Array { .. } | ValueSchema::Object { .. }
        ),
        "matches" => matches!(target, ValueSchema::String { .. }),
        _ => false,
    }
}

fn kind_noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Work => "work command",
        Kind::Service => "service",
        Kind::Flow => "flow",
    }
}

fn is_sensitive(parameter: &Parameter) -> bool {
    match parameter {
        Parameter::Text { sensitive, .. }
        | Parameter::Enum { sensitive, .. }
        | Parameter::Integer { sensitive, .. }
        | Parameter::Boolean { sensitive, .. }
        | Parameter::Path { sensitive, .. }
        | Parameter::Json { sensitive, .. } => sensitive.unwrap_or(false),
    }
}

fn has_default(parameter: &Parameter) -> bool {
    match parameter {
        Parameter::Text { default, .. }
        | Parameter::Enum { default, .. }
        | Parameter::Path { default, .. } => default.is_some(),
        Parameter::Integer { default, .. } => default.is_some(),
        Parameter::Boolean { default, .. } => default.is_some(),
        Parameter::Json { default, .. } => default.is_some(),
    }
}

/// A version 1 declaration in version 2's shape, which declares every version 1 type the same
/// way.
pub(crate) fn from_version_1(parameter: &overcoil_format::Parameter) -> Parameter {
    use overcoil_format::Parameter as V1;
    match parameter.clone() {
        V1::Text {
            name,
            description,
            sensitive,
            default,
            min_length,
            max_length,
            pattern,
            multiline,
        } => Parameter::Text {
            name,
            description,
            sensitive,
            default,
            min_length,
            max_length,
            pattern,
            multiline,
        },
        V1::Enum {
            name,
            description,
            sensitive,
            default,
            values,
        } => Parameter::Enum {
            name,
            description,
            sensitive,
            default,
            values,
        },
        V1::Integer {
            name,
            description,
            sensitive,
            default,
            min,
            max,
        } => Parameter::Integer {
            name,
            description,
            sensitive,
            default,
            min,
            max,
        },
        V1::Boolean {
            name,
            description,
            sensitive,
            default,
        } => Parameter::Boolean {
            name,
            description,
            sensitive,
            default,
        },
        V1::Path {
            name,
            description,
            sensitive,
            default,
            must_exist,
            kind,
        } => Parameter::Path {
            name,
            description,
            sensitive,
            default,
            must_exist,
            kind,
            within: None,
        },
    }
}
