//! A served command file split into its documentation and its Run block, and the admission a
//! version's tap builds from the file's run setting, its grants and its scope
//! (`spec/design/core-screens.md`, the decision window; `spec/policy/decisions.md`,
//! `decision.admit`).

use overcoil_format::v2::ValueSchema;
use overcoil_format::{Cwd, Document as ParsedFile, v2};
use overcoil_protocol::ops::{ApprovalScope, BoundValue, CommandRunner, VerificationStatus};

use super::channel::{Scope, SecretGrant};
use super::model::ReviewModel;
use super::state::ScopeChoice;
use super::strings;

/// A served source file, split into its documentation and its Run block.
pub(crate) struct SplitSource {
    pub run: Option<(CommandRunner, String)>,
    /// The file's line the Run block's first content line is on, counted from 1.
    pub first_line: u64,
}

impl SplitSource {
    /// The Run block's lines, without the newline that ends the last.
    pub(crate) fn lines(&self) -> Vec<&str> {
        match &self.run {
            Some((_, source)) => source
                .strip_suffix('\n')
                .unwrap_or(source)
                .split('\n')
                .collect(),
            None => Vec::new(),
        }
    }
}

/// Splits a command file of either format version into the prose a person reads and the Run
/// block the digest pins: a program, a Bash script, or a flow block. The format crate finds the
/// block; the prose is everything after the frontmatter with the Run section removed, so
/// nothing is shown twice.
pub(crate) fn split_source(bytes: &[u8]) -> SplitSource {
    let parsed = overcoil_format::parse_document(bytes);
    let body_start = body_start(bytes);
    let found = match parsed.document {
        Some(ParsedFile::V1(command)) => Some((
            CommandRunner::from(command.run.runner),
            command.run.source,
            command.run.span,
            command.frontmatter.overcoil,
            Vec::new(),
        )),
        Some(ParsedFile::V2(command)) => {
            let outputs = output_types(command.frontmatter.outputs.as_ref());
            let version = command.frontmatter.overcoil;
            match command.run {
                v2::Run::Process(block) => Some((
                    CommandRunner::from(block.runner),
                    block.source,
                    block.span,
                    version,
                    outputs,
                )),
                v2::Run::Flow(block) => {
                    let start = usize::try_from(block.span.start).unwrap_or(bytes.len());
                    let end = usize::try_from(block.span.end).unwrap_or(bytes.len());
                    let text = bytes
                        .get(start..end)
                        .map(|text| String::from_utf8_lossy(text).into_owned())
                        .unwrap_or_default();
                    Some((CommandRunner::Flow, text, block.span, version, outputs))
                }
            }
        }
        None => None,
    };
    let Some((runner, source, span, _, _)) = found else {
        return SplitSource {
            run: None,
            first_line: 1,
        };
    };
    let span_start = usize::try_from(span.start).unwrap_or(bytes.len());
    let span_end = usize::try_from(span.end).unwrap_or(bytes.len());
    let block_start = line_start(bytes, span_start.saturating_sub(1));
    let heading_start = run_heading_start(bytes, body_start, block_start).unwrap_or(block_start);
    let block_end = line_end(bytes, span_end);
    let mut prose = bytes.get(body_start..heading_start).unwrap_or(&[]).to_vec();
    prose.extend_from_slice(bytes.get(block_end..).unwrap_or(&[]));
    let newlines = bytes
        .get(..span_start)
        .unwrap_or(bytes)
        .iter()
        .filter(|byte| **byte == b'\n')
        .count();
    SplitSource {
        run: Some((runner, source)),
        first_line: u64::try_from(newlines)
            .unwrap_or(u64::MAX)
            .saturating_add(1),
    }
}

/// The outputs a version 2 file declares, by name, each with its type as the value schema
/// names it.
fn output_types(outputs: Option<&ValueSchema>) -> Vec<(String, String)> {
    let Some(schema) = outputs.and_then(|schema| serde_json::to_value(schema).ok()) else {
        return Vec::new();
    };
    schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .map(|(name, property)| {
            (
                name.clone(),
                property
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("json")
                    .to_owned(),
            )
        })
        .collect()
}

fn body_start(bytes: &[u8]) -> usize {
    if !bytes.starts_with(b"---\n") && !bytes.starts_with(b"---\r\n") {
        return 0;
    }
    let mut offset = line_end(bytes, 0);
    while offset < bytes.len() {
        let end = line_end(bytes, offset);
        let line = bytes.get(offset..end).unwrap_or(&[]);
        let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        if trimmed == b"---" {
            return end;
        }
        offset = end;
    }
    0
}

fn line_start(bytes: &[u8], offset: usize) -> usize {
    bytes
        .get(..offset)
        .and_then(|head| head.iter().rposition(|byte| *byte == b'\n'))
        .map_or(0, |position| position + 1)
}

fn line_end(bytes: &[u8], offset: usize) -> usize {
    bytes
        .get(offset..)
        .and_then(|tail| tail.iter().position(|byte| *byte == b'\n'))
        .map_or(bytes.len(), |position| offset + position + 1)
}

/// The start of the nearest heading line before `before`, at or after `from`, whose text is
/// `Run`, which the format contract requires the section to carry.
fn run_heading_start(bytes: &[u8], from: usize, before: usize) -> Option<usize> {
    let mut offset = line_start(bytes, before.saturating_sub(1));
    loop {
        let end = line_end(bytes, offset);
        let line = std::str::from_utf8(bytes.get(offset..end)?).ok()?;
        let text = line.trim().trim_start_matches('#').trim();
        if line.trim_start().starts_with('#') && text.trim_end_matches('#').trim() == "Run" {
            return Some(offset);
        }
        if offset <= from || offset == 0 {
            return None;
        }
        offset = line_start(bytes, offset - 1);
    }
}

pub(crate) fn cwd_text(cwd: &Cwd) -> String {
    match cwd {
        Cwd::Absolute(path) => path.clone(),
        Cwd::Workspace { workspace, path } => {
            format!("{workspace}{}{path}", strings::SOURCE_SEPARATOR)
        }
    }
}

/// A bound value's text. A mask has none; the review never offers a scope over one.
fn bound_text(value: &BoundValue) -> Option<String> {
    value.string_form()
}

/// The inputs of an `exact` scope in force when none is masked: the inputs a re-approval can
/// allow exactly again. None for another scope, and for one that holds a mask, whose value the
/// app never learns.
pub(crate) fn unmasked_inputs(
    scope: Option<&ApprovalScope>,
) -> Option<overcoil_protocol::ops::BoundInputs> {
    match scope? {
        ApprovalScope::Exact { inputs } if inputs.values().all(|v| bound_text(v).is_some()) => {
            Some(inputs.clone())
        }
        ApprovalScope::Exact { .. } | ApprovalScope::AnyValid => None,
    }
}

/// The scope the person's choices make under Run on its own.
pub(crate) fn chosen_scope(review: &ReviewModel) -> Scope {
    match (review.scope, &review.inputs_in_force) {
        (ScopeChoice::InputsInForce, Some(inputs)) => Scope::Exact {
            inputs: inputs.clone(),
        },
        _ => Scope::AnyValid,
    }
}

/// Whether `secret.list` lists the slot, so it has a value.
pub(crate) fn has_value(review: &ReviewModel, slot: &str) -> bool {
    review
        .valued_slots
        .as_ref()
        .is_some_and(|slots| slots.contains(slot))
}

/// Whether the saved examples failed on this version, so approving needs the override.
pub(crate) fn examples_failed(review: &ReviewModel) -> bool {
    review
        .examples
        .as_ref()
        .is_some_and(|line| line.status == VerificationStatus::Failed)
}

/// The slots the person grants: those turned on that have a value.
pub(crate) fn chosen_grants(review: &ReviewModel) -> Vec<SecretGrant> {
    review
        .grants
        .iter()
        .filter(|grant| grant.granted && has_value(review, &grant.slot))
        .map(|grant| SecretGrant {
            slot: grant.slot.clone(),
            variable: grant.variable.clone(),
        })
        .collect()
}
