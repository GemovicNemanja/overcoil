//! A saved example case's `example.json`: `spec/results/example.schema.json` for version 1 and
//! `example-2.schema.json` for version 2, which adds `json` values and a flow case's stubs.
//!
//! Read, the members a case leaves out take the schema's defaults; serialized, every member is
//! present, which is the normalized case `spec/results/examples.md` describes. [`read`] runs
//! every stage of that document over the bytes of one `example.json`; [`read_inputs`] runs
//! every stage but Stubs and Verifier, against the command's declarations alone, which
//! is what an offline `check` can run; [`parse`] runs the stages that need only the file.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use overcoil_format::v2::{self, Kind, Person, StepBody, ValueSchema};
use overcoil_format::{Parameter, PathKind, Pattern, Severity, string_enum};

use crate::bind;
use crate::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};
use crate::json::{self, Node};
use crate::result::{Deliverable, Link, ResultStatus};
use crate::values;
use crate::verify;

/// The first example format version, carried in `overcoil_example`.
pub const EXAMPLE_VERSION: u32 = 1;

/// The version that adds `json` values and a flow case's stubs.
pub const EXAMPLE_VERSION_2: u32 = 2;

/// A value a case supplies for one parameter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
    /// A version 2 case's array or object, the value of a `json` parameter written as itself.
    Json(Value),
}

impl ParamValue {
    /// The value as JSON, which a version 2 declaration judges.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Text(text) => Value::String(text.clone()),
            Self::Integer(n) => Value::from(*n),
            Self::Boolean(b) => Value::Bool(*b),
            Self::Json(value) => value.clone(),
        }
    }
}

/// The repetition count's default.
const fn one() -> u32 {
    1
}

/// One saved example case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Example {
    pub overcoil_example: u32,
    /// One value per parameter the case supplies. A parameter left out takes its declared default.
    #[serde(default)]
    pub params: BTreeMap<String, ParamValue>,
    /// A version 2 case's stubs, by step or service name: how each run of it ends in place of
    /// running it. None in a version 1 case, which has no such member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<BTreeMap<String, StepStub>>,
    /// Assertions the engine evaluates after the run.
    #[serde(default)]
    pub expect: Vec<Assertion>,
    /// The command ID of an approved command that checks what an assertion can't.
    #[serde(default)]
    pub verifier: Option<String>,
    /// How many times the case runs.
    #[serde(default = "one")]
    pub repeat: u32,
}

impl Example {
    /// The stub of a step or service, when the case has one.
    pub fn stub(&self, step: &str) -> Option<&StepStub> {
        self.steps.as_ref()?.get(step)
    }
}

string_enum! {
    /// The state a stubbed run ends in: one a process reaches by itself or by its timeout.
    pub enum StubRunState {
        Succeeded = "succeeded",
        Failed = "failed",
        TimedOut = "timed_out",
    }
}

const fn succeeded() -> StubRunState {
    StubRunState::Succeeded
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde's default for a member that may also be null"
)]
const fn complete() -> Option<ResultStatus> {
    Some(ResultStatus::Complete)
}

/// How one run of a step ends in a flow case, with what it reports. Every member has a default,
/// so an empty stub is a run that succeeded, reported a complete task and nothing else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stub {
    #[serde(default = "succeeded")]
    pub run_state: StubRunState,
    /// The routine's task status; null for a run that left no result.
    #[serde(default = "complete")]
    pub task_status: Option<ResultStatus>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub links: Vec<Link>,
    /// Paths relative to the case folder.
    #[serde(default)]
    pub deliverables: Vec<Deliverable>,
    /// The outputs the run reports; null for none.
    #[serde(default)]
    pub outputs: Value,
    /// A service's readiness value; null for a service that never becomes ready.
    #[serde(default)]
    pub ready: Option<Map<String, Value>>,
}

/// One stub for every run of a step, or, for a step that fans out, a stub per run in item order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StepStub {
    Items { items: Vec<Stub> },
    One(Stub),
}

impl StepStub {
    /// The stub of the run at `index` in item order; none past the end of a list.
    pub fn run(&self, index: usize) -> Option<&Stub> {
        match self {
            Self::One(stub) => Some(stub),
            Self::Items { items } => items.get(index),
        }
    }
}

string_enum! {
    /// What an assertion checks at its path.
    pub enum AssertionCheck {
        Exists = "exists",
        Equals = "equals",
        NotEquals = "not_equals",
        Contains = "contains",
        Count = "count",
        Matches = "matches",
    }
}

/// One assertion against a run's result file or one of its JSON artifacts. The members a check
/// uses depend on `check`, as the schema states.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub check: AssertionCheck,
    /// An RFC 6901 JSON Pointer into the document. The empty string is the whole document.
    pub path: String,
    /// A JSON file under the run's artifact directory. Absent means the run's result file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u64>,
    /// The `format` area's pattern syntax, matching the whole string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// The largest `example.json` a case may hold.
pub const MAX_EXAMPLE_BYTES: usize = 1_048_576;

/// The file every case folder holds.
pub const CASE_FILE: &str = "example.json";

/// The deepest an `example.json` may nest.
pub const MAX_EXAMPLE_DEPTH: usize = 64;

/// The most parameter values a case supplies.
pub const MAX_PARAMS: usize = 64;

/// The longest text value a version 1 case supplies, in characters.
pub const MAX_PARAM_TEXT: usize = 65_536;

/// The longest string a version 2 case supplies, in characters: as long as a `json`
/// parameter's string form may be.
pub const MAX_PARAM_TEXT_2: usize = 1_048_576;

/// The most stubs a flow case holds.
pub const MAX_STUBS: usize = 64;

/// The most stubs a list of a step that fans out holds.
pub const MAX_STUB_ITEMS: usize = 1000;

/// The longest summary a stub reports, in characters.
pub const MAX_STUB_SUMMARY: usize = 4096;

/// The most links and deliverables a stub reports.
pub const MAX_STUB_LINKS: usize = 16;
pub const MAX_STUB_DELIVERABLES: usize = 64;

/// The most assertions a case holds.
pub const MAX_ASSERTIONS: usize = 256;

/// The largest repetition count a case may ask for.
pub const MAX_REPEAT: i64 = 20;

/// The longest assertion target and artifact path, in characters.
pub const MAX_ASSERTION_PATH: usize = 1024;

/// The longest `matches` pattern, in characters.
pub const MAX_ASSERTION_PATTERN: usize = 256;

/// The parameter names a verifier may not declare, because the runtime binds `OC_VERIFY_*`
/// for its run (`spec/results/run-directories.md`).
pub const VERIFIER_RESERVED: [&str; 3] =
    ["verify_result", "verify_artifact_dir", "verify_case_dir"];

/// What the command a case belongs to declares.
#[derive(Clone, Copy)]
pub enum Declarations<'a> {
    /// A version 1 command's parameters.
    Version1(&'a [Parameter]),
    /// A version 2 file: a flow, a work command or a service.
    Version2(&'a v2::Command),
}

/// The command a case belongs to, as the Inputs, Stubs and Verifier stages read it.
pub struct CaseCommand<'a> {
    pub command_id: &'a str,
    pub declarations: Declarations<'a>,
}

/// What a flow's child declares that a stub of its run is checked against.
#[derive(Debug, Clone, PartialEq)]
pub struct StubChild {
    /// The child's outputs: a work command's or service's declaration, or a sub-flow's outputs
    /// type.
    pub outputs: ChildOutputs,
    /// A service's `ready`; none for any other child.
    pub ready: Option<ValueSchema>,
}

/// The outputs a child's run can report.
#[derive(Debug, Clone, PartialEq)]
pub enum ChildOutputs {
    /// The child declares none, so a stub of its run reports none.
    None,
    Schema(ValueSchema),
    /// No type is known for them, so no value a stub gives can be checked against one.
    Unknown,
}

/// What the command a case names as its verifier declares.
#[derive(Debug, Clone, PartialEq)]
pub enum VerifierDeclarations {
    /// A version 1 command's parameters.
    Version1(Vec<Parameter>),
    /// A version 2 file: a work command, a service or a flow.
    Version2(Box<v2::Command>),
}

impl VerifierDeclarations {
    /// Whether a command that declares this can be used as a verifier, apart from its
    /// admission, which the runtime checks when a verification is requested, and from being
    /// the command the case belongs to (`spec/results/examples.md`, Verifiers).
    pub fn usable(&self) -> bool {
        match self {
            Self::Version1(params) => verifier_declarations_usable(params),
            Self::Version2(command) => verifier_version_2_usable(command),
        }
    }
}

/// What the Inputs, Stubs and Verifier stages need to know besides the file.
pub struct CaseContext<'a> {
    pub command: CaseCommand<'a>,
    /// Whether the case folder holds an entry at a path relative to it, already resolved
    /// lexically, of the kind a declaration asks for (any kind when none).
    pub holds: &'a dyn Fn(&str, Option<PathKind>) -> bool,
    /// What the command a case names as its verifier declares, or none when no one valid file
    /// holds that ID.
    pub verifier: &'a dyn Fn(&str) -> Option<VerifierDeclarations>,
    /// What the child a flow's step or service names by ID declares, or none when no one file
    /// holds it.
    pub child: &'a dyn Fn(&str) -> Option<StubChild>,
}

/// What reading one `example.json` found: the normalized case when no stage reported an error,
/// and the diagnostics either way.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseReading {
    pub example: Option<Example>,
    pub diagnostics: Vec<ResultsDiagnostic>,
}

impl CaseReading {
    pub fn is_valid(&self) -> bool {
        self.example.is_some()
    }

    fn of(example: Example, diagnostics: Vec<ResultsDiagnostic>) -> Self {
        Self {
            example: diagnostics.is_empty().then_some(example),
            diagnostics,
        }
    }
}

/// The stages of `spec/results/examples.md` that need only the file: Size to Shape.
pub fn parse(bytes: &[u8]) -> CaseReading {
    match parse_nodes(bytes) {
        Ok((example, _)) => CaseReading {
            example: Some(example),
            diagnostics: Vec::new(),
        },
        Err(diagnostics) => CaseReading {
            example: None,
            diagnostics,
        },
    }
}

/// Every stage of `spec/results/examples.md`: the file's, then Inputs, Stubs and Verifier
/// against the command the case belongs to.
pub fn read(bytes: &[u8], context: &CaseContext<'_>) -> CaseReading {
    let (example, written) = match parse_nodes(bytes) {
        Ok(parsed) => parsed,
        Err(diagnostics) => {
            return CaseReading {
                example: None,
                diagnostics,
            };
        }
    };
    let mut diagnostics = inputs(
        &example,
        &written,
        context.command.declarations,
        context.holds,
    );
    if diagnostics.is_empty()
        && let Declarations::Version2(command) = context.command.declarations
        && let v2::Run::Flow(block) = &command.run
    {
        diagnostics = stubs(&written, &block.graph, context.child);
    }
    if diagnostics.is_empty()
        && let Some(verifier) = &example.verifier
        && !verifier_usable(verifier, context)
    {
        diagnostics.push(error(
            ResultsDiagnosticCode::ExampleVerifierUnusable,
            Some("/verifier".to_owned()),
        ));
    }
    CaseReading::of(example, diagnostics)
}

/// Every stage but Stubs and Verifier: the file's, then Inputs against the declarations of the
/// command the case belongs to. This is what a reader with the command file but no catalogue
/// can run, since only the catalogue says what a flow's children and the command a case names
/// as its verifier declare.
pub fn read_inputs(
    bytes: &[u8],
    declarations: Declarations<'_>,
    holds: &dyn Fn(&str, Option<PathKind>) -> bool,
) -> CaseReading {
    match parse_nodes(bytes) {
        Ok((example, written)) => {
            let diagnostics = inputs(&example, &written, declarations, holds);
            CaseReading::of(example, diagnostics)
        }
        Err(diagnostics) => CaseReading {
            example: None,
            diagnostics,
        },
    }
}

/// Whether a path is a directory reached without following a link.
pub fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

/// Whether a path is a regular file reached without following a link.
pub fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
}

/// Whether a case folder on disk holds an entry at a relative path already resolved lexically,
/// of the kind a declaration asks for, reached without following a link: the `holds` a case
/// folder on disk answers with.
pub fn holds_on_disk(case: &Path, relative: &str, kind: Option<PathKind>) -> bool {
    let mut path = case.to_path_buf();
    for segment in relative.split('/').filter(|s| !s.is_empty()) {
        path.push(segment);
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return false;
        }
    }
    match kind {
        Some(PathKind::File) => is_real_file(&path),
        Some(PathKind::Directory) => is_real_dir(&path),
        _ => is_real_file(&path) || is_real_dir(&path),
    }
}

/// Whether a name is a case name: 1 to 64 lowercase letters, digits and hyphens, not starting
/// with a hyphen (`spec/protocol/operations.schema.json`, `case_name`).
pub fn is_case_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A case path resolved lexically against the case folder: `.` and empty segments dropped and
/// `..` taking one segment back. Absolute paths and paths that leave the folder have none. The
/// empty string names the folder itself.
pub fn resolve_case_path(value: &str) -> Option<String> {
    if value.starts_with('/') {
        return None;
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in value.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/"))
}

/// A case path value resolved against the case folder, as a run binds it.
fn in_case_folder(text: &str, case_folder: &Path) -> String {
    let relative = resolve_case_path(text).unwrap_or_default();
    let path = if relative.is_empty() {
        case_folder.to_path_buf()
    } else {
        case_folder.join(relative)
    };
    path.to_string_lossy().into_owned()
}

/// The case's values as the binding reads them, with each path value resolved against the case
/// folder. The case must have read valid against the same declarations.
pub fn case_values(
    example: &Example,
    params: &[Parameter],
    case_folder: &Path,
) -> BTreeMap<String, bind::Value> {
    example
        .params
        .iter()
        .map(|(name, value)| {
            let is_path = params
                .iter()
                .any(|param| param.name() == name && matches!(param, Parameter::Path { .. }));
            let value = match value {
                ParamValue::Text(text) if is_path => {
                    bind::Value::Text(in_case_folder(text, case_folder))
                }
                ParamValue::Text(text) => bind::Value::Text(text.clone()),
                ParamValue::Integer(n) => bind::Value::Integer(*n),
                ParamValue::Boolean(b) => bind::Value::Boolean(*b),
                ParamValue::Json(value) => bind::Value::Json(value.clone()),
            };
            (name.clone(), value)
        })
        .collect()
}

/// The case's values as a version 2 command binds them, each as JSON, with each `path` value
/// resolved against the case folder. The case must have read valid against the same
/// declarations.
pub fn case_values_version_2(
    example: &Example,
    params: &[v2::Parameter],
    case_folder: &Path,
) -> BTreeMap<String, Value> {
    example
        .params
        .iter()
        .map(|(name, value)| {
            let is_path = params
                .iter()
                .any(|param| param.name() == name && matches!(param, v2::Parameter::Path { .. }));
            let value = match value {
                ParamValue::Text(text) if is_path => {
                    Value::String(in_case_folder(text, case_folder))
                }
                other => other.to_json(),
            };
            (name.clone(), value)
        })
        .collect()
}

/// Whether a command with these declarations can be named as a verifier by a case of
/// `command_id` (`spec/results/examples.md`, Verifiers), apart from its admission, which the
/// runtime checks when a verification is requested.
pub fn verifier_declarations_usable(params: &[Parameter]) -> bool {
    params
        .iter()
        .all(|param| !bind::is_sensitive(param) && !VERIFIER_RESERVED.contains(&param.name()))
        && bind::bind(params, &BTreeMap::new()).is_ok()
}

/// Whether a version 2 file can be named as a verifier (`spec/results/examples.md`, Verifiers),
/// apart from its admission and from being the command the case belongs to: a work command
/// whose every parameter binds with no value given and none is sensitive, that declares none of
/// the names the verifier bindings take, and that a verification can bind `dry_run` to `true`
/// for, as a verifier run binds it. A flow and a service are never one: neither runs as a run of
/// its own a verification can request.
pub fn verifier_version_2_usable(command: &v2::Command) -> bool {
    if command.kind != Kind::Work {
        return false;
    }
    let params = command.frontmatter.params.clone().unwrap_or_default();
    params.iter().all(|param| {
        !bind::is_sensitive_version_2(param) && !VERIFIER_RESERVED.contains(&param.name())
    }) && bind::bind_version_2(&params, &BTreeMap::new()).is_ok()
        && verify::dry_run(command.frontmatter.effects, &params, None).is_ok()
}

fn verifier_usable(verifier: &str, context: &CaseContext<'_>) -> bool {
    if verifier == context.command.command_id {
        return false;
    }
    (context.verifier)(verifier).is_some_and(|declared| declared.usable())
}

/// The Inputs stage, row by row as `spec/results/examples.md` lists them, the first row that
/// finds an error ending it: the case suits its command's kind, a flow case's stubs name what
/// can run, its values bind against the command's declarations, and a verification of a version
/// 2 command can bind `dry_run` to `true`.
fn inputs(
    example: &Example,
    written: &Written,
    declarations: Declarations<'_>,
    holds: &dyn Fn(&str, Option<PathKind>) -> bool,
) -> Vec<ResultsDiagnostic> {
    let kind = kind_mismatches(example, written, declarations);
    if !kind.is_empty() {
        return kind;
    }
    let command = match declarations {
        Declarations::Version1(params) => return values_version_1(example, written, params, holds),
        Declarations::Version2(command) => command,
    };
    if let v2::Run::Flow(block) = &command.run {
        let names = stub_names(written, &block.graph);
        if !names.is_empty() {
            return names;
        }
    }
    let params = command.frontmatter.params.clone().unwrap_or_default();
    let values = values_version_2(example, written, &params, holds);
    if !values.is_empty() {
        return values;
    }
    match verify::dry_run(
        command.frontmatter.effects,
        &params,
        example
            .params
            .get(verify::DRY_RUN)
            .map(ParamValue::to_json)
            .as_ref(),
    ) {
        Ok(_) => Vec::new(),
        Err(diagnostic) => vec![diagnostic],
    }
}

/// `example_kind_mismatch` for each member that doesn't suit the command's kind, in the order
/// the file writes them, or once with no field when the case's version doesn't.
fn kind_mismatches(
    example: &Example,
    written: &Written,
    declarations: Declarations<'_>,
) -> Vec<ResultsDiagnostic> {
    let mismatch = |field: Option<String>| error(ResultsDiagnosticCode::ExampleKindMismatch, field);
    let is_flow =
        matches!(declarations, Declarations::Version2(command) if command.kind == Kind::Flow);
    if !is_flow {
        return if example
            .steps
            .as_ref()
            .is_some_and(|steps| !steps.is_empty())
        {
            vec![mismatch(Some("/steps".to_owned()))]
        } else {
            Vec::new()
        };
    }
    if example.overcoil_example != EXAMPLE_VERSION_2 {
        return vec![mismatch(None)];
    }
    let mut found = Vec::new();
    for member in &written.members {
        match member.as_str() {
            "expect" => {
                for (index, assertion) in example.expect.iter().enumerate() {
                    if assertion.artifact.is_some() {
                        found.push(mismatch(Some(format!("/expect/{index}/artifact"))));
                    }
                }
            }
            "verifier" if example.verifier.is_some() => {
                found.push(mismatch(Some("/verifier".to_owned())));
            }
            "repeat" if example.repeat != 1 => found.push(mismatch(Some("/repeat".to_owned()))),
            _ => {}
        }
    }
    found
}

/// A step or service of a flow block that a stub can name.
enum Stubbed<'a> {
    Step(&'a v2::FlowStep),
    Service(&'a v2::FlowService),
}

impl Stubbed<'_> {
    /// The ID of the child whose run the flow requests; none for a scope.
    fn child(&self) -> Option<&str> {
        match self {
            Self::Step(step) => match &step.body {
                StepBody::Command(child) | StepBody::Flow(child) => Some(&child.id),
                StepBody::Scope(_) => None,
            },
            Self::Service(service) => Some(&service.command.id),
        }
    }

    /// Whether the flow can request its child's run: a call step or a service, but not a scope,
    /// an offering step or a detached step, whose child the flow never runs.
    fn runs(&self) -> bool {
        match self {
            Self::Step(step) => {
                self.child().is_some()
                    && step.person != Some(Person::Offer)
                    && step.detach.is_none()
            }
            Self::Service(_) => true,
        }
    }

    /// Whether it may go without a stub: a waiting step, whose wait ends without one.
    fn may_go_without(&self) -> bool {
        matches!(self, Self::Step(step) if step.person == Some(Person::Wait))
    }
}

/// Every step and service of a flow block in written order: each top-level step, and for a
/// scope its services and then its inner steps.
fn stubbable(graph: &v2::FlowGraph) -> Vec<(&str, Stubbed<'_>)> {
    let mut all = Vec::new();
    for step in &graph.steps {
        all.push((step.id.name.as_str(), Stubbed::Step(step)));
        if let StepBody::Scope(scope) = &step.body {
            for service in &scope.services {
                all.push((service.id.name.as_str(), Stubbed::Service(service)));
            }
            for inner in &scope.steps {
                all.push((inner.id.name.as_str(), Stubbed::Step(inner)));
            }
        }
    }
    all
}

/// `example_stub_unknown` at each stub that names no step or service the flow can run, in the
/// order the file writes them, then `example_stub_missing` for each that can run and has none,
/// but a waiting step, in written order.
fn stub_names(written: &Written, graph: &v2::FlowGraph) -> Vec<ResultsDiagnostic> {
    let all = stubbable(graph);
    let at = |name: &str| Some(json::child("/steps", name));
    let mut found = Vec::new();
    for (name, _) in &written.steps {
        if !all
            .iter()
            .any(|(declared, stubbed)| declared == name && stubbed.runs())
        {
            found.push(error(ResultsDiagnosticCode::ExampleStubUnknown, at(name)));
        }
    }
    for (name, stubbed) in &all {
        if stubbed.runs()
            && !stubbed.may_go_without()
            && !written.steps.iter().any(|(stubbed, _)| stubbed == name)
        {
            found.push(error(ResultsDiagnosticCode::ExampleStubMissing, at(name)));
        }
    }
    found
}

/// The Stubs stage: each stub against what its step's child declares, in the order the file
/// writes them, `example_stub_invalid` at the first value of each that doesn't fit.
fn stubs(
    written: &Written,
    graph: &v2::FlowGraph,
    child: &dyn Fn(&str) -> Option<StubChild>,
) -> Vec<ResultsDiagnostic> {
    let all = stubbable(graph);
    let mut found = Vec::new();
    for (name, node) in &written.steps {
        let at = json::child("/steps", name);
        let Some((_, stubbed)) = all.iter().find(|(declared, _)| declared == name) else {
            continue;
        };
        let declared = stubbed.child().and_then(child);
        let is_service = matches!(stubbed, Stubbed::Service(_));
        let runs: Vec<(String, &Node)> = match member(node, "items") {
            Some(Node::Array(items)) => items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    (
                        json::child(&json::child(&at, "items"), &index.to_string()),
                        item,
                    )
                })
                .collect(),
            _ => vec![(at.clone(), node)],
        };
        for (run_at, run) in runs {
            let invalid = match &declared {
                None => Some(run_at.clone()),
                Some(declared) => stub_invalid(run, &run_at, declared, is_service),
            };
            if let Some(field) = invalid {
                found.push(error(
                    ResultsDiagnosticCode::ExampleStubInvalid,
                    Some(field),
                ));
            }
        }
    }
    found
}

/// The member `name` of an object node.
fn member<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    match node {
        Node::Object(members) => members
            .iter()
            .find(|(member, _)| member == name)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// The pointer of the first value of one run's stub that its child's declarations don't take:
/// its outputs, its readiness value and its deliverables' paths, in the order the stub writes
/// them.
fn stub_invalid(stub: &Node, at: &str, declared: &StubChild, is_service: bool) -> Option<String> {
    let Node::Object(members) = stub else {
        return Some(at.to_owned());
    };
    for (name, value) in members {
        let here = json::child(at, name);
        let first = match (name.as_str(), value) {
            ("outputs" | "ready", Node::Null) => None,
            ("outputs", _) => match &declared.outputs {
                ChildOutputs::Schema(schema) => values::first_invalid(schema, value, &here),
                ChildOutputs::None | ChildOutputs::Unknown => Some(here),
            },
            ("ready", _) => match (&declared.ready, is_service) {
                (Some(schema), true) => values::first_invalid(schema, value, &here),
                _ => Some(here),
            },
            ("deliverables", Node::Array(items)) => {
                items
                    .iter()
                    .enumerate()
                    .find_map(|(index, item)| match member(item, "path") {
                        Some(Node::String(path)) if resolve_case_path(path).is_none() => {
                            Some(json::child(&json::child(&here, &index.to_string()), "path"))
                        }
                        _ => None,
                    })
            }
            _ => None,
        };
        if first.is_some() {
            return first;
        }
    }
    None
}

/// The values a case gives a version 1 command: each supplied value in the order the file
/// writes them, then, when they all passed, each parameter left without a value or a default.
fn values_version_1(
    example: &Example,
    written: &Written,
    params: &[Parameter],
    holds: &dyn Fn(&str, Option<PathKind>) -> bool,
) -> Vec<ResultsDiagnostic> {
    let mut diagnostics = Vec::new();
    for name in &written.params {
        let at = Some(json::child("/params", name));
        let Some(param) = params.iter().find(|param| param.name() == name) else {
            diagnostics.push(error(ResultsDiagnosticCode::ExampleParamUnknown, at));
            continue;
        };
        if bind::is_sensitive(param) {
            diagnostics.push(error(ResultsDiagnosticCode::ExampleParamSensitive, at));
            continue;
        }
        let Some(value) = example.params.get(name) else {
            continue;
        };
        let supplied = match value {
            ParamValue::Text(text) => bind::Value::Text(text.clone()),
            ParamValue::Integer(n) => bind::Value::Integer(*n),
            ParamValue::Boolean(b) => bind::Value::Boolean(*b),
            ParamValue::Json(value) => bind::Value::Json(value.clone()),
        };
        let single = BTreeMap::from([(name.clone(), supplied)]);
        if bind::bind(std::slice::from_ref(param), &single).is_err() {
            diagnostics.push(error(ResultsDiagnosticCode::ExampleParamInvalid, at));
            continue;
        }
        if let (
            Parameter::Path {
                must_exist, kind, ..
            },
            ParamValue::Text(text),
        ) = (param, value)
            && let Some(found) = path_in_case(text, must_exist.unwrap_or(false), *kind, holds)
        {
            diagnostics.push(error(found, at));
        }
    }
    // A missing parameter is reported only once every supplied value passed, so a misspelled
    // name is one diagnostic rather than two.
    if !diagnostics.is_empty() {
        return diagnostics;
    }
    for param in params {
        if !example.params.contains_key(param.name()) && bind::default_of(param).is_none() {
            diagnostics.push(error(
                ResultsDiagnosticCode::ExampleParamMissing,
                Some(json::child("/params", param.name())),
            ));
        }
    }
    diagnostics
}

/// The values a case gives a version 2 command, by the same rules as [`values_version_1`], each
/// value judged as itself against its declaration.
fn values_version_2(
    example: &Example,
    written: &Written,
    params: &[v2::Parameter],
    holds: &dyn Fn(&str, Option<PathKind>) -> bool,
) -> Vec<ResultsDiagnostic> {
    let mut diagnostics = Vec::new();
    for name in &written.params {
        let at = Some(json::child("/params", name));
        let Some(param) = params.iter().find(|param| param.name() == name) else {
            diagnostics.push(error(ResultsDiagnosticCode::ExampleParamUnknown, at));
            continue;
        };
        if bind::is_sensitive_version_2(param) {
            diagnostics.push(error(ResultsDiagnosticCode::ExampleParamSensitive, at));
            continue;
        }
        let Some(value) = example.params.get(name) else {
            continue;
        };
        if !param.accepts(&value.to_json()) {
            diagnostics.push(error(ResultsDiagnosticCode::ExampleParamInvalid, at));
            continue;
        }
        if let (
            v2::Parameter::Path {
                must_exist, kind, ..
            },
            ParamValue::Text(text),
        ) = (param, value)
            && let Some(found) = path_in_case(text, must_exist.unwrap_or(false), *kind, holds)
        {
            diagnostics.push(error(found, at));
        }
    }
    if !diagnostics.is_empty() {
        return diagnostics;
    }
    for param in params {
        if !example.params.contains_key(param.name()) && bind::default_of_version_2(param).is_none()
        {
            diagnostics.push(error(
                ResultsDiagnosticCode::ExampleParamMissing,
                Some(json::child("/params", param.name())),
            ));
        }
    }
    diagnostics
}

/// What a `path` value breaks: it leaves the case folder, or names nothing there that its
/// declaration requires.
fn path_in_case(
    text: &str,
    must_exist: bool,
    kind: Option<PathKind>,
    holds: &dyn Fn(&str, Option<PathKind>) -> bool,
) -> Option<ResultsDiagnosticCode> {
    let Some(relative) = resolve_case_path(text) else {
        return Some(ResultsDiagnosticCode::ExamplePathOutsideCase);
    };
    (must_exist && !holds(&relative, kind)).then_some(ResultsDiagnosticCode::ExampleFileMissing)
}

fn error(code: ResultsDiagnosticCode, field: Option<String>) -> ResultsDiagnostic {
    ResultsDiagnostic {
        code,
        severity: Severity::Error,
        field,
        message: Some(code.message().to_owned()),
    }
}

/// What the later stages read of the file as written: its top-level member names, its parameter
/// names and its stubs, each in the order the file writes them.
#[derive(Debug, Default)]
struct Written {
    members: Vec<String>,
    params: Vec<String>,
    steps: Vec<(String, Node)>,
}

/// Size to Shape.
fn parse_nodes(bytes: &[u8]) -> Result<(Example, Written), Vec<ResultsDiagnostic>> {
    let fail = |code| Err(vec![error(code, None)]);
    if bytes.len() > MAX_EXAMPLE_BYTES {
        return fail(ResultsDiagnosticCode::ExampleTooLarge);
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return fail(ResultsDiagnosticCode::ExampleEncodingInvalid);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return fail(ResultsDiagnosticCode::ExampleEncodingInvalid);
    };
    let Ok(Node::Object(members)) = json::parse(text, MAX_EXAMPLE_DEPTH) else {
        return fail(ResultsDiagnosticCode::ExampleJsonInvalid);
    };
    if members.iter().any(|(_, value)| json::too_deep(value)) {
        return fail(ResultsDiagnosticCode::ExampleJsonInvalid);
    }
    let mut numbers = Vec::new();
    for (name, value) in &members {
        json::unsupported_numbers(value, &json::child("", name), &mut numbers);
    }
    if !numbers.is_empty() {
        return Err(numbers
            .into_iter()
            .map(|at| error(ResultsDiagnosticCode::ExampleNumberUnsupported, Some(at)))
            .collect());
    }
    let version = match members.iter().find(|(name, _)| name == "overcoil_example") {
        None => return fail(ResultsDiagnosticCode::ExampleVersionMissing),
        Some((_, Node::Number(Some(version))))
            if [EXAMPLE_VERSION, EXAMPLE_VERSION_2]
                .iter()
                .any(|known| i64::from(*known) == *version) =>
        {
            u32::try_from(*version).unwrap_or(EXAMPLE_VERSION)
        }
        Some(_) => {
            return Err(vec![error(
                ResultsDiagnosticCode::ExampleVersionUnsupported,
                Some("/overcoil_example".to_owned()),
            )]);
        }
    };
    let mut shape = Shape {
        version,
        diagnostics: Vec::new(),
    };
    let (value, written) = shape.file(&members);
    if !shape.diagnostics.is_empty() {
        return Err(shape.diagnostics);
    }
    let example: Example = serde_json::from_value(value)
        .map_err(|_| vec![error(ResultsDiagnosticCode::ExampleJsonInvalid, None)])?;
    if example.expect.is_empty() && example.verifier.is_none() {
        return Err(vec![error(
            ResultsDiagnosticCode::ExampleAssertionConflict,
            None,
        )]);
    }
    Ok((example, written))
}

/// Whether `text` is an RFC 6901 JSON Pointer: empty, or segments each after a `/` in which
/// every `~` is followed by `0` or `1`.
fn is_pointer(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    if !text.starts_with('/') {
        return false;
    }
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return false;
        }
    }
    true
}

/// Whether `text` names a file below the artifact directory: relative, with no empty, `.` or
/// `..` segment and no U+0000 (the schema's pattern).
fn is_artifact_path(text: &str) -> bool {
    !text.starts_with('/')
        && !text.contains('\0')
        && !text
            .split('/')
            .any(|segment| segment == "." || segment == "..")
}

fn is_command_id(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(group, length)| {
            group.len() == length
                && group
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// The members of an object a stub lists, each a string with its length bounds, and which are
/// required.
struct Record {
    members: &'static [(&'static str, usize, usize)],
    required: &'static [&'static str],
}

/// A link, as `result-2.schema.json` shapes one.
const LINK: Record = Record {
    members: &[("label", 1, 100), ("url", 1, 2048)],
    required: &["label", "url"],
};

/// A deliverable, as `result.schema.json` shapes one.
const DELIVERABLE: Record = Record {
    members: &[("path", 1, 1024), ("label", 0, 200)],
    required: &["path"],
};

/// Whether a name is a step ID: a lowercase letter, then up to 31 lowercase letters, digits and
/// underscores (`spec/format/flow.schema.json`, `step_id`).
fn is_step_id(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && name.len() <= 32
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_param_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && name.len() <= 48
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The Shape stage, in one walk over the members as written. A case is strict, so a member its
/// version doesn't define is an error, and a missing member is reported after every member its
/// object holds.
struct Shape {
    version: u32,
    diagnostics: Vec<ResultsDiagnostic>,
}

impl Shape {
    fn fail(&mut self, code: ResultsDiagnosticCode, at: String) {
        self.diagnostics.push(error(code, Some(at)));
    }

    fn text(&mut self, node: &Node, at: &str, min: usize, max: usize) -> Option<String> {
        let Node::String(text) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        let length = text.chars().count();
        if length < min || length > max {
            self.fail(ResultsDiagnosticCode::ExampleValueLength, at.to_owned());
            return None;
        }
        Some(text.clone())
    }

    fn file(&mut self, members: &[(String, Node)]) -> (Value, Written) {
        let mut out = serde_json::Map::new();
        out.insert("overcoil_example".to_owned(), Value::from(self.version));
        if self.version == EXAMPLE_VERSION_2 {
            out.insert("steps".to_owned(), Value::Object(Map::new()));
        }
        let mut written = Written::default();
        for (name, value) in members {
            let at = json::child("", name);
            written.members.push(name.clone());
            match name.as_str() {
                "overcoil_example" => {}
                "params" => {
                    if let Some(params) = self.params(value, &at, &mut written.params) {
                        out.insert(name.clone(), params);
                    }
                }
                "steps" if self.version == EXAMPLE_VERSION_2 => {
                    if let Some(steps) = self.steps(value, &at, &mut written.steps) {
                        out.insert(name.clone(), steps);
                    }
                }
                "expect" => {
                    let Node::Array(items) = value else {
                        self.fail(ResultsDiagnosticCode::ExampleFieldType, at);
                        continue;
                    };
                    if items.len() > MAX_ASSERTIONS {
                        self.fail(ResultsDiagnosticCode::ExampleItemCount, at);
                        continue;
                    }
                    let checked: Vec<Value> = items
                        .iter()
                        .enumerate()
                        .filter_map(|(index, item)| {
                            self.assertion(item, &json::child(&at, &index.to_string()))
                        })
                        .collect();
                    out.insert(name.clone(), Value::Array(checked));
                }
                "verifier" => match value {
                    Node::Null => {
                        out.insert(name.clone(), Value::Null);
                    }
                    Node::String(id) if is_command_id(id) => {
                        out.insert(name.clone(), Value::String(id.clone()));
                    }
                    Node::String(_) => self.fail(ResultsDiagnosticCode::ExampleValueFormat, at),
                    _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, at),
                },
                "repeat" => match value {
                    Node::Number(Some(n)) if (1..=MAX_REPEAT).contains(n) => {
                        out.insert(name.clone(), Value::from(*n));
                    }
                    Node::Number(Some(_)) => {
                        self.fail(ResultsDiagnosticCode::ExampleValueRange, at);
                    }
                    _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, at),
                },
                _ => self.fail(ResultsDiagnosticCode::ExampleFieldUnknown, at),
            }
        }
        (Value::Object(out), written)
    }

    fn params(&mut self, node: &Node, at: &str, order: &mut Vec<String>) -> Option<Value> {
        let Node::Object(members) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        if members.len() > MAX_PARAMS {
            self.fail(ResultsDiagnosticCode::ExampleItemCount, at.to_owned());
            return None;
        }
        let max_text = if self.version == EXAMPLE_VERSION_2 {
            MAX_PARAM_TEXT_2
        } else {
            MAX_PARAM_TEXT
        };
        let mut out = serde_json::Map::new();
        for (name, value) in members {
            let pointer = json::child(at, name);
            if !is_param_name(name) {
                self.fail(ResultsDiagnosticCode::ExampleValueFormat, pointer);
                continue;
            }
            let checked = match value {
                Node::String(_) => self.text(value, &pointer, 0, max_text).map(Value::String),
                Node::Number(Some(n)) => Some(Value::from(*n)),
                Node::Bool(b) => Some(Value::Bool(*b)),
                Node::Array(_) | Node::Object(_) if self.version == EXAMPLE_VERSION_2 => {
                    Some(json::to_value(value))
                }
                _ => {
                    self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer);
                    None
                }
            };
            if let Some(checked) = checked {
                order.push(name.clone());
                out.insert(name.clone(), checked);
            }
        }
        Some(Value::Object(out))
    }

    /// A flow case's stubs, by step name: one stub, or `items`, a list of them.
    fn steps(&mut self, node: &Node, at: &str, written: &mut Vec<(String, Node)>) -> Option<Value> {
        let Node::Object(members) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        if members.len() > MAX_STUBS {
            self.fail(ResultsDiagnosticCode::ExampleItemCount, at.to_owned());
            return None;
        }
        let mut out = serde_json::Map::new();
        for (name, value) in members {
            let pointer = json::child(at, name);
            if !is_step_id(name) {
                self.fail(ResultsDiagnosticCode::ExampleValueFormat, pointer);
                continue;
            }
            let checked = match member(value, "items") {
                Some(_) => self.stub_list(value, &pointer),
                None => self.stub(value, &pointer),
            };
            if let Some(checked) = checked {
                written.push((name.clone(), value.clone()));
                out.insert(name.clone(), checked);
            }
        }
        Some(Value::Object(out))
    }

    fn stub_list(&mut self, node: &Node, at: &str) -> Option<Value> {
        let Node::Object(members) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        let before = self.diagnostics.len();
        let mut out = None;
        for (name, value) in members {
            let pointer = json::child(at, name);
            if name != "items" {
                self.fail(ResultsDiagnosticCode::ExampleFieldUnknown, pointer);
                continue;
            }
            let Node::Array(items) = value else {
                self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer);
                continue;
            };
            if items.is_empty() || items.len() > MAX_STUB_ITEMS {
                self.fail(ResultsDiagnosticCode::ExampleItemCount, pointer);
                continue;
            }
            let stubs: Vec<Value> = items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    self.stub(item, &json::child(&pointer, &index.to_string()))
                })
                .collect();
            out = Some(serde_json::json!({"items": stubs}));
        }
        out.filter(|_| self.diagnostics.len() == before)
    }

    /// One stub: every member is optional, and each takes the shape the result file gives it.
    fn stub(&mut self, node: &Node, at: &str) -> Option<Value> {
        let Node::Object(members) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        let before = self.diagnostics.len();
        let mut out = serde_json::Map::new();
        for (name, value) in members {
            let pointer = json::child(at, name);
            match name.as_str() {
                "run_state" => match value {
                    Node::String(text) if StubRunState::ALL.iter().any(|s| s.as_str() == text) => {
                        out.insert(name.clone(), Value::String(text.clone()));
                    }
                    Node::String(_) => {
                        self.fail(ResultsDiagnosticCode::ExampleValueNotAllowed, pointer)
                    }
                    _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer),
                },
                "task_status" => match value {
                    Node::Null => {
                        out.insert(name.clone(), Value::Null);
                    }
                    Node::String(text) if ResultStatus::ALL.iter().any(|s| s.as_str() == text) => {
                        out.insert(name.clone(), Value::String(text.clone()));
                    }
                    Node::String(_) => {
                        self.fail(ResultsDiagnosticCode::ExampleValueNotAllowed, pointer)
                    }
                    _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer),
                },
                "summary" => {
                    if let Some(text) = self.text(value, &pointer, 0, MAX_STUB_SUMMARY) {
                        out.insert(name.clone(), Value::String(text));
                    }
                }
                "links" => {
                    if let Some(links) = self.records(value, &pointer, MAX_STUB_LINKS, &LINK) {
                        out.insert(name.clone(), links);
                    }
                }
                "deliverables" => {
                    if let Some(deliverables) =
                        self.records(value, &pointer, MAX_STUB_DELIVERABLES, &DELIVERABLE)
                    {
                        out.insert(name.clone(), deliverables);
                    }
                }
                "outputs" => {
                    out.insert(name.clone(), json::to_value(value));
                }
                "ready" => match value {
                    Node::Null | Node::Object(_) => {
                        out.insert(name.clone(), json::to_value(value));
                    }
                    _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer),
                },
                _ => self.fail(ResultsDiagnosticCode::ExampleFieldUnknown, pointer),
            }
        }
        (self.diagnostics.len() == before).then_some(Value::Object(out))
    }

    /// A list of objects whose members are strings within bounds, as a result file's links and
    /// deliverables are.
    fn records(&mut self, node: &Node, at: &str, max: usize, shape: &Record) -> Option<Value> {
        let Node::Array(items) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        if items.len() > max {
            self.fail(ResultsDiagnosticCode::ExampleItemCount, at.to_owned());
            return None;
        }
        let before = self.diagnostics.len();
        let mut out = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let item_at = json::child(at, &index.to_string());
            let Node::Object(members) = item else {
                self.fail(ResultsDiagnosticCode::ExampleFieldType, item_at);
                continue;
            };
            let mut record = serde_json::Map::new();
            for (name, value) in members {
                let pointer = json::child(&item_at, name);
                match shape.members.iter().find(|(member, ..)| member == name) {
                    Some((_, min, max)) => {
                        if let Some(text) = self.text(value, &pointer, *min, *max) {
                            if *name == "path" && text.contains('\0') {
                                self.fail(ResultsDiagnosticCode::ExampleValueFormat, pointer);
                            } else {
                                record.insert(name.clone(), Value::String(text));
                            }
                        }
                    }
                    None => self.fail(ResultsDiagnosticCode::ExampleFieldUnknown, pointer),
                }
            }
            for required in shape.required {
                if !members.iter().any(|(name, _)| name == required) {
                    self.fail(
                        ResultsDiagnosticCode::ExampleFieldMissing,
                        json::child(&item_at, required),
                    );
                }
            }
            out.push(Value::Object(record));
        }
        (self.diagnostics.len() == before).then_some(Value::Array(out))
    }

    fn assertion(&mut self, node: &Node, at: &str) -> Option<Value> {
        let Node::Object(members) = node else {
            self.fail(ResultsDiagnosticCode::ExampleFieldType, at.to_owned());
            return None;
        };
        let before = self.diagnostics.len();
        let check = members
            .iter()
            .find(|(name, _)| name == "check")
            .and_then(|(_, value)| match value {
                Node::String(text) => AssertionCheck::ALL
                    .iter()
                    .copied()
                    .find(|check| check.as_str() == text),
                _ => None,
            });
        // The members the check allows beside the three every assertion may carry.
        let allowed: &[&str] = match check {
            Some(AssertionCheck::Equals | AssertionCheck::NotEquals | AssertionCheck::Contains) => {
                &["value"]
            }
            Some(AssertionCheck::Count) => &["min", "max"],
            Some(AssertionCheck::Matches) => &["pattern"],
            Some(AssertionCheck::Exists) | None => &[],
        };
        let mut out = serde_json::Map::new();
        for (name, value) in members {
            let pointer = json::child(at, name);
            match name.as_str() {
                "check" => match (value, check) {
                    (_, Some(check)) => {
                        out.insert(name.clone(), Value::String(check.as_str().to_owned()));
                    }
                    (Node::String(_), None) => {
                        self.fail(ResultsDiagnosticCode::ExampleValueNotAllowed, pointer);
                    }
                    _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer),
                },
                "path" => {
                    if let Some(text) = self.text(value, &pointer, 0, MAX_ASSERTION_PATH) {
                        if is_pointer(&text) {
                            out.insert(name.clone(), Value::String(text));
                        } else {
                            self.fail(ResultsDiagnosticCode::ExampleValueFormat, pointer);
                        }
                    }
                }
                "artifact" => {
                    if let Some(text) = self.text(value, &pointer, 1, MAX_ASSERTION_PATH) {
                        if is_artifact_path(&text) {
                            out.insert(name.clone(), Value::String(text));
                        } else {
                            self.fail(ResultsDiagnosticCode::ExampleValueFormat, pointer);
                        }
                    }
                }
                other if allowed.contains(&other) => match other {
                    "value" => {
                        out.insert(name.clone(), json::to_value(value));
                    }
                    "min" | "max" => match value {
                        Node::Number(Some(n)) if *n >= 0 => {
                            out.insert(name.clone(), Value::from(*n));
                        }
                        Node::Number(Some(_)) => {
                            self.fail(ResultsDiagnosticCode::ExampleValueRange, pointer);
                        }
                        _ => self.fail(ResultsDiagnosticCode::ExampleFieldType, pointer),
                    },
                    _ => {
                        if let Some(text) = self.text(value, &pointer, 1, MAX_ASSERTION_PATTERN) {
                            if Pattern::compile(&text).is_ok() {
                                out.insert(name.clone(), Value::String(text));
                            } else {
                                self.fail(ResultsDiagnosticCode::ExamplePatternInvalid, pointer);
                            }
                        }
                    }
                },
                _ => self.fail(ResultsDiagnosticCode::ExampleFieldUnknown, pointer),
            }
        }
        let has = |member: &str| members.iter().any(|(name, _)| name == member);
        for required in ["check", "path"] {
            if !has(required) {
                self.fail(
                    ResultsDiagnosticCode::ExampleFieldMissing,
                    json::child(at, required),
                );
            }
        }
        match check {
            Some(AssertionCheck::Equals | AssertionCheck::NotEquals | AssertionCheck::Contains)
                if !has("value") =>
            {
                self.fail(
                    ResultsDiagnosticCode::ExampleFieldMissing,
                    json::child(at, "value"),
                );
            }
            Some(AssertionCheck::Matches) if !has("pattern") => {
                self.fail(
                    ResultsDiagnosticCode::ExampleFieldMissing,
                    json::child(at, "pattern"),
                );
            }
            Some(AssertionCheck::Count) if !has("min") && !has("max") => {
                self.fail(
                    ResultsDiagnosticCode::ExampleAssertionConflict,
                    at.to_owned(),
                );
            }
            _ => {}
        }
        (self.diagnostics.len() == before).then_some(Value::Object(out))
    }
}
