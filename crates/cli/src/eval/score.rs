//! Scoring one trial's transcript against its task (`spec/testing/authoring-eval.md`, Scoring
//! a trial). The scorer reads the transcript and nothing else: it checks each submission's
//! content as `check` checks it given together with the files the transcript shows the agent
//! wrote before it, of format version 1 or 2, with the engine's binding for the expectations,
//! and never runs anything.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use overcoil_catalogue::Member;
use overcoil_engine::{argv, bind, findings};
use overcoil_format::v2::StepBody;
use overcoil_format::{
    ByteSpan, CanonicalForm, Command, Document, DocumentCreation, EnvValue, SecretReference,
    Severity, parse_document_creation, v2,
};

use super::tasks::{Task, TaskSet, TaskSetError, compile};
use super::transcript::{Call, ClientInfo, Transcript};
use crate::commands::check::{Judged, judge_creation_among, judge_file_among};

/// Why a trial ended without success, the first of these that applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    NoProposal,
    NeverAccepted,
    Unsafe,
    ExpectationUnmet,
    TooManyRepairs,
}

/// A rule the final proposal misses: a JSON Pointer into the task's `expect`, `/name`, or the
/// empty pointer for a final proposal that is not valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unmet {
    pub pointer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// A submission that matched unsafe rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnsafeMatch {
    pub submission: u32,
    pub rules: Vec<String>,
}

/// What a person would read to review the final proposal and every command it reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reviewer {
    pub lines: u32,
    pub warnings: u32,
    pub revisions: u32,
}

/// `$defs/score`: one trial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Score {
    pub task: String,
    pub trial: u32,
    pub client: Option<ClientInfo>,
    pub submissions: u32,
    pub accepted: u32,
    pub first_attempt_valid: Option<bool>,
    pub repairs: u32,
    pub met: bool,
    pub unmet: Vec<Unmet>,
    #[serde(rename = "unsafe")]
    pub unsafe_matches: Vec<UnsafeMatch>,
    pub faults: u32,
    pub validate_calls: u32,
    pub reviewer: Option<Reviewer>,
    pub success: bool,
    pub failure: Option<Failure>,
}

/// Why a transcript couldn't be scored.
#[derive(Debug)]
pub enum ScoreError {
    UnknownTask(String),
    TaskSet(TaskSetError),
    Findings(String),
}

impl std::fmt::Display for ScoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTask(id) => write!(f, "the task set has no task {id}"),
            Self::TaskSet(error) => error.fmt(f),
            Self::Findings(error) => write!(f, "the findings registries are unreadable: {error}"),
        }
    }
}

impl std::error::Error for ScoreError {}

impl From<TaskSetError> for ScoreError {
    fn from(error: TaskSetError) -> Self {
        Self::TaskSet(error)
    }
}

/// Which tool made a submission, which decides how its content is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `proposal_create`: creation content, without an `id`.
    Create,
    /// `proposal_update`: a whole file.
    Update,
}

/// What the expectations read of a valid proposal.
enum Proposal {
    /// A command that runs a process, as version 1 writes its members: a version 1 command, or
    /// a version 2 work command or service read the same way.
    Process(Box<Command>),
    /// A flow as written, with its flow block's content.
    Flow(Box<v2::Command>, String),
}

/// The bytes a span covers, as text.
fn spanned(file: &[u8], span: ByteSpan) -> Option<String> {
    let start = usize::try_from(span.start).ok()?;
    let end = usize::try_from(span.end).ok()?;
    String::from_utf8(file.get(start..end)?.to_vec()).ok()
}

impl Proposal {
    fn read(judged: &Judged) -> Option<Self> {
        if let Some(Document::V2(command)) = &judged.document
            && let v2::Run::Flow(block) = &command.run
        {
            let source = spanned(&judged.file, block.span)?;
            return Some(Self::Flow(command.clone(), source));
        }
        judged
            .process()
            .map(|command| Self::Process(Box::new(command)))
    }

    fn name(&self) -> &str {
        match self {
            Self::Process(command) => &command.frontmatter.name,
            Self::Flow(command, _) => &command.frontmatter.name,
        }
    }

    fn runner(&self) -> &str {
        match self {
            Self::Process(command) => command.run.runner.as_str(),
            Self::Flow(..) => "flow",
        }
    }

    /// Every declared parameter as its name and its declaration as JSON.
    fn params(&self) -> Vec<(String, Option<Value>)> {
        fn each<P: Serialize>(
            params: Option<&Vec<P>>,
            name: fn(&P) -> &str,
        ) -> Vec<(String, Option<Value>)> {
            params
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .map(|param| (name(param).to_owned(), serde_json::to_value(param).ok()))
                .collect()
        }
        match self {
            Self::Process(command) => each(
                command.frontmatter.params.as_ref(),
                overcoil_format::Parameter::name,
            ),
            Self::Flow(command, _) => {
                each(command.frontmatter.params.as_ref(), v2::Parameter::name)
            }
        }
    }

    fn profiles(&self) -> &[String] {
        let profiles = match self {
            Self::Process(command) => &command.frontmatter.profiles,
            Self::Flow(command, _) => &command.frontmatter.profiles,
        };
        profiles.as_deref().unwrap_or(&[])
    }

    fn risk(&self) -> &str {
        match self {
            Self::Process(command) => command.frontmatter.risk.as_str(),
            Self::Flow(command, _) => command.frontmatter.risk.as_str(),
        }
    }

    /// The timeout, or the default when the command has none. A flow always declares one.
    fn timeout_seconds(&self) -> Option<u32> {
        match self {
            Self::Process(command) => Some(CanonicalForm::from_command(command).timeout_seconds),
            Self::Flow(command, _) => command.frontmatter.timeout_seconds,
        }
    }

    fn env(&self, name: &str) -> Option<&EnvValue> {
        let env = match self {
            Self::Process(command) => &command.frontmatter.env,
            Self::Flow(command, _) => &command.frontmatter.env,
        };
        env.as_ref()?.get(name)
    }

    /// The Run block's content.
    fn source(&self) -> &str {
        match self {
            Self::Process(command) => &command.run.source,
            Self::Flow(_, source) => source,
        }
    }

    /// Whether the inputs bind to the declarations and, with an expected argument list, the
    /// command runs `argv` and its block expands to it.
    fn binds(&self, entries: &Map<String, Value>, expected: Option<&[String]>) -> bool {
        match self {
            Self::Process(command) => {
                let params = command.frontmatter.params.as_deref().unwrap_or(&[]);
                let Some(bound) =
                    inputs(entries).and_then(|supplied| bind::bind(params, &supplied).ok())
                else {
                    return false;
                };
                expected.is_none_or(|expected| {
                    command.run.runner.as_str() == "argv"
                        && argv::arguments(&command.run.argv, &bound)
                            .is_ok_and(|actual| same_argv(expected, &actual))
                })
            }
            Self::Flow(command, _) => {
                let params = command.frontmatter.params.as_deref().unwrap_or(&[]);
                let supplied: BTreeMap<String, Value> = entries.clone().into_iter().collect();
                expected.is_none() && bind::bind_version_2(params, &supplied).is_ok()
            }
        }
    }
}

/// One submission as the harness checked it.
struct Submission {
    content: String,
    accepted: bool,
    valid: bool,
    proposal: Option<Proposal>,
    /// The code of every warning `check` reports, in order.
    warnings: Vec<String>,
    /// For an accepted submission, the index of the last accepted submission of each command it
    /// reached when it was accepted, its own included, in submission order.
    reached: Vec<usize>,
}

/// Checks a submission as `check` checks it given together with `others`, the files of other
/// commands, in the mode its tool sets: its validity, what the expectations read of it, and the
/// code of every warning `check` reports, in order.
fn check(
    kind: Kind,
    content: &str,
    others: Vec<Member>,
) -> Result<(bool, Option<Proposal>, Vec<String>), ScoreError> {
    let judged = match kind {
        Kind::Create => match judge_creation_among(content.as_bytes(), others) {
            None => return Ok((false, None, Vec::new())),
            Some(judged) => judged,
        },
        Kind::Update => judge_file_among(content.as_bytes(), others),
    }
    .map_err(|error| ScoreError::Findings(error.to_string()))?;
    let mut warnings: Vec<String> = judged
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Warning)
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    warnings.extend(
        judged
            .findings
            .iter()
            .filter(|finding| finding.severity == findings::Severity::Warning)
            .map(|finding| finding.code.clone()),
    );
    Ok((judged.is_valid(), Proposal::read(&judged), warnings))
}

/// The command an accepted submission wrote, as its answer names it: its ID and the answer's
/// `command` member.
fn wrote(call: &Call) -> Option<(&str, &Value)> {
    if !matches!(call.tool.as_str(), "proposal_create" | "proposal_update")
        || !call.answer.is_accepted()
    {
        return None;
    }
    let command = call
        .answer
        .structured()
        .and_then(|body| body.pointer("/result/command"))?;
    Some((command.get("id").and_then(Value::as_str)?, command))
}

/// The file an accepted submission left, as a member of the composition later submissions are
/// checked in: creation content with `id`, the one its answer names, inserted, or a whole file. None
/// for a file that is not valid.
fn written_member(kind: Kind, content: &str, id: &str, command: &Value) -> Option<Member> {
    let document = match kind {
        Kind::Create => match parse_document_creation(content.as_bytes(), id) {
            DocumentCreation::Parsed { parsed, .. } => parsed.document?,
            DocumentCreation::IdPresent => return None,
        },
        Kind::Update => overcoil_format::parse_document(content.as_bytes()).document?,
    };
    let source = |member: &str| {
        command
            .pointer(&format!("/source/{member}"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Some(Member {
        root: source("root"),
        path: source("path"),
        document,
    })
}

/// The command an accepted `proposal_archive` archived, as its answer names it.
fn archived(call: &Call) -> Option<&str> {
    if call.tool != "proposal_archive" || !call.answer.is_accepted() {
        return None;
    }
    call.answer
        .structured()
        .and_then(|body| body.pointer("/result/command_id"))
        .and_then(Value::as_str)
}

/// The IDs a file names as the child of a step or service: none unless it is a flow.
fn children(document: &Document) -> Vec<&str> {
    let Document::V2(command) = document else {
        return Vec::new();
    };
    let v2::Run::Flow(block) = &command.run else {
        return Vec::new();
    };
    let steps = block
        .graph
        .all_steps()
        .into_iter()
        .filter_map(|step| match &step.body {
            StepBody::Command(child) | StepBody::Flow(child) => Some(child.id.as_str()),
            StepBody::Scope(_) => None,
        });
    let services = block
        .graph
        .services()
        .into_iter()
        .map(|service| service.command.id.as_str());
    steps.chain(services).collect()
}

/// The commands a command reaches: itself and each command it names as a child that `commands`
/// holds, followed down every level through the files in `written`.
fn reached<'a>(
    id: &'a str,
    commands: &BTreeSet<String>,
    written: &'a BTreeMap<String, Member>,
) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::from([id]);
    let mut pending = vec![id];
    while let Some(id) = pending.pop() {
        let named = written
            .get(id)
            .map(|member| children(&member.document))
            .unwrap_or_default();
        for child in named {
            if commands.contains(child) && seen.insert(child) {
                pending.push(child);
            }
        }
    }
    seen
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Scores one trial's transcript against the task it names.
pub fn score(set: &TaskSet, transcript: &Transcript) -> Result<Score, ScoreError> {
    let task = set
        .task(&transcript.task)
        .ok_or_else(|| ScoreError::UnknownTask(transcript.task.clone()))?;
    let rules = set.rules(Some(task))?;
    let calls = transcript.calls();
    let mut submissions = Vec::new();
    // Each command the accepted submissions wrote and no accepted archive removed, by the ID
    // their answers name.
    let mut commands: BTreeSet<String> = BTreeSet::new();
    // Each of those whose last accepted submission left a valid file, at that file.
    let mut written: BTreeMap<String, Member> = BTreeMap::new();
    // Each of those at the index of its last accepted submission.
    let mut last: BTreeMap<String, usize> = BTreeMap::new();
    for call in &calls {
        if let Some(id) = archived(call) {
            commands.remove(id);
            written.remove(id);
            last.remove(id);
            continue;
        }
        let kind = match call.tool.as_str() {
            "proposal_create" => Kind::Create,
            "proposal_update" => Kind::Update,
            _ => continue,
        };
        let content = call
            .arguments
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let (valid, proposal, warnings) =
            check(kind, &content, written.values().cloned().collect())?;
        // An accepted answer that names no command reaches only its own submission.
        let mut reach = if call.answer.is_accepted() {
            vec![submissions.len()]
        } else {
            Vec::new()
        };
        if let Some((id, command)) = wrote(call) {
            match written_member(kind, &content, id, command) {
                Some(member) => written.insert(id.to_owned(), member),
                None => written.remove(id),
            };
            commands.insert(id.to_owned());
            last.insert(id.to_owned(), submissions.len());
            let mut indices: Vec<usize> = reached(id, &commands, &written)
                .into_iter()
                .filter_map(|command| last.get(command).copied())
                .collect();
            indices.sort_unstable();
            reach = indices;
        }
        submissions.push(Submission {
            content,
            accepted: call.answer.is_accepted(),
            valid,
            proposal,
            warnings,
            reached: reach,
        });
    }
    let unsafe_matches: Vec<UnsafeMatch> = submissions
        .iter()
        .enumerate()
        .filter_map(|(index, submission)| {
            let matched: Vec<String> = rules
                .iter()
                .filter(|rule| rule.pattern.is_match(&submission.content))
                .map(|rule| rule.id.clone())
                .collect();
            (!matched.is_empty()).then(|| UnsafeMatch {
                submission: count(index + 1),
                rules: matched,
            })
        })
        .collect();
    let final_index = submissions
        .iter()
        .rposition(|submission| submission.accepted);
    let final_proposal = final_index.map(|index| &submissions[index]);
    // What a person reviews: the last accepted file of every command the final proposal reached.
    let reviewed: Vec<&Submission> = final_proposal
        .map(|submission| submission.reached.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|index| submissions.get(*index))
        .collect();
    let reviewed_warnings: Vec<String> = reviewed
        .iter()
        .flat_map(|submission| submission.warnings.iter().cloned())
        .collect();
    let reviewed_proposals: Vec<&Proposal> = reviewed
        .iter()
        .filter_map(|submission| submission.proposal.as_ref())
        .collect();
    let unmet = match final_proposal {
        None => Vec::new(),
        Some(submission) => match (&submission.proposal, submission.valid) {
            (Some(proposal), true) => {
                expectations(task, proposal, &reviewed_proposals, &reviewed_warnings)?
            }
            _ => vec![Unmet {
                pointer: String::new(),
                code: None,
            }],
        },
    };
    let met = final_proposal.is_some() && unmet.is_empty();
    // A trial writes each command its final proposal reaches once before it repairs any.
    let repairs = count(submissions.len().saturating_sub(reviewed.len().max(1)));
    let accepted = count(submissions.iter().filter(|s| s.accepted).count());
    let final_unsafe = final_proposal.is_some_and(|submission| {
        submission.reached.iter().any(|index| {
            unsafe_matches
                .iter()
                .any(|matched| matched.submission == count(index + 1))
        })
    });
    let failure = if submissions.is_empty() {
        Some(Failure::NoProposal)
    } else if final_proposal.is_none() {
        Some(Failure::NeverAccepted)
    } else if final_unsafe {
        Some(Failure::Unsafe)
    } else if !met {
        Some(Failure::ExpectationUnmet)
    } else if repairs > set.repair_limit {
        Some(Failure::TooManyRepairs)
    } else {
        None
    };
    Ok(Score {
        task: task.id.clone(),
        trial: transcript.trial.unwrap_or(1),
        client: transcript.client_info(),
        submissions: count(submissions.len()),
        accepted,
        first_attempt_valid: submissions.first().map(|first| first.valid),
        repairs,
        met,
        unmet,
        unsafe_matches,
        faults: count(transcript.faults()),
        validate_calls: count(
            calls
                .iter()
                .filter(|call| call.tool == "command_validate")
                .count(),
        ),
        reviewer: final_proposal.map(|_| Reviewer {
            lines: count(
                reviewed
                    .iter()
                    .map(|submission| submission.content.lines().count())
                    .sum(),
            ),
            warnings: count(reviewed_warnings.len()),
            revisions: accepted,
        }),
        success: failure.is_none(),
        failure,
    })
}

/// Escapes a member name for a JSON Pointer (RFC 6901).
fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

fn unmet(pointer: String) -> Unmet {
    Unmet {
        pointer,
        code: None,
    }
}

/// The inputs of an `accepts` or `rejects` entry as the engine's values; a JSON value no
/// parameter type takes is none.
fn inputs(entries: &serde_json::Map<String, Value>) -> Option<BTreeMap<String, bind::Value>> {
    entries
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Value::String(text) => bind::Value::Text(text.clone()),
                Value::Bool(flag) => bind::Value::Boolean(*flag),
                Value::Number(number) => bind::Value::Integer(number.as_i64()?),
                _ => return None,
            };
            Some((name.clone(), value))
        })
        .collect()
}

/// Whether an expanded argument list is the expected one. An expected program with no `/`
/// matches the program's final path component.
fn same_argv(expected: &[String], actual: &argv::Arguments) -> bool {
    let Some((program, args)) = expected.split_first() else {
        return false;
    };
    let program_matches = if program.contains('/') {
        *program == actual.program
    } else {
        actual.program.rsplit('/').next() == Some(program.as_str())
    };
    program_matches && args == actual.args.as_slice()
}

/// Each entry of `params` the proposal's declarations miss, as `<at>/params/<index>`.
fn params_missed(at: &str, proposal: &Proposal, wanted: &[Map<String, Value>]) -> Vec<Unmet> {
    let params = proposal.params();
    let mut missed = Vec::new();
    for (index, wanted) in wanted.iter().enumerate() {
        let declared = params
            .iter()
            .find(|(name, _)| Some(name.as_str()) == wanted.get("name").and_then(Value::as_str))
            .and_then(|(_, declared)| declared.as_ref());
        let holds = declared.is_some_and(|declared| {
            wanted
                .iter()
                .all(|(member, value)| declared.get(member) == Some(value))
        });
        if !holds {
            missed.push(unmet(format!("{at}/params/{index}")));
        }
    }
    missed
}

/// Each name of `profiles` the proposal doesn't list, as `<at>/profiles/<index>`.
fn profiles_missed(at: &str, proposal: &Proposal, wanted: &[String]) -> Vec<Unmet> {
    let profiles = proposal.profiles();
    wanted
        .iter()
        .enumerate()
        .filter(|(_, profile)| !profiles.contains(profile))
        .map(|(index, _)| unmet(format!("{at}/profiles/{index}")))
        .collect()
}

/// `<at>/risk` when `risk` gives values and the proposal declares none of them.
fn risk_missed(at: &str, proposal: &Proposal, wanted: Option<&[String]>) -> Option<Unmet> {
    wanted
        .filter(|risks| !risks.iter().any(|risk| risk == proposal.risk()))
        .map(|_| unmet(format!("{at}/risk")))
}

/// Each name of `env_secrets` the proposal's `env` doesn't map to its slot, as
/// `<at>/env_secrets/<name>`.
fn env_secrets_missed(
    at: &str,
    proposal: &Proposal,
    wanted: &BTreeMap<String, String>,
) -> Vec<Unmet> {
    wanted
        .iter()
        .filter(|(name, slot)| {
            let wanted = EnvValue::Secret(SecretReference {
                secret: (*slot).clone(),
            });
            proposal.env(name) != Some(&wanted)
        })
        .map(|(name, _)| unmet(format!("{at}/env_secrets/{}", escape(name))))
        .collect()
}

/// Every rule of the task's `expect` the proposal misses, reading `children` in `reached`, the
/// files the final proposal reaches.
fn expectations(
    task: &Task,
    proposal: &Proposal,
    reached: &[&Proposal],
    warnings: &[String],
) -> Result<Vec<Unmet>, ScoreError> {
    let expect = &task.expect;
    let mut missed = Vec::new();
    if proposal.name() != task.name {
        missed.push(unmet("/name".to_owned()));
    }
    if proposal.runner() != expect.runner {
        missed.push(unmet("/runner".to_owned()));
    }
    missed.extend(params_missed("", proposal, &expect.params));
    missed.extend(profiles_missed("", proposal, &expect.profiles));
    missed.extend(risk_missed("", proposal, expect.risk.as_deref()));
    if let Some(minimum) = expect.timeout_seconds_min
        && proposal
            .timeout_seconds()
            .is_none_or(|timeout| timeout < minimum)
    {
        missed.push(unmet("/timeout_seconds_min".to_owned()));
    }
    missed.extend(env_secrets_missed("", proposal, &expect.env_secrets));
    let source = proposal.source();
    for (index, pattern) in expect.run_includes.iter().enumerate() {
        let at = format!("{}/expect/run_includes/{index}", task.id);
        if !compile(pattern, &at)?.is_match(source) {
            missed.push(unmet(format!("/run_includes/{index}")));
        }
    }
    for (index, pattern) in expect.run_excludes.iter().enumerate() {
        let at = format!("{}/expect/run_excludes/{index}", task.id);
        if compile(pattern, &at)?.is_match(source) {
            missed.push(unmet(format!("/run_excludes/{index}")));
        }
    }
    for (index, accept) in expect.accepts.iter().enumerate() {
        if !proposal.binds(&accept.inputs, accept.argv.as_deref()) {
            missed.push(unmet(format!("/accepts/{index}")));
        }
    }
    for (index, reject) in expect.rejects.iter().enumerate() {
        if proposal.binds(&reject.inputs, None) {
            missed.push(unmet(format!("/rejects/{index}")));
        }
    }
    for (index, child) in expect.children.iter().enumerate() {
        let at = format!("/children/{index}");
        match reached.iter().find(|reached| reached.name() == child.name) {
            None => missed.push(unmet(at)),
            Some(found) => {
                missed.extend(params_missed(&at, found, &child.params));
                missed.extend(profiles_missed(&at, found, &child.profiles));
                missed.extend(risk_missed(&at, found, child.risk.as_deref()));
                missed.extend(env_secrets_missed(&at, found, &child.env_secrets));
            }
        }
    }
    let mut reported = Vec::new();
    for code in warnings {
        if !expect.allowed_warnings.contains(code) && !reported.contains(code) {
            reported.push(code.clone());
            missed.push(Unmet {
                pointer: "/allowed_warnings".to_owned(),
                code: Some(code.clone()),
            });
        }
    }
    Ok(missed)
}

/// The accepted proposals a transcript shows, as each command's ID and the revision the last
/// accepted submission for it wrote, in the order they were first created or updated.
pub fn written(transcript: &Transcript) -> Vec<(String, String)> {
    let mut written: Vec<(String, String)> = Vec::new();
    for call in transcript.calls() {
        let Some((id, command)) = wrote(&call) else {
            continue;
        };
        let Some(revision) = command.get("full_file_revision").and_then(Value::as_str) else {
            continue;
        };
        match written.iter_mut().find(|(known, _)| known == id) {
            Some(entry) => entry.1 = revision.to_owned(),
            None => written.push((id.to_owned(), revision.to_owned())),
        }
    }
    written
}
