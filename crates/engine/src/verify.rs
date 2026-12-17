//! What a verification decides from data alone (`spec/results/examples.md`, Assertions and Dry
//! runs, and `spec/results/verification.md`): what a run of a version 2 command binds `dry_run`
//! to, each assertion against a run's documents, each repetition from its assertions and its
//! verifier, and each case and the whole verification from their repetitions. Nothing here
//! starts a process or reads a file.

use std::collections::BTreeMap;

use serde_json::Value;

use overcoil_format::v2::{Effects, Parameter};
use overcoil_format::{Pattern, Severity, string_enum};

use crate::bind;
use crate::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};
use crate::example::{Assertion, AssertionCheck};
use crate::json::{self, Node};
use crate::result::{MAX_RESULT_BYTES, MAX_RESULT_DEPTH, ResultStatus};

string_enum! {
    /// Why an assertion didn't hold, as `spec/results/examples.md` states for each check.
    pub enum AssertionFailure {
        DocumentUnreadable = "document_unreadable",
        PathUnresolved = "path_unresolved",
        NotEqual = "not_equal",
        Equal = "equal",
        NotContained = "not_contained",
        TypeNotSearchable = "type_not_searchable",
        OutOfBounds = "out_of_bounds",
        TypeNotCountable = "type_not_countable",
        NoMatch = "no_match",
        NotAString = "not_a_string",
    }
}

/// The boolean parameter every run of a verification of a version 2 command binds to `true`,
/// whatever its default, so the command changes nothing (`ARCHITECTURE.md` §7.4). That it changes
/// nothing is the command's own behavior, which Overcoil doesn't check.
pub const DRY_RUN: &str = "dry_run";

/// Whether a verification of a version 2 command can bind `dry_run` to `true`, given the
/// command's `effects`, its parameter declarations, and the value a case gives `dry_run`, if any
/// (`spec/results/examples.md`, Dry runs). `Ok(true)` when the command declares the boolean
/// `dry_run`, which every run of the verification then binds to `true`, and `Ok(false)` when it
/// doesn't, so it is verified for real. Each refusal is `verification_has_effects`: a command
/// declaring `effects: external` without `dry_run`, with no field since every case of it has it,
/// before a case that gives `dry_run` any value but `true`, at `/params/dry_run`. A verifier run
/// of a version 2 command binds `dry_run` by the same rule, with no case value.
pub fn dry_run(
    effects: Option<Effects>,
    params: &[Parameter],
    case_value: Option<&Value>,
) -> Result<bool, ResultsDiagnostic> {
    let declared = params
        .iter()
        .any(|param| matches!(param, Parameter::Boolean { name, .. } if name == DRY_RUN));
    if effects == Some(Effects::External) && !declared {
        return Err(has_effects(None));
    }
    if case_value.is_some_and(|value| *value != Value::Bool(true)) {
        return Err(has_effects(Some(format!("/params/{DRY_RUN}"))));
    }
    Ok(declared)
}

/// The values a verification run supplies, with `dry_run` bound to `true` when [`dry_run`] said
/// the run binds it, in place of whatever the case or the declaration's default would give.
pub fn bind_dry_run(supplied: &mut BTreeMap<String, bind::Value>, binds: bool) {
    if binds {
        supplied.insert(DRY_RUN.to_owned(), bind::Value::Boolean(true));
    }
}

fn has_effects(field: Option<String>) -> ResultsDiagnostic {
    let code = ResultsDiagnosticCode::VerificationHasEffects;
    ResultsDiagnostic {
        code,
        severity: Severity::Error,
        field,
        message: Some(code.message().to_owned()),
    }
}

/// The smallest repetition count of an agent routine's case.
pub const AGENT_ROUTINE_REPEAT: u32 = 3;

/// How many times a case runs: its `repeat`, and at least [`AGENT_ROUTINE_REPEAT`] for an agent
/// routine.
pub fn effective_repeat(repeat: u32, agent_routine: bool) -> u32 {
    if agent_routine {
        repeat.max(AGENT_ROUTINE_REPEAT)
    } else {
        repeat
    }
}

/// An artifact as an assertion reads it: at most the result file's size, UTF-8 without a
/// byte-order mark, one JSON value of any type with unique member names, integers within the
/// protocol's range and at most the result file's depth. Anything else is unreadable.
pub fn read_document(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > MAX_RESULT_BYTES || bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let node = json::parse(text, MAX_RESULT_DEPTH).ok()?;
    if json::too_deep(&node) {
        return None;
    }
    let mut numbers = Vec::new();
    json::unsupported_numbers(&node, "", &mut numbers);
    if !numbers.is_empty() || matches!(node, Node::Number(None)) {
        return None;
    }
    Some(json::to_value(&node))
}

/// Resolves an RFC 6901 pointer. The array token `-` never resolves, and neither does an index
/// with a leading zero.
pub fn resolve<'a>(document: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() {
        return Some(document);
    }
    let rest = pointer.strip_prefix('/')?;
    let mut at = document;
    for token in rest.split('/') {
        let token = token.replace("~1", "/").replace("~0", "~");
        at = match at {
            Value::Object(members) => members.get(&token)?,
            Value::Array(items) => {
                if token.is_empty()
                    || (token.len() > 1 && token.starts_with('0'))
                    || !token.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                items.get(token.parse::<usize>().ok()?)?
            }
            _ => return None,
        };
    }
    Some(at)
}

/// One assertion's verdict: whether it held, and why not when it didn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub passed: bool,
    pub reason: Option<AssertionFailure>,
}

impl Verdict {
    const HELD: Self = Self {
        passed: true,
        reason: None,
    };

    const fn failed(reason: AssertionFailure) -> Self {
        Self {
            passed: false,
            reason: Some(reason),
        }
    }
}

/// Evaluates one assertion against the document it names: `document` is the run's normalized
/// result file, or the artifact the assertion names, and none when a reader couldn't use it.
pub fn evaluate(assertion: &Assertion, document: Option<&Value>) -> Verdict {
    let Some(document) = document else {
        return Verdict::failed(AssertionFailure::DocumentUnreadable);
    };
    let Some(found) = resolve(document, &assertion.path) else {
        return Verdict::failed(AssertionFailure::PathUnresolved);
    };
    let stated = assertion.value.as_ref().unwrap_or(&Value::Null);
    match assertion.check {
        AssertionCheck::Exists => Verdict::HELD,
        AssertionCheck::Equals if found == stated => Verdict::HELD,
        AssertionCheck::Equals => Verdict::failed(AssertionFailure::NotEqual),
        AssertionCheck::NotEquals if found != stated => Verdict::HELD,
        AssertionCheck::NotEquals => Verdict::failed(AssertionFailure::Equal),
        AssertionCheck::Contains => match (found, stated) {
            (Value::String(text), Value::String(part)) if text.contains(part.as_str()) => {
                Verdict::HELD
            }
            (Value::Array(items), _) if items.contains(stated) => Verdict::HELD,
            (Value::String(_), Value::String(_)) | (Value::Array(_), _) => {
                Verdict::failed(AssertionFailure::NotContained)
            }
            _ => Verdict::failed(AssertionFailure::TypeNotSearchable),
        },
        AssertionCheck::Count => {
            let count = match found {
                Value::Array(items) => items.len(),
                Value::Object(members) => members.len(),
                Value::String(text) => text.chars().count(),
                _ => return Verdict::failed(AssertionFailure::TypeNotCountable),
            } as u64;
            let above = assertion.min.is_none_or(|min| count >= min);
            let below = assertion.max.is_none_or(|max| count <= max);
            if above && below {
                Verdict::HELD
            } else {
                Verdict::failed(AssertionFailure::OutOfBounds)
            }
        }
        AssertionCheck::Matches => {
            let Value::String(text) = found else {
                return Verdict::failed(AssertionFailure::NotAString);
            };
            let matched = assertion
                .pattern
                .as_deref()
                .and_then(|pattern| Pattern::compile(pattern).ok())
                .is_some_and(|pattern| pattern.matches(text));
            if matched {
                Verdict::HELD
            } else {
                Verdict::failed(AssertionFailure::NoMatch)
            }
        }
    }
}

/// What a verifier's run gave the engine to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifierFacts {
    /// Whether its run ended on its own: state `succeeded` or `failed`.
    pub ended: bool,
    pub succeeded: bool,
    /// The `status` its own valid result file reported, none without one.
    pub status: Option<ResultStatus>,
}

impl VerifierFacts {
    /// The engine's reading of the verifier: passed when its run succeeded and its own result
    /// reported `complete`, unjudged when its run never ended on its own.
    pub fn passed(&self) -> Option<bool> {
        self.ended
            .then_some(self.succeeded && self.status == Some(ResultStatus::Complete))
    }
}

/// What one repetition gave the engine to judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepetitionFacts {
    /// Whether the run ended on its own: state `succeeded` or `failed`.
    pub ended: bool,
    /// One verdict per assertion, in order; empty when the run wasn't evaluated.
    pub assertions: Vec<bool>,
    pub verifier: Option<VerifierFacts>,
    /// The verifier's inputs exceeded their copy bound, so it never ran.
    pub inputs_too_large: bool,
}

/// A repetition's verdict (`spec/results/verification.md`): none when its run, or its
/// verifier's, didn't end on its own, or the verifier's inputs were too large to copy; false
/// when an assertion or the verifier failed; true otherwise. A failed assertion is a verdict on
/// its own, so it fails the repetition whatever the verifier did.
pub fn repetition(facts: &RepetitionFacts) -> Option<bool> {
    if !facts.ended {
        return None;
    }
    if facts.assertions.iter().any(|held| !held) {
        return Some(false);
    }
    if facts.inputs_too_large {
        return None;
    }
    match facts.verifier {
        Some(verifier) => verifier.passed(),
        None => Some(true),
    }
}

/// A case or a verification from its parts: false when any failed, none when none failed and
/// one was never judged, true when every one passed.
pub fn aggregate(parts: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut unjudged = false;
    for part in parts {
        match part {
            Some(false) => return Some(false),
            None => unjudged = true,
            Some(true) => {}
        }
    }
    (!unjudged).then_some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pointers_resolve_as_rfc_6901_says() {
        let document = json!({"a/b": {"~k": [1, 2]}, "list": [0]});
        assert_eq!(resolve(&document, "/a~1b/~0k/1"), Some(&json!(2)));
        assert_eq!(resolve(&document, "/list/-"), None);
        assert_eq!(resolve(&document, "/list/00"), None);
        assert_eq!(resolve(&document, "list"), None);
        assert_eq!(resolve(&document, ""), Some(&document));
    }

    #[test]
    fn artifact_documents_follow_the_result_rules_at_any_top_level() {
        assert_eq!(read_document(b"[1, 2]"), Some(json!([1, 2])));
        assert_eq!(read_document(b"\"text\""), Some(json!("text")));
        assert_eq!(read_document(b"1.5"), None);
        assert_eq!(read_document(b"{\"a\": 1, \"a\": 2}"), None);
        assert_eq!(read_document(b"\xEF\xBB\xBF{}"), None);
        let deep = "[".repeat(65) + &"]".repeat(65);
        assert_eq!(read_document(deep.as_bytes()), None);
        assert_eq!(read_document(&vec![b' '; MAX_RESULT_BYTES + 1]), None);
    }

    #[test]
    fn a_failed_assertion_outranks_an_unjudged_verifier() {
        let unjudged = VerifierFacts {
            ended: false,
            succeeded: false,
            status: None,
        };
        let facts = RepetitionFacts {
            ended: true,
            assertions: vec![false],
            verifier: Some(unjudged),
            inputs_too_large: false,
        };
        assert_eq!(repetition(&facts), Some(false));
        let facts = RepetitionFacts {
            assertions: vec![true],
            ..facts
        };
        assert_eq!(repetition(&facts), None);
    }

    fn declared(params: Value) -> Vec<Parameter> {
        serde_json::from_value(params).unwrap()
    }

    #[test]
    fn dry_run_binds_whenever_the_boolean_is_declared() {
        let with = declared(json!([
            {"name": "dry_run", "type": "boolean", "default": false},
            {"name": "word", "type": "text"}
        ]));
        let without = declared(json!([{"name": "word", "type": "text"}]));
        for effects in [None, Some(Effects::None), Some(Effects::Local)] {
            assert_eq!(dry_run(effects, &with, None), Ok(true), "{effects:?}");
            assert_eq!(dry_run(effects, &without, None), Ok(false), "{effects:?}");
        }
        assert_eq!(dry_run(Some(Effects::External), &with, None), Ok(true));
        assert_eq!(
            dry_run(Some(Effects::External), &with, Some(&json!(true))),
            Ok(true)
        );
        let field = |result: Result<bool, ResultsDiagnostic>| result.unwrap_err().field;
        assert_eq!(
            field(dry_run(Some(Effects::External), &without, None)),
            None
        );
        for refused in [json!(false), json!("true"), json!(null)] {
            assert_eq!(
                field(dry_run(Some(Effects::Local), &with, Some(&refused))),
                Some("/params/dry_run".to_owned()),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_bound_dry_run_replaces_what_the_case_supplied() {
        let mut supplied = BTreeMap::from([
            ("dry_run".to_owned(), bind::Value::Boolean(false)),
            ("word".to_owned(), bind::Value::Text("hi".to_owned())),
        ]);
        bind_dry_run(&mut supplied, false);
        assert_eq!(supplied["dry_run"], bind::Value::Boolean(false));
        bind_dry_run(&mut supplied, true);
        assert_eq!(supplied["dry_run"], bind::Value::Boolean(true));
        assert_eq!(supplied["word"], bind::Value::Text("hi".to_owned()));
        let mut empty = BTreeMap::new();
        bind_dry_run(&mut empty, true);
        assert_eq!(empty.len(), 1);
    }
}
