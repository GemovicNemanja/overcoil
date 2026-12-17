//! Checking a flow block on its own: `spec/format/flow.schema.json` and the rules of
//! `spec/format/flows.md` (members that go together, names, references and the step limit),
//! then building the [`FlowGraph`] of a block with no error.
//!
//! Like the frontmatter, the block is validated by hand so every failure maps to the contract's
//! code and span. The schema pass also records what the reference rules read: each step's list,
//! scope, item, leases and services, and every name a binding, condition or `needs` refers to.
//! A reference is recorded only when its own value and its mapping's form passed, so one
//! mistake is reported once.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value as JsonValue;

use crate::diagnostic::{ByteSpan, Diagnostic, DiagnosticCode, Severity};
use crate::flow::{
    Assertion, Binding, ChildRef, Condition, ConditionForm, Detach, FlowGraph, FlowName,
    FlowOutput, FlowScope, FlowService, FlowStep, ForEach, Inputs, Lease, MAX_OFFER_SECONDS,
    OnFailure, Person, Poll, Retry, Source, SourceForm, StepBody,
};
use crate::pattern;
use crate::validate::{
    RESERVED_PARAMETER_NAMES_2, StringRule, Validator, Version, has_unknown, is_parameter_name,
    is_slug, is_uuid, pointer,
};
use crate::yaml::{Entry, MAX_INTEGER, Node, Value};

/// The most steps and services one block holds, inner steps included.
pub(crate) const MAX_STEPS_AND_SERVICES: usize = 64;

/// The field of every diagnostic about the block's whole value.
const RUN: &str = "/run";

const BLOCK_MEMBERS: &[&str] = &["steps", "outputs", "result", "keep"];
const STEP_MEMBERS: &[&str] = &[
    "id",
    "command",
    "flow",
    "inputs",
    "needs",
    "when",
    "on_failure",
    "always",
    "for_each",
    "poll",
    "retry",
    "person",
    "wait_seconds",
    "offer_seconds",
    "detach",
];
const SCOPE_MEMBERS: &[&str] = &["steps", "services", "leases"];
const SERVICE_MEMBERS: &[&str] = &["id", "command", "inputs"];
const CHILD_MEMBERS: &[&str] = &["id", "name"];
const SOURCE_MEMBERS: &[&str] = &[
    "literal",
    "input",
    "from",
    "output",
    "collect",
    "deliverable",
    "each",
    "path",
    "service",
    "ready",
    "lease",
];
const CONDITION_MEMBERS: &[&str] = &[
    "all", "any", "not", "step", "input", "process", "task", "assert",
];
const FOR_EACH_MEMBERS: &[&str] = &["over", "as", "max_items", "max_parallel"];
const POLL_MEMBERS: &[&str] = &["every_seconds", "max_seconds", "until"];
const RETRY_MEMBERS: &[&str] = &["attempts", "states", "delay_seconds"];
const DETACH_MEMBERS: &[&str] = &["dedupe_key", "max_live", "max_per_day"];
const ON_FAILURE: &[&str] = &["stop", "continue"];
const PERSON: &[&str] = &["wait", "offer", "skip"];
const RETRY_STATES: &[&str] = &["failed", "timed_out"];
/// The `protocol` area's `run_state` (`spec/protocol/operations.schema.json`).
pub(crate) const RUN_STATES: &[&str] = &[
    "requested",
    "awaiting_confirmation",
    "queued",
    "starting",
    "running",
    "succeeded",
    "failed",
    "cancelled",
    "timed_out",
    "interrupted_unknown",
    "rejected",
];
/// The `results` area's result `status` (`spec/results/result.schema.json`).
pub(crate) const TASK_STATUSES: &[&str] = &["complete", "incomplete", "failed"];
/// The saved-example assertion checks (`spec/results/example.schema.json`).
pub(crate) const CHECKS: &[&str] = &[
    "exists",
    "equals",
    "not_equals",
    "contains",
    "count",
    "matches",
];

/// The forms a source takes, by the members each has.
const FORMS: &[(Form, &[&str])] = &[
    (Form::Literal, &["literal"]),
    (Form::Input, &["input"]),
    (Form::Output, &["from", "output"]),
    (Form::Collect, &["from", "collect"]),
    (Form::Deliverable, &["from", "deliverable"]),
    (Form::Each, &["each", "path"]),
    (Form::Ready, &["service", "ready"]),
    (Form::Lease, &["lease"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Literal,
    Input,
    Output,
    Collect,
    Deliverable,
    Each,
    Ready,
    Lease,
}

/// Where a source is written, which decides the forms it may take (`spec/format/flows.md`,
/// bindings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Inputs,
    Over,
    DedupeKey,
    Output,
}

impl Place {
    fn accepts(self, form: Form) -> bool {
        match self {
            Self::Inputs => true,
            Self::Over => !matches!(form, Form::Deliverable | Form::Lease),
            Self::DedupeKey => form != Form::Deliverable,
            Self::Output => matches!(form, Form::Output | Form::Collect),
        }
    }
}

// ----- what the reference rules read ------------------------------------------------------------

/// How a reference reads the name it gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    Input,
    Output,
    Collect,
    Deliverable,
    Each,
    Service,
    Lease,
    /// A condition's `step`.
    Condition,
}

#[derive(Debug, Clone)]
struct Reference<'n> {
    reads: Reads,
    name: &'n str,
    span: ByteSpan,
    field: String,
}

#[derive(Debug, Default)]
struct StepInfo<'n> {
    /// The step's name, when it is a string.
    name: Option<&'n str>,
    /// The `id` value's span and field, when it is a string.
    id: Option<(ByteSpan, String)>,
    /// The scope holding an inner step.
    parent: Option<usize>,
    /// The position in its list.
    position: usize,
    inner: Vec<usize>,
    services: Vec<&'n str>,
    leases: Vec<&'n str>,
    /// The fan-out item's name, when `as` is a string.
    item: Option<&'n str>,
    scope: bool,
    fans_out: bool,
    detached: bool,
    clean_up: bool,
    /// Whether `needs` couldn't be read or names a step this one can't follow, so what it
    /// follows, and so what it can read, is unknown.
    unresolved_needs: bool,
    needs: Option<Vec<Reference<'n>>>,
    /// What `inputs`, `when` and `detach.dedupe_key` read.
    reads: Vec<Reference<'n>>,
    /// What `for_each.over` reads, which can't see the step's own item.
    over_reads: Vec<Reference<'n>>,
}

#[derive(Debug)]
struct ServiceInfo<'n> {
    scope: usize,
    reads: Vec<Reference<'n>>,
}

/// A name that must be unique across the block.
struct Declared<'n> {
    name: &'n str,
    span: ByteSpan,
    field: String,
}

/// A reference diagnostic before it is reported: its code, span, field and message.
type Found = (DiagnosticCode, ByteSpan, String, String);

/// Who reads a reference, which decides what it can see.
#[derive(Debug, Clone, Copy)]
enum Reader {
    /// A step's `inputs`, `when` or `dedupe_key`, or its `over` when `own_item` is false.
    Step { step: usize, own_item: bool },
    /// A service's `inputs`, which read as its scope would.
    Service { scope: usize },
    /// The block's `outputs`, `result` and `keep`.
    Block,
}

struct Checker<'n> {
    validator: Validator,
    steps: Vec<StepInfo<'n>>,
    top: Vec<usize>,
    services: Vec<ServiceInfo<'n>>,
    declared: Vec<Declared<'n>>,
    /// Every step and service mapping, for the block's limit.
    mappings: Vec<ByteSpan>,
    outputs: Vec<Reference<'n>>,
    result: Vec<Reference<'n>>,
    keep: Vec<Reference<'n>>,
    /// Whether a `steps` or `services` list or a `leases` mapping that declares names couldn't
    /// be read, because it has the wrong type or count, so the names it holds are unknown and no
    /// reference is checked (`spec/format/diagnostics.md`, flow names).
    names_unread: bool,
}

/// Checks a flow block's resolved value. `parameters` names the flow's declared parameters, or is
/// `None` when `params` isn't a list and `input` references can't be checked.
pub(crate) fn check(root: &Node, parameters: Option<&HashSet<String>>) -> Vec<Diagnostic> {
    let mut checker = Checker {
        validator: Validator::new(root.span, Version::Two),
        steps: Vec::new(),
        top: Vec::new(),
        services: Vec::new(),
        declared: Vec::new(),
        mappings: Vec::new(),
        outputs: Vec::new(),
        result: Vec::new(),
        keep: Vec::new(),
        names_unread: false,
    };
    if checker.block(root) {
        checker.duplicates();
        checker.limit();
        if !checker.names_unread {
            checker.references(parameters);
        }
    }
    checker.validator.diagnostics
}

fn step_id_rule() -> StringRule {
    StringRule {
        pattern: Some((
            is_step_id,
            "A name in a flow block is lowercase letters, digits and underscores, starting with a letter, at most 32 long.",
        )),
        ..StringRule::any()
    }
}

/// `^[a-z][a-z0-9_]{0,31}$`.
fn is_step_id(text: &str) -> bool {
    let mut bytes = text.bytes();
    text.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// An RFC 6901 JSON Pointer: `^(/([^~]|~[01])*)*$`.
fn is_pointer(text: &str) -> bool {
    (text.is_empty() || text.starts_with('/')) && {
        let bytes = text.as_bytes();
        bytes
            .iter()
            .enumerate()
            .all(|(index, &b)| b != b'~' || matches!(bytes.get(index + 1), Some(b'0' | b'1')))
    }
}

fn pointer_rule() -> StringRule {
    StringRule {
        max: Some(1024),
        pattern: Some((
            is_pointer,
            "A pointer is empty or starts with /, and writes ~ only as ~0 or ~1.",
        )),
        ..StringRule::any()
    }
}

fn parameter_name_rule() -> StringRule {
    StringRule {
        pattern: Some((
            is_parameter_name,
            "A parameter name is lowercase letters, digits and underscores, starting with a letter, at most 48 long.",
        )),
        not: Some((
            |name| RESERVED_PARAMETER_NAMES_2.contains(&name),
            "This name would bind one of the run\u{2019}s own OC_ variables, so no parameter has it.",
        )),
        ..StringRule::any()
    }
}

fn member<'n>(entries: &'n [Entry], key: &str) -> Option<&'n Entry> {
    entries.iter().find(|entry| entry.key == key)
}

impl<'n> Checker<'n> {
    fn v(&mut self) -> &mut Validator {
        &mut self.validator
    }

    fn conflict(&mut self, span: ByteSpan, field: &str, message: &str) {
        self.validator.report(
            DiagnosticCode::MemberConflict,
            span,
            field,
            message.to_owned(),
        );
    }

    // ----- the schema and the members that go together --------------------------------------

    /// The block's value. Returns whether it is a mapping, so the block-wide rules can run.
    fn block(&mut self, root: &'n Node) -> bool {
        let Value::Mapping(entries) = &root.value else {
            self.v().field_type(root, RUN, "a mapping with `steps`");
            return false;
        };
        self.v().members(
            entries,
            BLOCK_MEMBERS,
            &["steps"],
            RUN,
            root.span,
            "A flow block holds steps, outputs, result and keep.",
        );
        for entry in entries
            .iter()
            .filter(|entry| BLOCK_MEMBERS.contains(&entry.key.as_str()))
        {
            let node = &entry.value;
            let field = pointer(RUN, &entry.key);
            match entry.key.as_str() {
                "steps" => {
                    if let Some(items) = self.v().sequence(node, &field)
                        && self.v().count(node, items.len(), &field, 1, 64)
                    {
                        for (index, item) in items.iter().enumerate() {
                            let position = self.top.len();
                            if let Some(step) =
                                self.step(item, &format!("{field}/{index}"), None, position)
                            {
                                self.top.push(step);
                            }
                        }
                    } else {
                        self.names_unread = true;
                    }
                }
                "outputs" => self.outputs(node, &field),
                "result" => self.result(node, &field),
                "keep" => {
                    if let Some(items) = self.v().sequence(node, &field)
                        && self.v().count(node, items.len(), &field, 0, 64)
                    {
                        self.v().unique(items, &field);
                        for (index, item) in items.iter().enumerate() {
                            let item_field = format!("{field}/{index}");
                            if let Some(name) = self.v().string(item, &item_field, &step_id_rule())
                            {
                                self.keep.push(Reference {
                                    reads: Reads::Condition,
                                    name,
                                    span: item.span,
                                    field: item_field,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn outputs(&mut self, node: &'n Node, field: &str) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        if entries.len() > 32 {
            self.v().report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                format!(
                    "The flow declares {} outputs; it may declare at most 32.",
                    entries.len()
                ),
            );
            return;
        }
        for entry in entries {
            let output_field = pointer(field, &entry.key);
            self.v().string_rule(
                &entry.key,
                entry.key_span,
                &output_field,
                &StringRule {
                    pattern: Some((
                        is_member_name,
                        "An output\u{2019}s name is 1 to 64 ASCII letters, digits, underscores and hyphens.",
                    )),
                    ..StringRule::any()
                },
            );
            let mut reads = Vec::new();
            self.source(&entry.value, &output_field, Place::Output, &mut reads);
            self.outputs.extend(reads);
        }
    }

    fn result(&mut self, node: &'n Node, field: &str) {
        match &node.value {
            Value::String(_) => {
                if let Some(name) = self.v().string(node, field, &step_id_rule()) {
                    self.result.push(Reference {
                        reads: Reads::Condition,
                        name,
                        span: node.span,
                        field: field.to_owned(),
                    });
                }
            }
            Value::Sequence(items) => {
                if !self.v().count(node, items.len(), field, 1, 8) {
                    return;
                }
                self.v().unique(items, field);
                for (index, item) in items.iter().enumerate() {
                    let item_field = format!("{field}/{index}");
                    if let Some(name) = self.v().string(item, &item_field, &step_id_rule()) {
                        self.result.push(Reference {
                            reads: Reads::Condition,
                            name,
                            span: item.span,
                            field: item_field,
                        });
                    }
                }
            }
            _ => self
                .v()
                .field_type(node, field, "a step name or a list of step names"),
        }
    }

    /// A step: `scope` is the scope holding an inner step. Returns its index once recorded.
    fn step(
        &mut self,
        node: &'n Node,
        field: &str,
        scope: Option<usize>,
        position: usize,
    ) -> Option<usize> {
        let entries = self.v().mapping(node, field)?;
        self.mappings.push(node.span);
        let mut known: Vec<&str> = STEP_MEMBERS.to_vec();
        if scope.is_none() {
            known.extend_from_slice(SCOPE_MEMBERS);
        }
        self.v().members(
            entries,
            &known,
            &["id"],
            field,
            node.span,
            if scope.is_none() {
                "A step holds the members flow.schema.json declares for a step."
            } else {
                "An inner step holds the members of a step; scopes don\u{2019}t nest."
            },
        );
        let index = self.steps.len();
        self.steps.push(StepInfo {
            parent: scope,
            position,
            ..StepInfo::default()
        });
        let present: Vec<&'n Entry> = entries
            .iter()
            .filter(|entry| known.contains(&entry.key.as_str()))
            .collect();
        let has = |key: &str| present.iter().any(|entry| entry.key == key);
        let person = member(entries, "person").map(|entry| &entry.value.value);
        let waits = matches!(person, Some(Value::String(value)) if value == "wait");
        if waits && !has("wait_seconds") && !has_unknown(entries, &known) {
            self.v().report(
                DiagnosticCode::FieldMissing,
                node.span,
                &pointer(field, "wait_seconds"),
                "A waiting step names how long it may wait in `wait_seconds`.".to_owned(),
            );
        }
        {
            let info = &mut self.steps[index];
            info.scope = has("steps");
            info.fans_out = has("for_each");
            info.detached = has("detach");
        }
        for entry in &present {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "id" => {
                    if let Value::String(name) = &value.value {
                        self.steps[index].name = Some(name);
                        self.steps[index].id = Some((value.span, member_field.clone()));
                    }
                    if let Some(name) = self.v().string(value, &member_field, &step_id_rule()) {
                        self.declare(name, value.span, member_field);
                    }
                }
                "command" | "flow" => self.child(value, &member_field),
                "inputs" => {
                    let mut reads = Vec::new();
                    self.inputs(value, &member_field, &mut reads);
                    self.steps[index].reads.extend(reads);
                }
                "needs" => {
                    if let Some(items) = self.v().sequence(value, &member_field)
                        && self.v().count(value, items.len(), &member_field, 0, 64)
                    {
                        self.v().unique(items, &member_field);
                        let mut needs = Vec::new();
                        for (item_index, item) in items.iter().enumerate() {
                            let item_field = format!("{member_field}/{item_index}");
                            if let Some(name) = self.v().string(item, &item_field, &step_id_rule())
                            {
                                needs.push(Reference {
                                    reads: Reads::Condition,
                                    name,
                                    span: item.span,
                                    field: item_field,
                                });
                            } else {
                                self.steps[index].unresolved_needs = true;
                            }
                        }
                        self.steps[index].needs = Some(needs);
                    } else {
                        self.steps[index].needs = Some(Vec::new());
                        self.steps[index].unresolved_needs = true;
                    }
                }
                "when" => {
                    let mut reads = Vec::new();
                    self.condition(value, &member_field, &mut reads);
                    self.steps[index].reads.extend(reads);
                }
                "on_failure" => self.v().enumeration(value, &member_field, ON_FAILURE),
                "always" => {
                    if self.v().boolean(value, &member_field) == Some(true) {
                        self.steps[index].clean_up = true;
                    }
                }
                "for_each" => self.for_each(value, &member_field, index),
                "poll" => self.poll(value, &member_field),
                "retry" => self.retry(value, &member_field),
                "person" => self.v().enumeration(value, &member_field, PERSON),
                "wait_seconds" => self.bounded(value, &member_field, 1, 86400),
                "offer_seconds" => {
                    self.bounded(value, &member_field, 1, i64::from(MAX_OFFER_SECONDS));
                }
                "detach" => self.detach(value, &member_field, index),
                "steps" => {
                    if let Some(items) = self.v().sequence(value, &member_field)
                        && self.v().count(value, items.len(), &member_field, 1, 64)
                    {
                        for (item_index, item) in items.iter().enumerate() {
                            let position = self.steps[index].inner.len();
                            if let Some(inner) = self.step(
                                item,
                                &format!("{member_field}/{item_index}"),
                                Some(index),
                                position,
                            ) {
                                self.steps[index].inner.push(inner);
                            }
                        }
                    } else {
                        self.names_unread = true;
                    }
                }
                "services" => {
                    if let Some(items) = self.v().sequence(value, &member_field)
                        && self.v().count(value, items.len(), &member_field, 1, 4)
                    {
                        for (item_index, item) in items.iter().enumerate() {
                            self.service(item, &format!("{member_field}/{item_index}"), index);
                        }
                    } else {
                        self.names_unread = true;
                    }
                }
                "leases" => self.leases(value, &member_field, index),
                _ => {}
            }
        }
        self.together(&present, field, node.span);
        Some(index)
    }

    /// The rules of `spec/format/flows.md`, members that go together, over the members the
    /// step's schema declares.
    fn together(&mut self, present: &[&'n Entry], field: &str, span: ByteSpan) {
        let find = |key: &str| present.iter().find(|entry| entry.key == key).copied();
        let key_field = |entry: &Entry| pointer(field, &entry.key);
        // The later of two members, by where each is written.
        let later = |a: &'n Entry, b: &'n Entry| {
            if a.key_span.start > b.key_span.start {
                a
            } else {
                b
            }
        };
        let children: Vec<&'n Entry> = ["command", "flow", "steps"]
            .iter()
            .filter_map(|key| find(key))
            .collect();
        let mut by_position = children.clone();
        by_position.sort_by_key(|entry| entry.key_span.start);
        match by_position.get(1) {
            Some(second) => self.conflict(
                second.key_span,
                &key_field(second),
                "A step has exactly one of command, flow and steps.",
            ),
            None if children.is_empty() => self.conflict(
                span,
                field,
                "A step names its child in command or flow, or holds steps.",
            ),
            None => {}
        }
        let call = find("command").is_some() || find("flow").is_some();
        let scope = find("steps").is_some();
        if scope && !call {
            for key in [
                "inputs",
                "person",
                "wait_seconds",
                "offer_seconds",
                "detach",
            ] {
                if let Some(entry) = find(key) {
                    self.conflict(
                        entry.key_span,
                        &key_field(entry),
                        "Only a step that runs a child takes this member, not a scope.",
                    );
                }
            }
        }
        if !scope {
            for key in ["services", "leases"] {
                if let Some(entry) = find(key) {
                    self.conflict(
                        entry.key_span,
                        &key_field(entry),
                        "Only a scope, a step that holds steps, takes this member.",
                    );
                }
            }
        }
        if find("command").is_none() {
            for key in ["poll", "retry"] {
                if let Some(entry) = find(key) {
                    self.conflict(
                        entry.key_span,
                        &key_field(entry),
                        "Only a step that runs a command polls or retries it.",
                    );
                }
            }
        }
        let mut reported: BTreeSet<u64> = BTreeSet::new();
        if let Some(poll) = find("poll") {
            for key in ["for_each", "retry", "detach", "person"] {
                if let Some(other) = find(key) {
                    let second = later(poll, other);
                    if reported.insert(second.key_span.start) {
                        self.conflict(
                            second.key_span,
                            &key_field(second),
                            "A poll runs one child with nobody in front of it: not with for_each, retry, detach or person.",
                        );
                    }
                }
            }
        }
        if let Some(detach) = find("detach") {
            let person_waits = find("person")
                .filter(|entry| matches!(&entry.value.value, Value::String(v) if v == "wait"));
            for other in [find("always"), find("retry"), person_waits]
                .into_iter()
                .flatten()
            {
                let second = later(detach, other);
                if reported.insert(second.key_span.start) {
                    self.conflict(
                        second.key_span,
                        &key_field(second),
                        "A detached hand-off doesn\u{2019}t go with always, retry or person: wait.",
                    );
                }
            }
        }
        if let Some(wait) = find("wait_seconds") {
            let waits = find("person")
                .is_some_and(|entry| matches!(&entry.value.value, Value::String(v) if v == "wait"));
            if !waits {
                self.conflict(
                    wait.key_span,
                    &key_field(wait),
                    "wait_seconds goes only with person: wait.",
                );
            }
        }
        if let Some(lifetime) = find("offer_seconds") {
            let offers = find("person").is_some_and(
                |entry| matches!(&entry.value.value, Value::String(v) if v == "offer"),
            );
            // A scope's member is reported once, by the rule above.
            if !offers && find("detach").is_none() && (call || !scope) {
                self.conflict(
                    lifetime.key_span,
                    &key_field(lifetime),
                    "offer_seconds goes only with person: offer or detach, on a step that can make an offer.",
                );
            }
        }
    }

    fn bounded(&mut self, node: &Node, field: &str, min: i64, max: i64) {
        if let Some(value) = self.v().integer(node, field) {
            self.v().range(node, value, field, min, max);
        }
    }

    /// A bounded integer member, when it is valid.
    fn bounded_value(&mut self, node: &Node, field: &str, min: i64, max: i64) -> Option<i64> {
        let value = self.v().integer(node, field)?;
        self.v()
            .range(node, value, field, min, max)
            .then_some(value)
    }

    fn child(&mut self, node: &Node, field: &str) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            CHILD_MEMBERS,
            &["id"],
            field,
            node.span,
            "A child reference holds its command\u{2019}s `id` and an optional `name` hint.",
        );
        for entry in entries
            .iter()
            .filter(|entry| CHILD_MEMBERS.contains(&entry.key.as_str()))
        {
            let member_field = pointer(field, &entry.key);
            let rule = if entry.key == "id" {
                StringRule {
                    pattern: Some((
                        is_uuid,
                        "A command\u{2019}s id is a canonical lowercase UUID.",
                    )),
                    not: Some((
                        |text| text == "00000000-0000-0000-0000-000000000000",
                        "The nil UUID identifies no command.",
                    )),
                    ..StringRule::any()
                }
            } else {
                StringRule {
                    min: 1,
                    max: Some(64),
                    pattern: Some((is_slug, "A command\u{2019}s name is a lowercase slug.")),
                    ..StringRule::any()
                }
            };
            self.v().string(&entry.value, &member_field, &rule);
        }
    }

    fn inputs(&mut self, node: &'n Node, field: &str, reads: &mut Vec<Reference<'n>>) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        if entries.len() > 32 {
            self.v().report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                format!(
                    "`inputs` binds {} parameters; it may bind at most 32.",
                    entries.len()
                ),
            );
            return;
        }
        for entry in entries {
            let binding_field = pointer(field, &entry.key);
            self.v().string_rule(
                &entry.key,
                entry.key_span,
                &binding_field,
                &parameter_name_rule(),
            );
            self.binding(&entry.value, &binding_field, reads);
        }
    }

    /// A binding: a literal written as itself, or a mapping that names a source.
    fn binding(&mut self, node: &'n Node, field: &str, reads: &mut Vec<Reference<'n>>) {
        match &node.value {
            Value::Mapping(_) => self.source(node, field, Place::Inputs, reads),
            Value::Null | Value::Number(_) => self.v().field_type(
                node,
                field,
                "a string, an integer, true or false, a list or a mapping",
            ),
            _ => self.json_value(node, field),
        }
    }

    /// A literal: any JSON value but null, with integers as its only numbers.
    fn json_value(&mut self, node: &Node, field: &str) {
        match &node.value {
            Value::Null | Value::Number(_) => self.v().field_type(
                node,
                field,
                "a string, an integer, true or false, a list or a mapping; never null or a fraction",
            ),
            Value::Sequence(items) => {
                for (index, item) in items.iter().enumerate() {
                    self.json_value(item, &format!("{field}/{index}"));
                }
            }
            Value::Mapping(entries) => {
                for entry in entries {
                    self.json_value(&entry.value, &pointer(field, &entry.key));
                }
            }
            _ => {}
        }
    }

    /// A result value in an assertion: any JSON value, null included, with integers as its only
    /// numbers.
    fn result_value(&mut self, node: &Node, field: &str) {
        match &node.value {
            Value::Number(_) => {
                self.v()
                    .field_type(node, field, "a value whose numbers are integers")
            }
            Value::Sequence(items) => {
                for (index, item) in items.iter().enumerate() {
                    self.result_value(item, &format!("{field}/{index}"));
                }
            }
            Value::Mapping(entries) => {
                for entry in entries {
                    self.result_value(&entry.value, &pointer(field, &entry.key));
                }
            }
            _ => {}
        }
    }

    /// A mapping that names a source, in a place that accepts some of the forms.
    fn source(
        &mut self,
        node: &'n Node,
        field: &str,
        place: Place,
        reads: &mut Vec<Reference<'n>>,
    ) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            SOURCE_MEMBERS,
            &[],
            field,
            node.span,
            "A source holds the members of one form in flows.md.",
        );
        let mut named: Vec<Reference<'n>> = Vec::new();
        let mut keys: Vec<&str> = Vec::new();
        for entry in entries
            .iter()
            .filter(|entry| SOURCE_MEMBERS.contains(&entry.key.as_str()))
        {
            keys.push(&entry.key);
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            let reads = match entry.key.as_str() {
                "literal" => {
                    self.json_value(value, &member_field);
                    None
                }
                "input" => {
                    let valid = self
                        .v()
                        .string(value, &member_field, &parameter_name_rule());
                    valid.map(|name| (Reads::Input, name))
                }
                "from" | "each" | "service" | "lease" => {
                    let valid = self.v().string(value, &member_field, &step_id_rule());
                    let reads = match entry.key.as_str() {
                        "from" => Reads::Output,
                        "each" => Reads::Each,
                        "service" => Reads::Service,
                        _ => Reads::Lease,
                    };
                    valid.map(|name| (reads, name))
                }
                "output" | "collect" | "path" | "ready" => {
                    self.v().string(value, &member_field, &pointer_rule());
                    None
                }
                "deliverable" => {
                    self.v().string(
                        value,
                        &member_field,
                        &StringRule {
                            min: 1,
                            max: Some(200),
                            ..StringRule::any()
                        },
                    );
                    None
                }
                _ => None,
            };
            if let Some((reads, name)) = reads {
                named.push(Reference {
                    reads,
                    name,
                    span: value.span,
                    field: member_field,
                });
            }
        }
        let form = FORMS.iter().find_map(|(form, members)| {
            (members.len() == keys.len() && members.iter().all(|m| keys.contains(m)))
                .then_some(*form)
        });
        let Some(form) = form.filter(|&form| place.accepts(form)) else {
            self.conflict(
                node.span,
                field,
                match place {
                    Place::Inputs => "A binding has exactly the members of one form: literal, input, from with output, collect or deliverable, each with path, service with ready, or lease.",
                    Place::Over => "over has exactly the members of one form, and takes neither deliverable nor lease.",
                    Place::DedupeKey => "dedupe_key has exactly the members of one form, and doesn\u{2019}t take deliverable.",
                    Place::Output => "A flow output is from with output, or from with collect.",
                },
            );
            return;
        };
        for mut reference in named {
            if reference.reads == Reads::Output {
                reference.reads = match form {
                    Form::Collect => Reads::Collect,
                    Form::Deliverable => Reads::Deliverable,
                    _ => Reads::Output,
                };
            }
            reads.push(reference);
        }
    }

    fn condition(&mut self, node: &'n Node, field: &str, reads: &mut Vec<Reference<'n>>) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            CONDITION_MEMBERS,
            &[],
            field,
            node.span,
            "A condition holds the members of one form in flows.md.",
        );
        let mut keys: Vec<&str> = Vec::new();
        let mut step = None;
        let mut input = None;
        for entry in entries
            .iter()
            .filter(|entry| CONDITION_MEMBERS.contains(&entry.key.as_str()))
        {
            keys.push(&entry.key);
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "all" | "any" => {
                    if let Some(items) = self.v().sequence(value, &member_field)
                        && self.v().count(value, items.len(), &member_field, 1, 16)
                    {
                        for (index, item) in items.iter().enumerate() {
                            self.condition(item, &format!("{member_field}/{index}"), reads);
                        }
                    }
                }
                "not" => self.condition(value, &member_field, reads),
                "step" => {
                    step = self
                        .v()
                        .string(value, &member_field, &step_id_rule())
                        .map(|name| Reference {
                            reads: Reads::Condition,
                            name,
                            span: value.span,
                            field: member_field,
                        });
                }
                "input" => {
                    input = self
                        .v()
                        .string(value, &member_field, &parameter_name_rule())
                        .map(|name| Reference {
                            reads: Reads::Input,
                            name,
                            span: value.span,
                            field: member_field,
                        });
                }
                "process" => self.listed_strings(value, &member_field, RUN_STATES),
                "task" => self.listed_strings(value, &member_field, TASK_STATUSES),
                "assert" => self.assertion(value, &member_field),
                _ => {}
            }
        }
        let forms: [&[&str]; 7] = [
            &["step", "process"],
            &["step", "task"],
            &["step", "assert"],
            &["input", "assert"],
            &["all"],
            &["any"],
            &["not"],
        ];
        let one_form = forms
            .iter()
            .any(|members| members.len() == keys.len() && members.iter().all(|m| keys.contains(m)));
        if !one_form {
            self.conflict(
                node.span,
                field,
                "A condition is step with process, task or assert, input with assert, or all, any or not alone.",
            );
            return;
        }
        reads.extend(step);
        reads.extend(input);
    }

    /// A non-empty list of distinct strings from `allowed`.
    fn listed_strings(&mut self, node: &Node, field: &str, allowed: &[&str]) {
        let Some(items) = self.v().sequence(node, field) else {
            return;
        };
        if items.is_empty() {
            self.v().report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                "This list holds no items; it must hold at least one.".to_owned(),
            );
            return;
        }
        self.v().unique(items, field);
        for (index, item) in items.iter().enumerate() {
            self.v()
                .enumeration(item, &format!("{field}/{index}"), allowed);
        }
    }

    /// A saved-example assertion over outputs, which never reads an artifact. Its `check`
    /// decides which other members it takes, so a `check` that is missing or fails stops its
    /// other checks, as a parameter's `type` does.
    fn assertion(&mut self, node: &Node, field: &str) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        let check_field = pointer(field, "check");
        let Some(check) = member(entries, "check") else {
            self.v().report(
                DiagnosticCode::FieldMissing,
                node.span,
                &check_field,
                format!("An assertion names its `check`: {}.", CHECKS.join(", ")),
            );
            return;
        };
        let Some(check_name) = self
            .v()
            .string(&check.value, &check_field, &StringRule::any())
        else {
            return;
        };
        if !CHECKS.contains(&check_name) {
            self.v().report(
                DiagnosticCode::ValueNotAllowed,
                check.value.span,
                &check_field,
                format!(
                    "`{check_name}` isn\u{2019}t a check; use one of {}.",
                    CHECKS.join(", ")
                ),
            );
            return;
        }
        let (known, required): (&[&str], &[&str]) = match check_name {
            "equals" | "not_equals" | "contains" => {
                (&["check", "path", "value"], &["check", "path", "value"])
            }
            "count" => (&["check", "path", "min", "max"], &["check", "path"]),
            "matches" => (&["check", "path", "pattern"], &["check", "path", "pattern"]),
            _ => (&["check", "path"], &["check", "path"]),
        };
        self.v().members(
            entries,
            known,
            required,
            field,
            node.span,
            "An assertion over outputs takes check, path and what its check needs; it never reads an artifact.",
        );
        if check_name == "count"
            && member(entries, "min").is_none()
            && member(entries, "max").is_none()
            && !has_unknown(entries, known)
        {
            self.v().report(
                DiagnosticCode::FieldMissing,
                node.span,
                &pointer(field, "min"),
                "A count assertion bounds the count with min, max or both.".to_owned(),
            );
        }
        for entry in entries
            .iter()
            .filter(|entry| known.contains(&entry.key.as_str()))
        {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "path" => {
                    self.v().string(value, &member_field, &pointer_rule());
                }
                "value" => self.result_value(value, &member_field),
                "min" | "max" => self.bounded(value, &member_field, 0, MAX_INTEGER),
                "pattern" => {
                    if let Some(text) = self.v().string(
                        value,
                        &member_field,
                        &StringRule {
                            min: 1,
                            max: Some(256),
                            ..StringRule::any()
                        },
                    ) && let Err(pattern::Error(reason)) = pattern::compile(text)
                    {
                        self.v().report(
                            DiagnosticCode::PatternInvalid,
                            value.span,
                            &member_field,
                            format!("The pattern isn\u{2019}t valid: {reason}."),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn for_each(&mut self, node: &'n Node, field: &str, step: usize) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            FOR_EACH_MEMBERS,
            &["over", "as", "max_items"],
            field,
            node.span,
            "for_each holds over, as, max_items and max_parallel.",
        );
        for entry in entries
            .iter()
            .filter(|entry| FOR_EACH_MEMBERS.contains(&entry.key.as_str()))
        {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "over" => {
                    let mut reads = Vec::new();
                    self.source(value, &member_field, Place::Over, &mut reads);
                    self.steps[step].over_reads.extend(reads);
                }
                "as" => {
                    if let Value::String(name) = &value.value {
                        self.steps[step].item = Some(name);
                    }
                    if let Some(name) = self.v().string(value, &member_field, &step_id_rule()) {
                        self.declare(name, value.span, member_field);
                    }
                }
                "max_items" => self.bounded(value, &member_field, 1, 1000),
                "max_parallel" => self.bounded(value, &member_field, 1, 8),
                _ => {}
            }
        }
    }

    fn poll(&mut self, node: &Node, field: &str) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            POLL_MEMBERS,
            POLL_MEMBERS,
            field,
            node.span,
            "poll holds every_seconds, max_seconds and until.",
        );
        let mut every = None;
        let mut max = None;
        for entry in entries
            .iter()
            .filter(|entry| POLL_MEMBERS.contains(&entry.key.as_str()))
        {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "every_seconds" => {
                    every = self
                        .bounded_value(value, &member_field, 10, 3600)
                        .map(|seconds| (seconds, value.span, member_field));
                }
                "max_seconds" => max = self.bounded_value(value, &member_field, 10, 86400),
                "until" => self.assertion(value, &member_field),
                _ => {}
            }
        }
        if let (Some((every, span, every_field)), Some(max)) = (every, max)
            && every > max
        {
            self.conflict(
                span,
                &every_field,
                "every_seconds is above max_seconds, so the poll could never run twice.",
            );
        }
    }

    fn retry(&mut self, node: &Node, field: &str) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            RETRY_MEMBERS,
            &["attempts", "states"],
            field,
            node.span,
            "retry holds attempts, states and delay_seconds.",
        );
        for entry in entries
            .iter()
            .filter(|entry| RETRY_MEMBERS.contains(&entry.key.as_str()))
        {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "attempts" => self.bounded(value, &member_field, 1, 3),
                "states" => self.listed_strings(value, &member_field, RETRY_STATES),
                "delay_seconds" => self.bounded(value, &member_field, 0, 3600),
                _ => {}
            }
        }
    }

    fn detach(&mut self, node: &'n Node, field: &str, step: usize) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.v().members(
            entries,
            DETACH_MEMBERS,
            DETACH_MEMBERS,
            field,
            node.span,
            "detach holds dedupe_key, max_live and max_per_day.",
        );
        for entry in entries
            .iter()
            .filter(|entry| DETACH_MEMBERS.contains(&entry.key.as_str()))
        {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "dedupe_key" => {
                    let mut reads = Vec::new();
                    self.source(value, &member_field, Place::DedupeKey, &mut reads);
                    self.steps[step].reads.extend(reads);
                }
                "max_live" => self.bounded(value, &member_field, 1, 8),
                "max_per_day" => self.bounded(value, &member_field, 1, 50),
                _ => {}
            }
        }
    }

    fn service(&mut self, node: &'n Node, field: &str, scope: usize) {
        let Some(entries) = self.v().mapping(node, field) else {
            return;
        };
        self.mappings.push(node.span);
        self.v().members(
            entries,
            SERVICE_MEMBERS,
            &["id", "command"],
            field,
            node.span,
            "A service holds id, command and inputs.",
        );
        let mut reads = Vec::new();
        for entry in entries
            .iter()
            .filter(|entry| SERVICE_MEMBERS.contains(&entry.key.as_str()))
        {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "id" => {
                    if let Value::String(name) = &value.value {
                        self.steps[scope].services.push(name);
                    }
                    if let Some(name) = self.v().string(value, &member_field, &step_id_rule()) {
                        self.declare(name, value.span, member_field);
                    }
                }
                "command" => self.child(value, &member_field),
                "inputs" => self.inputs(value, &member_field, &mut reads),
                _ => {}
            }
        }
        self.services.push(ServiceInfo { scope, reads });
    }

    fn leases(&mut self, node: &'n Node, field: &str, scope: usize) {
        let Some(entries) = self.v().mapping(node, field) else {
            self.names_unread = true;
            return;
        };
        if !(1..=4).contains(&entries.len()) {
            self.names_unread = true;
            self.v().report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                format!(
                    "A scope declares {} leases; it declares between 1 and 4.",
                    entries.len()
                ),
            );
            return;
        }
        for entry in entries {
            let lease_field = pointer(field, &entry.key);
            self.steps[scope].leases.push(&entry.key);
            if self
                .v()
                .string_rule(&entry.key, entry.key_span, &lease_field, &step_id_rule())
            {
                self.declare(&entry.key, entry.key_span, lease_field.clone());
            }
            let Some(members) = self.v().mapping(&entry.value, &lease_field) else {
                continue;
            };
            self.v().members(
                members,
                &["range"],
                &["range"],
                &lease_field,
                entry.value.span,
                "A lease holds its range.",
            );
            let Some(range) = member(members, "range") else {
                continue;
            };
            let range_field = pointer(&lease_field, "range");
            let Some(items) = self.v().sequence(&range.value, &range_field) else {
                continue;
            };
            if !self
                .v()
                .count(&range.value, items.len(), &range_field, 2, 2)
            {
                continue;
            }
            let bounds: Vec<Option<i64>> = items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    self.bounded_value(item, &format!("{range_field}/{index}"), 0, 65535)
                })
                .collect();
            if let ([Some(low), Some(high)], Some(first)) = (bounds.as_slice(), items.first())
                && low > high
            {
                self.conflict(
                    first.span,
                    &format!("{range_field}/0"),
                    "A lease\u{2019}s range starts at or below its end.",
                );
            }
        }
    }

    fn declare(&mut self, name: &'n str, span: ByteSpan, field: String) {
        self.declared.push(Declared { name, span, field });
    }

    // ----- names, the limit and references ---------------------------------------------------

    /// Each name repeated across the block, at its later occurrence.
    fn duplicates(&mut self) {
        let mut declared = std::mem::take(&mut self.declared);
        declared.sort_by_key(|name| (name.span.start, name.span.end));
        let mut seen: HashSet<&str> = HashSet::new();
        for name in &declared {
            if !seen.insert(name.name) {
                self.v().report(
                    DiagnosticCode::ListDuplicate,
                    name.span,
                    &name.field,
                    format!(
                        "`{}` already names a step, service, item or lease; every name in a flow block is distinct.",
                        name.name
                    ),
                );
            }
        }
    }

    /// The 65th step or service, in written order.
    fn limit(&mut self) {
        let mut mappings = std::mem::take(&mut self.mappings);
        mappings.sort_by_key(|span| span.start);
        if let Some(span) = mappings.get(MAX_STEPS_AND_SERVICES) {
            self.validator.diagnostics.push(Diagnostic {
                code: DiagnosticCode::LimitExceeded,
                severity: Severity::Error,
                span: *span,
                field: None,
                message: Some(format!(
                    "A flow block holds at most {MAX_STEPS_AND_SERVICES} steps and services in all, inner steps included."
                )),
            });
        }
    }

    fn references(&mut self, parameters: Option<&HashSet<String>>) {
        let mut found: Vec<Found> = Vec::new();
        fn report(
            found: &mut Vec<Found>,
            code: DiagnosticCode,
            reference: &Reference<'_>,
            message: String,
        ) {
            found.push((code, reference.span, reference.field.clone(), message));
        }
        let named = self.by_name();
        // The order rules: `needs`, and clean-up steps written last in their list.
        let lists: Vec<Vec<usize>> = std::iter::once(self.top.clone())
            .chain(self.top.iter().map(|&step| self.steps[step].inner.clone()))
            .collect();
        let mut unresolved: Vec<usize> = Vec::new();
        for list in &lists {
            let mut clean_up_seen = false;
            for &step in list {
                let info = &self.steps[step];
                if info.clean_up {
                    clean_up_seen = true;
                } else if clean_up_seen && let Some((span, field)) = &info.id {
                    found.push((
                        DiagnosticCode::FlowReferenceUnordered,
                        *span,
                        field.clone(),
                        "Clean-up steps are written after every other step of their list, so no step follows one.".to_owned(),
                    ));
                }
                for need in info.needs.iter().flatten() {
                    let earlier = list
                        .iter()
                        .take(info.position)
                        .any(|&other| self.steps[other].name == Some(need.name));
                    if earlier {
                        continue;
                    }
                    unresolved.push(step);
                    if named.contains_key(need.name) {
                        report(
                            &mut found,
                            DiagnosticCode::FlowReferenceUnordered,
                            need,
                            format!(
                                "`{}` isn\u{2019}t a step written earlier in the same list, so this step can\u{2019}t follow it.",
                                need.name
                            ),
                        );
                    } else {
                        report(
                            &mut found,
                            DiagnosticCode::FlowReferenceUnknown,
                            need,
                            format!("`{}` names no step in this flow block.", need.name),
                        );
                    }
                }
            }
        }
        for step in unresolved {
            self.steps[step].unresolved_needs = true;
        }
        let order = Order::of(&self.steps, &lists);
        let view = View {
            steps: &self.steps,
            named: &named,
            order: &order,
            parameters,
        };
        for (step, info) in self.steps.iter().enumerate() {
            for (reference, own_item) in info
                .reads
                .iter()
                .map(|r| (r, true))
                .chain(info.over_reads.iter().map(|r| (r, false)))
            {
                if let Some((code, message)) =
                    view.resolve(reference, Reader::Step { step, own_item })
                    && !(order.unsure[step] && code == DiagnosticCode::FlowReferenceUnordered)
                {
                    report(&mut found, code, reference, message);
                }
            }
        }
        for service in &self.services {
            for reference in &service.reads {
                if let Some((code, message)) = view.resolve(
                    reference,
                    Reader::Service {
                        scope: service.scope,
                    },
                ) && !(order.unsure[service.scope]
                    && code == DiagnosticCode::FlowReferenceUnordered)
                {
                    report(&mut found, code, reference, message);
                }
            }
        }
        for reference in &self.outputs {
            if let Some((code, message)) = view.resolve(reference, Reader::Block) {
                report(&mut found, code, reference, message);
            }
        }
        for (reference, is_result) in self
            .result
            .iter()
            .map(|r| (r, true))
            .chain(self.keep.iter().map(|r| (r, false)))
        {
            let Some(&target) = named.get(reference.name).and_then(|steps| steps.first()) else {
                report(
                    &mut found,
                    DiagnosticCode::FlowReferenceUnknown,
                    reference,
                    format!("`{}` names no step in this flow block.", reference.name),
                );
                continue;
            };
            let info = &self.steps[target];
            let fans_out = is_result && view.fan_levels(target, Reader::Block) > 0;
            if info.scope || info.detached || fans_out {
                report(
                    &mut found,
                    DiagnosticCode::FlowReferenceUnavailable,
                    reference,
                    format!(
                        "`{}` is a scope, a detached step or a step that fans out, so it has no one result to read.",
                        reference.name
                    ),
                );
            }
        }
        for (code, span, field, message) in found {
            self.validator.report(code, span, &field, message);
        }
    }

    /// Every step's index by its name, in written order.
    fn by_name(&self) -> HashMap<&'n str, Vec<usize>> {
        let mut named: HashMap<&'n str, Vec<usize>> = HashMap::new();
        for (index, step) in self.steps.iter().enumerate() {
            if let Some(name) = step.name {
                named.entry(name).or_default().push(index);
            }
        }
        named
    }
}

/// What each step follows, by position in its list, and whether what it can read is unknown.
struct Order {
    /// For each step, which positions of its own list it follows, directly or through others.
    follows: Vec<Vec<bool>>,
    /// Whether a step, a step it follows or its scope has a `needs` that didn't resolve, so no
    /// reference of it is reported as unordered: what it can read is unknown, and the
    /// unresolved name is where the fix is.
    unsure: Vec<bool>,
}

impl Order {
    /// Each list in written order, the top-level list first, so a scope's own answers are known
    /// before its inner steps'.
    fn of(steps: &[StepInfo<'_>], lists: &[Vec<usize>]) -> Self {
        let mut follows = vec![Vec::new(); steps.len()];
        let mut unsure = vec![false; steps.len()];
        for list in lists {
            for (position, &step) in list.iter().enumerate() {
                let info = &steps[step];
                let direct: Vec<usize> = match &info.needs {
                    Some(needs) => (0..position)
                        .filter(|&earlier| {
                            let name = steps[list[earlier]].name;
                            needs.iter().any(|need| name == Some(need.name))
                        })
                        .collect(),
                    None => position.checked_sub(1).into_iter().collect(),
                };
                let mut followed = vec![false; list.len()];
                for earlier in direct {
                    followed[earlier] = true;
                    for (index, through) in follows[list[earlier]].iter().enumerate() {
                        if *through {
                            followed[index] = true;
                        }
                    }
                }
                unsure[step] = info.unresolved_needs
                    || followed
                        .iter()
                        .enumerate()
                        .any(|(index, &yes)| yes && steps[list[index]].unresolved_needs)
                    || info.parent.is_some_and(|scope| unsure[scope]);
                follows[step] = followed;
            }
        }
        Self { follows, unsure }
    }
}

/// What the reference rules read once the block's names and order are known.
struct View<'v, 'n> {
    steps: &'v [StepInfo<'n>],
    named: &'v HashMap<&'n str, Vec<usize>>,
    order: &'v Order,
    parameters: Option<&'v HashSet<String>>,
}

impl View<'_, '_> {
    /// Whether `target` is readable from step `reader` (`spec/format/flows.md`, references): a
    /// step it follows, an inner step of a scope it follows, or one its own scope can read.
    fn can_read(&self, reader: usize, target: usize) -> bool {
        let from = &self.steps[reader];
        let to = &self.steps[target];
        let follows = |position: usize| {
            self.order.follows[reader]
                .get(position)
                .copied()
                .unwrap_or(false)
        };
        if to.parent == from.parent && follows(to.position) {
            return true;
        }
        if let Some(scope) = to.parent
            && self.steps[scope].parent == from.parent
            && follows(self.steps[scope].position)
        {
            return true;
        }
        from.parent
            .is_some_and(|scope| self.can_read(scope, target))
    }

    /// How many levels of fan-out separate a step's outputs from a reader: its own `for_each`,
    /// and a fan-out scope it is inside and the reader isn't.
    fn fan_levels(&self, step: usize, reader: Reader) -> usize {
        let info = &self.steps[step];
        let reader_scope = match reader {
            Reader::Step { step: reading, .. } => self.steps[reading].parent,
            Reader::Service { scope } => Some(scope),
            Reader::Block => None,
        };
        let scope_level = info
            .parent
            .is_some_and(|scope| self.steps[scope].fans_out && reader_scope != Some(scope));
        usize::from(info.fans_out) + usize::from(scope_level)
    }

    /// Why a reference can't be read where it is written, or `None` when it can.
    fn resolve(
        &self,
        reference: &Reference<'_>,
        reader: Reader,
    ) -> Option<(DiagnosticCode, String)> {
        let name = reference.name;
        let unknown = |what: &str| {
            Some((
                DiagnosticCode::FlowReferenceUnknown,
                format!("`{name}` names no {what} this reference can see."),
            ))
        };
        let scope = match reader {
            Reader::Step { step, .. } => self.steps[step].parent,
            Reader::Service { scope } => Some(scope),
            Reader::Block => None,
        };
        match reference.reads {
            Reads::Input => match self.parameters {
                Some(parameters) if !parameters.contains(name) => unknown("parameter of this flow"),
                _ => None,
            },
            Reads::Each => {
                let own = match reader {
                    Reader::Step {
                        step,
                        own_item: true,
                    } => self.steps[step].item,
                    _ => None,
                };
                let around = scope.and_then(|scope| self.steps[scope].item);
                if own == Some(name) || around == Some(name) {
                    None
                } else {
                    unknown("fan-out item")
                }
            }
            Reads::Service => {
                let visible = matches!(reader, Reader::Step { .. })
                    && scope.is_some_and(|scope| self.steps[scope].services.contains(&name));
                if visible {
                    None
                } else {
                    unknown("service of the scope around it")
                }
            }
            Reads::Lease => {
                if scope.is_some_and(|scope| self.steps[scope].leases.contains(&name)) {
                    None
                } else {
                    unknown("lease of the scope around it")
                }
            }
            Reads::Output | Reads::Collect | Reads::Deliverable | Reads::Condition => {
                let Some(candidates) = self.named.get(name) else {
                    return unknown("step");
                };
                let readable = |target: &usize| match reader {
                    Reader::Step { step, .. } => self.can_read(step, *target),
                    Reader::Service { scope } => self.can_read(scope, *target),
                    Reader::Block => true,
                };
                let Some(&target) = candidates.iter().find(|target| readable(target)) else {
                    return Some((
                        DiagnosticCode::FlowReferenceUnordered,
                        format!(
                            "`{name}` isn\u{2019}t a step this one follows, so its outputs can\u{2019}t be read here."
                        ),
                    ));
                };
                let info = &self.steps[target];
                let levels = self.fan_levels(target, reader);
                let unavailable = info.scope
                    || info.detached
                    || match reference.reads {
                        Reads::Collect => levels != 1,
                        _ => levels > 0,
                    };
                unavailable.then(|| {
                    (
                        DiagnosticCode::FlowReferenceUnavailable,
                        format!(
                            "`{name}` can\u{2019}t be read this way here: a scope or a detached step reports nothing, a step that fans out is read with collect, and collect gathers exactly one level of fan-out."
                        ),
                    )
                })
            }
        }
    }
}

/// `^[A-Za-z0-9_-]{1,64}$`.
fn is_member_name(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ----- the graph of a valid block -------------------------------------------------------------

/// The graph of a block with no error. `None` only if the block isn't the shape its checks
/// passed, which they rule out.
pub(crate) fn graph(root: &Node) -> Option<FlowGraph> {
    let entries = mapping(root)?;
    let steps = sequence(&entry(entries, "steps")?.value)?
        .iter()
        .enumerate()
        .map(|(index, item)| build_step(item, &format!("{RUN}/steps/{index}"), true))
        .collect::<Option<Vec<_>>>()?;
    let outputs = match entry(entries, "outputs") {
        Some(outputs) => mapping(&outputs.value)?
            .iter()
            .map(|output| {
                let field = pointer(&format!("{RUN}/outputs"), &output.key);
                Some(FlowOutput {
                    name: key_name(output, &field),
                    source: build_source(&output.value, &field)?,
                })
            })
            .collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
    };
    let names = |node: &Node, field: &str| -> Option<Vec<FlowName>> {
        match &node.value {
            Value::Sequence(items) => items
                .iter()
                .enumerate()
                .map(|(index, item)| name(item, &format!("{field}/{index}")))
                .collect(),
            _ => Some(vec![name(node, field)?]),
        }
    };
    let result = match entry(entries, "result") {
        Some(result) => names(&result.value, &format!("{RUN}/result"))?,
        None => Vec::new(),
    };
    let keep = match entry(entries, "keep") {
        Some(keep) => names(&keep.value, &format!("{RUN}/keep"))?,
        None => Vec::new(),
    };
    Some(FlowGraph {
        steps,
        outputs,
        result,
        keep,
        span: root.span,
    })
}

fn entry<'n>(entries: &'n [Entry], key: &str) -> Option<&'n Entry> {
    member(entries, key)
}

fn mapping(node: &Node) -> Option<&[Entry]> {
    match &node.value {
        Value::Mapping(entries) => Some(entries),
        _ => None,
    }
}

fn sequence(node: &Node) -> Option<&[Node]> {
    match &node.value {
        Value::Sequence(items) => Some(items),
        _ => None,
    }
}

fn text(node: &Node) -> Option<&str> {
    match &node.value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn number(node: &Node) -> Option<i64> {
    match node.value {
        Value::Integer(value) => Some(value),
        _ => None,
    }
}

fn small(node: &Node) -> Option<u32> {
    number(node).and_then(|value| u32::try_from(value).ok())
}

fn name(node: &Node, field: &str) -> Option<FlowName> {
    Some(FlowName {
        name: text(node)?.to_owned(),
        span: node.span,
        field: field.to_owned(),
    })
}

fn key_name(entry: &Entry, field: &str) -> FlowName {
    FlowName {
        name: entry.key.clone(),
        span: entry.key_span,
        field: field.to_owned(),
    }
}

fn member_name(entries: &[Entry], key: &str, field: &str) -> Option<FlowName> {
    name(&entry(entries, key)?.value, &pointer(field, key))
}

fn build_step(node: &Node, field: &str, top: bool) -> Option<FlowStep> {
    let entries = mapping(node)?;
    let child =
        |key: &str| entry(entries, key).and_then(|found| build_child(found, &pointer(field, key)));
    let body = if let Some(command) = child("command") {
        StepBody::Command(command)
    } else if let Some(flow) = child("flow") {
        StepBody::Flow(flow)
    } else if top && let Some(steps) = entry(entries, "steps") {
        let steps_field = pointer(field, "steps");
        let services_field = pointer(field, "services");
        let leases_field = pointer(field, "leases");
        StepBody::Scope(FlowScope {
            services: match entry(entries, "services") {
                Some(services) => sequence(&services.value)?
                    .iter()
                    .enumerate()
                    .map(|(index, item)| build_service(item, &format!("{services_field}/{index}")))
                    .collect::<Option<Vec<_>>>()?,
                None => Vec::new(),
            },
            leases: match entry(entries, "leases") {
                Some(leases) => mapping(&leases.value)?
                    .iter()
                    .map(|lease| {
                        let lease_field = pointer(&leases_field, &lease.key);
                        let range = sequence(&entry(mapping(&lease.value)?, "range")?.value)?;
                        Some(Lease {
                            name: key_name(lease, &lease_field),
                            low: u16::try_from(number(range.first()?)?).ok()?,
                            high: u16::try_from(number(range.get(1)?)?).ok()?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
                None => Vec::new(),
            },
            steps: sequence(&steps.value)?
                .iter()
                .enumerate()
                .map(|(index, item)| build_step(item, &format!("{steps_field}/{index}"), false))
                .collect::<Option<Vec<_>>>()?,
        })
    } else {
        return None;
    };
    let inputs = match entry(entries, "inputs") {
        Some(found) => Some(build_inputs(found, &pointer(field, "inputs"))?),
        None => None,
    };
    let needs = match entry(entries, "needs") {
        Some(found) => {
            let needs_field = pointer(field, "needs");
            Some(
                sequence(&found.value)?
                    .iter()
                    .enumerate()
                    .map(|(index, item)| name(item, &format!("{needs_field}/{index}")))
                    .collect::<Option<Vec<_>>>()?,
            )
        }
        None => None,
    };
    let when = match entry(entries, "when") {
        Some(found) => Some(build_condition(&found.value, &pointer(field, "when"))?),
        None => None,
    };
    let on_failure = match entry(entries, "on_failure").and_then(|found| text(&found.value)) {
        Some("continue") => OnFailure::Continue,
        _ => OnFailure::Stop,
    };
    let always = matches!(
        entry(entries, "always").map(|found| &found.value.value),
        Some(Value::Bool(true))
    );
    let for_each = match entry(entries, "for_each") {
        Some(found) => {
            let for_field = pointer(field, "for_each");
            let members = mapping(&found.value)?;
            let max_items = &entry(members, "max_items")?.value;
            Some(ForEach {
                over: build_source(&entry(members, "over")?.value, &pointer(&for_field, "over"))?,
                item: member_name(members, "as", &for_field)?,
                max_items: small(max_items)?,
                max_items_span: max_items.span,
                max_parallel: match entry(members, "max_parallel") {
                    Some(parallel) => small(&parallel.value)?,
                    None => 1,
                },
            })
        }
        None => None,
    };
    let poll = match entry(entries, "poll") {
        Some(found) => {
            let poll_field = pointer(field, "poll");
            let members = mapping(&found.value)?;
            Some(Poll {
                key_span: found.key_span,
                every_seconds: small(&entry(members, "every_seconds")?.value)?,
                max_seconds: small(&entry(members, "max_seconds")?.value)?,
                until: build_assertion(
                    &entry(members, "until")?.value,
                    &pointer(&poll_field, "until"),
                )?,
            })
        }
        None => None,
    };
    let retry = match entry(entries, "retry") {
        Some(found) => {
            let members = mapping(&found.value)?;
            Some(Retry {
                key_span: found.key_span,
                attempts: small(&entry(members, "attempts")?.value)?,
                states: strings(&entry(members, "states")?.value)?,
                delay_seconds: match entry(members, "delay_seconds") {
                    Some(delay) => small(&delay.value)?,
                    None => 0,
                },
            })
        }
        None => None,
    };
    let person = match entry(entries, "person").and_then(|found| text(&found.value)) {
        Some("wait") => Some(Person::Wait),
        Some("offer") => Some(Person::Offer),
        Some("skip") => Some(Person::Skip),
        Some(_) => return None,
        None => None,
    };
    let wait_seconds = match entry(entries, "wait_seconds") {
        Some(found) => Some(small(&found.value)?),
        None => None,
    };
    let offer_seconds = match entry(entries, "offer_seconds") {
        Some(found) => Some(small(&found.value)?),
        None => None,
    };
    let detach = match entry(entries, "detach") {
        Some(found) => {
            let detach_field = pointer(field, "detach");
            let members = mapping(&found.value)?;
            Some(Detach {
                dedupe_key: build_source(
                    &entry(members, "dedupe_key")?.value,
                    &pointer(&detach_field, "dedupe_key"),
                )?,
                max_live: small(&entry(members, "max_live")?.value)?,
                max_per_day: small(&entry(members, "max_per_day")?.value)?,
            })
        }
        None => None,
    };
    Some(FlowStep {
        id: member_name(entries, "id", field)?,
        span: node.span,
        field: field.to_owned(),
        body,
        inputs,
        needs,
        when,
        on_failure,
        always,
        for_each,
        poll,
        retry,
        person,
        wait_seconds,
        offer_seconds,
        detach,
    })
}

fn strings(node: &Node) -> Option<Vec<String>> {
    sequence(node)?
        .iter()
        .map(|item| text(item).map(str::to_owned))
        .collect()
}

fn build_child(found: &Entry, field: &str) -> Option<ChildRef> {
    let members = mapping(&found.value)?;
    let id = &entry(members, "id")?.value;
    Some(ChildRef {
        id: text(id)?.to_owned(),
        id_span: id.span,
        name: match entry(members, "name") {
            Some(_) => Some(member_name(members, "name", field)?),
            None => None,
        },
        span: found.value.span,
        field: field.to_owned(),
        key_span: found.key_span,
    })
}

fn build_service(node: &Node, field: &str) -> Option<FlowService> {
    let entries = mapping(node)?;
    Some(FlowService {
        id: member_name(entries, "id", field)?,
        command: build_child(entry(entries, "command")?, &pointer(field, "command"))?,
        inputs: match entry(entries, "inputs") {
            Some(found) => Some(build_inputs(found, &pointer(field, "inputs"))?),
            None => None,
        },
        span: node.span,
        field: field.to_owned(),
    })
}

fn build_inputs(found: &Entry, field: &str) -> Option<Inputs> {
    let bindings = mapping(&found.value)?
        .iter()
        .map(|binding| {
            let binding_field = pointer(field, &binding.key);
            let source = match &binding.value.value {
                Value::Mapping(_) => build_source(&binding.value, &binding_field)?,
                _ => Source {
                    form: SourceForm::Literal(binding.value.to_json()),
                    span: binding.value.span,
                    field: binding_field.clone(),
                },
            };
            Some(Binding {
                parameter: key_name(binding, &binding_field),
                source,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Inputs {
        key_span: found.key_span,
        field: field.to_owned(),
        bindings,
    })
}

fn build_source(node: &Node, field: &str) -> Option<Source> {
    let entries = mapping(node)?;
    let named = |key: &str| member_name(entries, key, field);
    let string = |key: &str| {
        entry(entries, key)
            .and_then(|found| text(&found.value))
            .map(str::to_owned)
    };
    let form = if let Some(literal) = entry(entries, "literal") {
        SourceForm::Literal(literal.value.to_json())
    } else if entry(entries, "input").is_some() {
        SourceForm::Input(named("input")?)
    } else if let Some(pointer) = string("output") {
        SourceForm::Output {
            from: named("from")?,
            pointer,
        }
    } else if let Some(pointer) = string("collect") {
        SourceForm::Collect {
            from: named("from")?,
            pointer,
        }
    } else if let Some(label) = string("deliverable") {
        SourceForm::Deliverable {
            from: named("from")?,
            label,
        }
    } else if let Some(pointer) = string("path") {
        SourceForm::Each {
            item: named("each")?,
            pointer,
        }
    } else if let Some(pointer) = string("ready") {
        SourceForm::Ready {
            service: named("service")?,
            pointer,
        }
    } else if entry(entries, "lease").is_some() {
        SourceForm::Lease(named("lease")?)
    } else {
        return None;
    };
    Some(Source {
        form,
        span: node.span,
        field: field.to_owned(),
    })
}

fn build_condition(node: &Node, field: &str) -> Option<Condition> {
    let entries = mapping(node)?;
    let list = |key: &str| -> Option<Vec<Condition>> {
        let list_field = pointer(field, key);
        sequence(&entry(entries, key)?.value)?
            .iter()
            .enumerate()
            .map(|(index, item)| build_condition(item, &format!("{list_field}/{index}")))
            .collect()
    };
    let form = if entry(entries, "all").is_some() {
        ConditionForm::All(list("all")?)
    } else if entry(entries, "any").is_some() {
        ConditionForm::Any(list("any")?)
    } else if let Some(not) = entry(entries, "not") {
        ConditionForm::Not(Box::new(build_condition(
            &not.value,
            &pointer(field, "not"),
        )?))
    } else if entry(entries, "input").is_some() {
        ConditionForm::Input {
            input: member_name(entries, "input", field)?,
            assertion: build_assertion(
                &entry(entries, "assert")?.value,
                &pointer(field, "assert"),
            )?,
        }
    } else {
        let step = member_name(entries, "step", field)?;
        if let Some(process) = entry(entries, "process") {
            ConditionForm::Process {
                step,
                states: strings(&process.value)?,
            }
        } else if let Some(task) = entry(entries, "task") {
            ConditionForm::Task {
                step,
                statuses: strings(&task.value)?,
            }
        } else {
            ConditionForm::Assert {
                step,
                assertion: build_assertion(
                    &entry(entries, "assert")?.value,
                    &pointer(field, "assert"),
                )?,
            }
        }
    };
    Some(Condition {
        form,
        span: node.span,
        field: field.to_owned(),
    })
}

fn build_assertion(node: &Node, field: &str) -> Option<Assertion> {
    let entries = mapping(node)?;
    let string = |key: &str| {
        entry(entries, key)
            .and_then(|found| text(&found.value))
            .map(str::to_owned)
    };
    let bound = |key: &str| match entry(entries, key) {
        Some(found) => number(&found.value)
            .and_then(|value| u64::try_from(value).ok())
            .map(Some),
        None => Some(None),
    };
    Some(Assertion {
        check: string("check")?,
        path: string("path")?,
        value: entry(entries, "value").map(|found| found.value.to_json()),
        min: bound("min")?,
        max: bound("max")?,
        pattern: string("pattern"),
        span: node.span,
        field: field.to_owned(),
    })
}

/// The flow block's value as the canonical form takes it: as written, with the `name` hint
/// removed from every child reference, each `command` and `flow` mapping of a step or service
/// (`spec/format/digests.md`, canonical form, version 2).
pub(crate) fn canonical_value(root: &Node) -> JsonValue {
    let mut value = root.to_json();
    if let Some(steps) = value.get_mut("steps").and_then(JsonValue::as_array_mut) {
        for step in steps {
            strip_hints(step);
            if let Some(inner) = step.get_mut("steps").and_then(JsonValue::as_array_mut) {
                inner.iter_mut().for_each(strip_hints);
            }
            if let Some(services) = step.get_mut("services").and_then(JsonValue::as_array_mut) {
                services.iter_mut().for_each(strip_hints);
            }
        }
    }
    value
}

fn strip_hints(step: &mut JsonValue) {
    for key in ["command", "flow"] {
        if let Some(child) = step.get_mut(key).and_then(JsonValue::as_object_mut) {
            child.remove("name");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_pointers_follow_their_patterns() {
        assert!(is_step_id("a"));
        assert!(is_step_id(&format!("a{}", "b".repeat(31))));
        assert!(!is_step_id(&format!("a{}", "b".repeat(32))));
        assert!(!is_step_id("A"));
        assert!(!is_step_id("_a"));
        assert!(!is_step_id(""));
        assert!(is_pointer(""));
        assert!(is_pointer("/a/~0/~1"));
        assert!(is_pointer("/"));
        assert!(!is_pointer("a"));
        assert!(!is_pointer("/~2"));
        assert!(!is_pointer("/~"));
    }

    /// The run states, statuses and checks the block names belong to other areas; each list here
    /// is the one their schemas state.
    #[test]
    fn the_lists_other_areas_own_match_their_schemas() {
        use overcoil_fixtures::{enum_matches, spec_json};
        let strings = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let operations = spec_json("protocol/operations.schema.json").unwrap();
        enum_matches(
            &strings(RUN_STATES),
            &operations["$defs"]["run_state"]["enum"],
        )
        .unwrap();
        let result = spec_json("results/result.schema.json").unwrap();
        enum_matches(&strings(TASK_STATUSES), &result["$defs"]["status"]["enum"]).unwrap();
        let example = spec_json("results/example.schema.json").unwrap();
        enum_matches(
            &strings(CHECKS),
            &example["$defs"]["assertion"]["properties"]["check"]["enum"],
        )
        .unwrap();
        let flow = spec_json("format/flow.schema.json").unwrap();
        let retry = &flow["$defs"]["step_members"]["properties"]["retry"]["properties"];
        enum_matches(&strings(RETRY_STATES), &retry["states"]["items"]["enum"]).unwrap();
        let frontmatter = spec_json("format/frontmatter-2.schema.json").unwrap();
        enum_matches(
            &strings(RESERVED_PARAMETER_NAMES_2),
            &frontmatter["$defs"]["parameter"]["properties"]["name"]["not"]["enum"],
        )
        .unwrap();
    }
}
