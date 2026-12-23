//! The frontmatter schema and the parameter rules: `spec/format/frontmatter.schema.json` and
//! `spec/format/frontmatter-2.schema.json`, `spec/format/diagnostics.md`,
//! `spec/format/parameters.md`, and for a version 2 file the runner rules of
//! `spec/format/runners.md`.
//!
//! The schema's keywords are applied by hand, member by member, because each failure must map
//! to the contract's code and span: a generic JSON Schema validator reports paths, not byte
//! spans, and orders failures its own way. Per value, only the first failing keyword in the
//! contract's order is reported.

use std::collections::HashSet;

use crate::diagnostic::{ByteSpan, Diagnostic, DiagnosticCode, Severity};
use crate::pattern;
use crate::schedule;
use crate::v2::Kind;
use crate::value_schema::{self, ValueSchema};
use crate::yaml::{Entry, Node, Value};

/// The format version a file declares, which decides the rules it's validated by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Version {
    One,
    Two,
}

impl Version {
    pub(crate) const fn number(self) -> i64 {
        match self {
            Self::One => 1,
            Self::Two => 2,
        }
    }
}

/// What the frontmatter validation produced.
pub(crate) struct Validation {
    pub diagnostics: Vec<Diagnostic>,
    /// The declared parameter names, or `None` when `params` isn't a list and references can't
    /// be checked.
    pub declared: Option<HashSet<String>>,
}

/// Validates a resolved frontmatter by the rules of `version`. `opening` is the opening `---`,
/// the span of a missing top-level member.
pub(crate) fn validate(root: &Node, opening: ByteSpan, version: Version) -> Validation {
    let mut validator = Validator::new(opening, version);
    let declared = validator.frontmatter(root);
    Validation {
        diagnostics: validator.diagnostics,
        declared,
    }
}

/// The rules of `spec/format/runners.md` for a version 2 command of a known kind: the members its
/// kind refuses or requires, and a work command's timeout. `opening` is the opening `---`.
pub(crate) fn runner_rules(root: &Node, opening: ByteSpan, kind: Kind) -> Vec<Diagnostic> {
    let Value::Mapping(entries) = &root.value else {
        return Vec::new();
    };
    let mut validator = Validator::new(opening, Version::Two);
    let (refused, required, name): (&[&str], &[&str], &str) = match kind {
        Kind::Work => (
            &[
                "ready",
                "ready_timeout_seconds",
                "stop_grace_seconds",
                "max_parallel",
            ],
            &["cwd"],
            "A work command",
        ),
        // The schema itself requires a service's `ready` and `timeout_seconds`.
        Kind::Service => (
            &["outputs", "exclusive", "max_parallel"],
            &["cwd"],
            "A service",
        ),
        Kind::Flow => (
            &[
                "cwd",
                "env",
                "profiles",
                "success_exit_codes",
                "outputs",
                "ready",
                "ready_timeout_seconds",
                "stop_grace_seconds",
                "lifetime",
                "exclusive",
                "effects",
            ],
            &["timeout_seconds"],
            "A flow",
        ),
    };
    for entry in entries {
        if refused.contains(&entry.key.as_str()) {
            // A service serves for its whole scope, so a name it held would keep every run
            // sharing it waiting until the scope ends; the message names what to write instead.
            let message = if kind == Kind::Service && entry.key == "exclusive" {
                "A service doesn\u{2019}t take `exclusive`: give its scope a lease, or name the resource \
                 in the `exclusive` of the work commands the scope\u{2019}s steps run."
                    .to_owned()
            } else {
                format!("{name} doesn\u{2019}t take `{}`.", entry.key)
            };
            validator.report(
                DiagnosticCode::MemberConflict,
                entry.key_span,
                &pointer("", &entry.key),
                message,
            );
        }
    }
    // A missing member isn't reported beside a near miss of one, and `lifetime: service` already
    // makes the schema require `timeout_seconds`.
    let service = matches!(
        Validator::member(entries, "lifetime").map(|node| &node.value),
        Some(Value::String(lifetime)) if lifetime == "service"
    );
    if !has_near_miss(entries, Version::Two) {
        for &member in required {
            let by_schema = service && SERVICE_REQUIRED.contains(&member);
            if !by_schema && Validator::member(entries, member).is_none() {
                validator.report(
                    DiagnosticCode::FieldMissing,
                    opening,
                    &pointer("", member),
                    format!("{name} declares `{member}`."),
                );
            }
        }
    }
    if kind == Kind::Work
        && let Some(timeout) = Validator::member(entries, "timeout_seconds")
        && let Value::Integer(seconds) = timeout.value
        && seconds > MAX_WORK_TIMEOUT
        && seconds <= MAX_TIMEOUT_2
    {
        validator.report(
            DiagnosticCode::ValueRange,
            timeout.span,
            "/timeout_seconds",
            format!(
                "A work command runs for at most {MAX_WORK_TIMEOUT} seconds; only a flow or a service may declare {seconds}."
            ),
        );
    }
    validator.diagnostics
}

/// The top-level members, in the schema's order, which is also the order they're serialized in.
pub(crate) const TOP_LEVEL: &[&str] = &[
    "overcoil",
    "id",
    "name",
    "title",
    "description",
    "tags",
    "risk",
    "run",
    "schedule",
    "buttons",
    "params",
    "cwd",
    "env",
    "profiles",
    "timeout_seconds",
    "success_exit_codes",
    "enabled",
    "metadata",
    "aliases",
    "cssclasses",
];
const REQUIRED: &[&str] = &["overcoil", "id", "name", "title", "risk", "cwd"];
/// The top-level members of a version 2 file, in the schema's order: version 1's, then the
/// members version 2 adds.
pub(crate) const TOP_LEVEL_2: &[&str] = &[
    "overcoil",
    "id",
    "name",
    "title",
    "description",
    "tags",
    "risk",
    "run",
    "schedule",
    "buttons",
    "params",
    "cwd",
    "env",
    "profiles",
    "timeout_seconds",
    "success_exit_codes",
    "enabled",
    "metadata",
    "aliases",
    "cssclasses",
    "outputs",
    "lifetime",
    "ready",
    "ready_timeout_seconds",
    "stop_grace_seconds",
    "exclusive",
    "effects",
    "max_parallel",
];
const REQUIRED_2: &[&str] = &["overcoil", "id", "name", "title", "risk"];
const LIFETIMES: &[&str] = &["run", "service"];
/// The members the schema requires of a service.
const SERVICE_REQUIRED: [&str; 2] = ["ready", "timeout_seconds"];
const EFFECTS: &[&str] = &["none", "local", "external"];
/// The largest `timeout_seconds` of a version 1 file and of a version 2 work command.
const MAX_WORK_TIMEOUT: i64 = 3600;
/// The largest `timeout_seconds` of a version 2 flow or service.
const MAX_TIMEOUT_2: i64 = 86400;
const RISKS: &[&str] = &["low", "high"];
/// The words `risk` had before `high`, which files may keep (`spec/format/parsing.md`, the risk).
const EARLIER_RISKS: &[&str] = &["confirm", "destructive"];
const RUN_SETTINGS: &[&str] = &["automatic", "touch_id"];
/// The values `buttons` takes, in the schema's order.
const BUTTONS: &[&str] = &["raycast", "stream_deck"];
const PARAMETER_TYPES: &[&str] = &["text", "enum", "integer", "boolean", "path"];
const PARAMETER_TYPES_2: &[&str] = &["text", "enum", "integer", "boolean", "path", "json"];
const PATH_KINDS: &[&str] = &["any", "file", "directory"];
const RESERVED_PARAMETER_NAMES: &[&str] = &["run_id", "result", "artifact_dir", "state_dir"];
pub(crate) const RESERVED_PARAMETER_NAMES_2: &[&str] = &[
    "run_id",
    "result",
    "artifact_dir",
    "state_dir",
    "input_dir",
    "flow_dir",
    "ready",
    "parent_run_id",
];
/// The name version 2 reserves for a `boolean` parameter (`spec/format/parameters.md`).
const DRY_RUN: &str = "dry_run";
const NIL_UUID: &str = "00000000-0000-0000-0000-000000000000";
const PARAMETER_BASE_MEMBERS: &[&str] = &["name", "type", "description", "sensitive", "default"];
const TEXT_MEMBERS: &[&str] = &["min_length", "max_length", "pattern", "multiline"];
const ENUM_MEMBERS: &[&str] = &["values"];
const INTEGER_MEMBERS: &[&str] = &["min", "max"];
const PATH_MEMBERS: &[&str] = &["must_exist", "kind"];
const PATH_MEMBERS_2: &[&str] = &["must_exist", "kind", "within"];
const JSON_MEMBERS: &[&str] = &["schema"];

const DEFAULT_MIN_LENGTH: i64 = crate::frontmatter::DEFAULT_MIN_LENGTH as i64;
const DEFAULT_MAX_LENGTH: i64 = crate::frontmatter::DEFAULT_MAX_LENGTH as i64;

/// Escapes a member name for an RFC 6901 pointer segment.
fn segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

pub(crate) fn pointer(base: &str, key: &str) -> String {
    format!("{base}/{}", segment(key))
}

pub(crate) fn scalar_len(text: &str) -> usize {
    text.chars().count()
}

// ----- the patterns the schema states ---------------------------------------------------------

fn no_control(text: &str) -> bool {
    text.chars().all(|c| !c.is_control())
}

fn no_control_except_breaks(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\t' || c == '\n' || !c.is_control())
}

pub(crate) fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

pub(crate) fn is_uuid(text: &str) -> bool {
    let groups = [8, 4, 4, 4, 12];
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == groups.len()
        && parts.iter().zip(groups).all(|(part, len)| {
            part.len() == len
                && part
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn is_env_name(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_secret_slot(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub(crate) fn is_parameter_name(text: &str) -> bool {
    text.len() <= 48 && is_secret_slot(text)
}

/// A one-at-a-time resource's name in `exclusive`: `^[a-z][a-z0-9_]{0,31}$`.
fn is_resource_name(text: &str) -> bool {
    text.len() <= 32 && is_secret_slot(text)
}

/// Whether a mapping holds a member `known` doesn't list.
pub(crate) fn has_unknown(entries: &[Entry], known: &[&str]) -> bool {
    entries
        .iter()
        .any(|entry| !known.contains(&entry.key.as_str()))
}

/// The top-level members a file of `version` defines.
pub(crate) const fn top_level(version: Version) -> &'static [&'static str] {
    match version {
        Version::One => TOP_LEVEL,
        Version::Two => TOP_LEVEL_2,
    }
}

/// What a top-level member a file of its version doesn't define is
/// (`spec/format/parsing.md`, properties the format doesn't define).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Undefined {
    /// A near miss of `member`, a member of the file's version.
    NearMiss { member: &'static str },
    /// A near miss of `member`, a member only another version defines.
    OtherVersion { member: &'static str },
    /// A property the format doesn't define, which it ignores.
    Ignored,
}

/// Judges `key`, a top-level member a file of `version` doesn't define: a near miss of a member
/// of its version, then of a member of any version, the closest first and the earlier member of
/// the schema's order among equally close ones; otherwise a property the format ignores.
pub(crate) fn undefined(key: &str, version: Version) -> Undefined {
    if let Some(member) = nearest(key, top_level(version)) {
        return Undefined::NearMiss { member };
    }
    match nearest(key, TOP_LEVEL_2) {
        Some(member) => Undefined::OtherVersion { member },
        None => Undefined::Ignored,
    }
}

/// The member of `members` nearest `key` within the near-miss bound: an edit distance of at
/// most 2 for a key of 5 or more characters and at most 1 for a shorter one, counted in
/// Unicode scalar values with ASCII letters compared without case.
fn nearest(key: &str, members: &[&'static str]) -> Option<&'static str> {
    let bound = if key.chars().count() >= 5 { 2 } else { 1 };
    let folded = key.to_ascii_lowercase();
    members
        .iter()
        .map(|&member| (restricted_edit_distance(&folded, member), member))
        .filter(|&(distance, _)| distance <= bound)
        .min_by_key(|&(distance, _)| distance)
        .map(|(_, member)| member)
}

/// The optimal string alignment distance, the restricted Damerau-Levenshtein distance: the
/// fewest insertions, deletions, substitutions and swaps of two adjacent characters that turn
/// `a` into `b`, where no character is edited after a swap moved it.
pub(crate) fn restricted_edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let width = b.len() + 1;
    let mut table = vec![0usize; (a.len() + 1) * width];
    let at = |i: usize, j: usize| i * width + j;
    for i in 0..=a.len() {
        table[at(i, 0)] = i;
    }
    for j in 0..=b.len() {
        table[at(0, j)] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (table[at(i - 1, j)] + 1)
                .min(table[at(i, j - 1)] + 1)
                .min(table[at(i - 1, j - 1)] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(table[at(i - 2, j - 2)] + 1);
            }
            table[at(i, j)] = best;
        }
    }
    table[at(a.len(), b.len())]
}

/// Whether a frontmatter holds a near miss of a member, of its version's or another's: the
/// members a near miss stands for may be the ones a rule finds missing.
pub(crate) fn has_near_miss(entries: &[Entry], version: Version) -> bool {
    entries.iter().any(|entry| {
        !top_level(version).contains(&entry.key.as_str())
            && undefined(&entry.key, version) != Undefined::Ignored
    })
}

/// The frontmatter with only the top-level members its version defines, the members every shape
/// is built from.
pub(crate) fn defined_members(root: &Node, version: Version) -> Node {
    let Value::Mapping(entries) = &root.value else {
        return root.clone();
    };
    Node {
        value: Value::Mapping(
            entries
                .iter()
                .filter(|entry| top_level(version).contains(&entry.key.as_str()))
                .cloned()
                .collect(),
        ),
        span: root.span,
    }
}

fn is_absolute_path(text: &str) -> bool {
    text.starts_with('/') && no_control(text)
}

fn is_workspace_path(text: &str) -> bool {
    !text.starts_with('/') && !text.is_empty() && no_control(text)
}

// ----- the validator ---------------------------------------------------------------------------

pub(crate) struct Validator {
    pub(crate) diagnostics: Vec<Diagnostic>,
    opening: ByteSpan,
    version: Version,
}

/// A predicate over a string and the message reported when it decides against the value.
pub(crate) type Check = (fn(&str) -> bool, &'static str);

/// A string member's keywords, in the order they're checked.
pub(crate) struct StringRule {
    pub(crate) min: usize,
    pub(crate) max: Option<usize>,
    pub(crate) max_bytes: Option<usize>,
    pub(crate) pattern: Option<Check>,
    pub(crate) not: Option<Check>,
}

impl StringRule {
    pub(crate) const fn any() -> Self {
        Self {
            min: 0,
            max: None,
            max_bytes: None,
            pattern: None,
            not: None,
        }
    }
}

impl Validator {
    pub(crate) fn new(opening: ByteSpan, version: Version) -> Self {
        Self {
            diagnostics: Vec::new(),
            opening,
            version,
        }
    }

    pub(crate) fn report(
        &mut self,
        code: DiagnosticCode,
        span: ByteSpan,
        field: &str,
        message: String,
    ) {
        self.diagnostics.push(Diagnostic {
            code,
            severity: Severity::Error,
            span,
            field: Some(field.to_owned()),
            message: Some(message),
        });
    }

    /// A note, which asks for no change.
    fn note(&mut self, code: DiagnosticCode, span: ByteSpan, field: &str, message: String) {
        self.diagnostics.push(Diagnostic {
            code,
            severity: Severity::Note,
            span,
            field: Some(field.to_owned()),
            message: Some(message),
        });
    }

    pub(crate) fn field_type(&mut self, node: &Node, field: &str, expected: &str) {
        self.report(
            DiagnosticCode::FieldType,
            node.span,
            field,
            format!("This value must be {expected}."),
        );
    }

    pub(crate) fn mapping<'n>(&mut self, node: &'n Node, field: &str) -> Option<&'n [Entry]> {
        match &node.value {
            Value::Mapping(entries) => Some(entries),
            _ => {
                self.field_type(node, field, "a mapping");
                None
            }
        }
    }

    pub(crate) fn sequence<'n>(&mut self, node: &'n Node, field: &str) -> Option<&'n [Node]> {
        match &node.value {
            Value::Sequence(items) => Some(items),
            _ => {
                self.field_type(node, field, "a list");
                None
            }
        }
    }

    pub(crate) fn integer(&mut self, node: &Node, field: &str) -> Option<i64> {
        match node.value {
            Value::Integer(value) => Some(value),
            _ => {
                self.field_type(node, field, "an integer");
                None
            }
        }
    }

    pub(crate) fn boolean(&mut self, node: &Node, field: &str) -> Option<bool> {
        match node.value {
            Value::Bool(value) => Some(value),
            _ => {
                self.field_type(node, field, "true or false");
                None
            }
        }
    }

    /// The string when every keyword holds; reports the first that doesn't.
    pub(crate) fn string<'n>(
        &mut self,
        node: &'n Node,
        field: &str,
        rule: &StringRule,
    ) -> Option<&'n str> {
        let Value::String(text) = &node.value else {
            self.field_type(node, field, "a string");
            return None;
        };
        self.string_rule(text, node.span, field, rule)
            .then_some(text)
    }

    pub(crate) fn string_rule(
        &mut self,
        text: &str,
        span: ByteSpan,
        field: &str,
        rule: &StringRule,
    ) -> bool {
        let len = scalar_len(text);
        if len < rule.min || rule.max.is_some_and(|max| len > max) {
            let bound = match rule.max {
                Some(max) => format!("between {} and {max}", rule.min),
                None => format!("at least {}", rule.min),
            };
            self.report(
                DiagnosticCode::ValueLength,
                span,
                field,
                format!("This value is {len} characters long; it must be {bound}."),
            );
            return false;
        }
        if let Some(max_bytes) = rule.max_bytes
            && text.len() > max_bytes
        {
            self.report(
                DiagnosticCode::ValueLength,
                span,
                field,
                format!(
                    "This value is {} bytes long; it must be at most {max_bytes} bytes.",
                    text.len()
                ),
            );
            return false;
        }
        if let Some((pattern, message)) = rule.pattern
            && !pattern(text)
        {
            self.report(DiagnosticCode::ValueFormat, span, field, message.to_owned());
            return false;
        }
        if let Some((forbidden, message)) = rule.not
            && forbidden(text)
        {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                span,
                field,
                message.to_owned(),
            );
            return false;
        }
        true
    }

    pub(crate) fn range(
        &mut self,
        node: &Node,
        value: i64,
        field: &str,
        min: i64,
        max: i64,
    ) -> bool {
        if value < min || value > max {
            self.report(
                DiagnosticCode::ValueRange,
                node.span,
                field,
                format!("This value is {value}; it must be between {min} and {max}."),
            );
            return false;
        }
        true
    }

    pub(crate) fn count(
        &mut self,
        node: &Node,
        len: usize,
        field: &str,
        min: usize,
        max: usize,
    ) -> bool {
        if len < min || len > max {
            self.report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                format!("This list holds {len} items; it must hold between {min} and {max}."),
            );
            return false;
        }
        true
    }

    /// Reports every item equal to an earlier one.
    pub(crate) fn unique(&mut self, items: &[Node], field: &str) {
        for (index, item) in items.iter().enumerate() {
            if items
                .iter()
                .take(index)
                .any(|earlier| earlier.value == item.value)
            {
                self.report(
                    DiagnosticCode::ListDuplicate,
                    item.span,
                    &format!("{field}/{index}"),
                    "This item repeats an earlier one; items must be distinct.".to_owned(),
                );
            }
        }
    }

    /// Whether an unknown member is most likely the rest of a value a comma split off: in a flow
    /// mapping, text after a comma is read as a new member's key, which has spaces in it and no
    /// value, as `{description: The day, which names it}` gives `which names it`.
    fn split_by_a_comma(entry: &Entry) -> bool {
        entry.value.value == Value::Null && entry.key.contains(char::is_whitespace)
    }

    /// Reports each member the mapping may not hold, suggesting the closest known name. A
    /// mapping with an unknown member doesn't also report a missing one: the unknown member is
    /// where the fix is, so the two checks together would describe one mistake twice.
    pub(crate) fn members(
        &mut self,
        entries: &[Entry],
        known: &[&str],
        required: &[&str],
        field: &str,
        span: ByteSpan,
        hint: &str,
    ) {
        let mut unknown = false;
        for entry in entries {
            if !known.contains(&entry.key.as_str()) {
                unknown = true;
                let suggestion = if Self::split_by_a_comma(entry) {
                    " A comma inside `{...}` starts a new member, so a value that holds one, such as a description, needs quotes.".to_owned()
                } else {
                    closest(&entry.key, known)
                        .map(|name| format!(" Did you mean `{name}`?"))
                        .unwrap_or_default()
                };
                self.report(
                    DiagnosticCode::FieldUnknown,
                    entry.key_span,
                    &pointer(field, &entry.key),
                    format!(
                        "`{}` isn\u{2019}t a member here.{suggestion} {hint}",
                        entry.key
                    ),
                );
            }
        }
        if unknown {
            return;
        }
        for &name in required {
            if !entries.iter().any(|entry| entry.key == name) {
                self.report(
                    DiagnosticCode::FieldMissing,
                    span,
                    &pointer(field, name),
                    format!("`{name}` is required here."),
                );
            }
        }
    }

    /// The top-level members: each one the file's version doesn't define is a near miss of a
    /// member, reported as unknown with the member it most likely means, or a property the
    /// format ignores, noted. A required member isn't reported missing beside a near miss, which
    /// is where the fix is, while an ignored property changes nothing.
    fn top_level_members(&mut self, entries: &[Entry]) {
        let known = top_level(self.version);
        let mut near_miss = false;
        for entry in entries {
            if known.contains(&entry.key.as_str()) {
                continue;
            }
            let key = &entry.key;
            let field = pointer("", key);
            let message = match undefined(key, self.version) {
                Undefined::NearMiss { member } => {
                    format!("`{key}` isn\u{2019}t a field. Did you mean `{member}`?")
                }
                Undefined::OtherVersion { member } if *key == member => format!(
                    "`{key}` is a field of format version 2, and this file declares version 1."
                ),
                Undefined::OtherVersion { member } => format!(
                    "`{key}` isn\u{2019}t a field. Did you mean `{member}`? It\u{2019}s a field of format version 2, and this file declares version 1."
                ),
                Undefined::Ignored => {
                    self.note(
                        DiagnosticCode::FieldIgnored,
                        entry.key_span,
                        &field,
                        format!(
                            "`{key}` isn\u{2019}t a field Overcoil reads, so it ignores it: it never changes what runs or what an approval covers."
                        ),
                    );
                    continue;
                }
            };
            near_miss = true;
            self.report(
                DiagnosticCode::FieldUnknown,
                entry.key_span,
                &field,
                message,
            );
        }
        if near_miss {
            return;
        }
        let required = match self.version {
            Version::One => REQUIRED,
            Version::Two => REQUIRED_2,
        };
        for &name in required {
            if !entries.iter().any(|entry| entry.key == name) {
                self.report(
                    DiagnosticCode::FieldMissing,
                    self.opening,
                    &pointer("", name),
                    format!("`{name}` is required here."),
                );
            }
        }
    }

    pub(crate) fn member<'n>(entries: &'n [Entry], key: &str) -> Option<&'n Node> {
        entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| &entry.value)
    }

    // ----- the frontmatter ----------------------------------------------------------------------

    fn frontmatter(&mut self, root: &Node) -> Option<HashSet<String>> {
        let entries = self.mapping(root, "")?;
        let known = top_level(self.version);
        self.top_level_members(entries);
        if self.version == Version::Two {
            self.service_members(entries);
        }
        let max_timeout = match self.version {
            Version::One => MAX_WORK_TIMEOUT,
            Version::Two => MAX_TIMEOUT_2,
        };
        let mut declared = Some(HashSet::new());
        let mut infos = Vec::new();
        let mut schedule = None;
        let mut buttons = None;
        for entry in entries {
            let node = &entry.value;
            let field = pointer("", &entry.key);
            if !known.contains(&entry.key.as_str()) {
                continue;
            }
            match entry.key.as_str() {
                "overcoil" => {
                    let version = self.version.number();
                    if let Some(value) = self.integer(node, &field)
                        && value != version
                    {
                        self.report(
                            DiagnosticCode::ValueNotAllowed,
                            node.span,
                            &field,
                            format!("The format version must be {version}, the version this file declares."),
                        );
                    }
                }
                "id" => {
                    self.string(
                        node,
                        &field,
                        &StringRule {
                            pattern: Some((is_uuid, "The id is a canonical lowercase UUID.")),
                            not: Some((
                                |s| s == NIL_UUID,
                                "The nil UUID can\u{2019}t identify a command.",
                            )),
                            ..StringRule::any()
                        },
                    );
                }
                "name" => {
                    self.string(
                        node,
                        &field,
                        &StringRule {
                            min: 1,
                            max: Some(64),
                            pattern: Some((
                                is_slug,
                                "The name is a lowercase slug: letters, digits and single hyphens.",
                            )),
                            ..StringRule::any()
                        },
                    );
                }
                "title" => {
                    self.string(
                        node,
                        &field,
                        &StringRule {
                            min: 1,
                            max: Some(80),
                            pattern: Some((
                                no_control,
                                "The title can\u{2019}t contain control characters.",
                            )),
                            ..StringRule::any()
                        },
                    );
                }
                "description" => {
                    self.string(
                        node,
                        &field,
                        &StringRule {
                            max: Some(4096),
                            pattern: Some((no_control_except_breaks, "The description can\u{2019}t contain control characters other than tabs and line feeds.")),
                            ..StringRule::any()
                        },
                    );
                }
                "tags" => self.string_list(
                    node,
                    &field,
                    32,
                    &StringRule {
                        min: 1,
                        max: Some(64),
                        pattern: Some((no_control, "A tag can\u{2019}t contain control characters.")),
                        ..StringRule::any()
                    },
                ),
                "risk" => self.enumeration_with_earlier(node, &field, RISKS, EARLIER_RISKS),
                "run" => self.enumeration(node, &field, RUN_SETTINGS),
                "schedule" => schedule = self.schedule(node, &field).map(|list| (node, list)),
                "buttons" => {
                    if self.buttons(node, &field) {
                        buttons = Some(node);
                    }
                }
                "params" => (declared, infos) = self.params(node, &field),
                "cwd" => self.cwd(node, &field),
                "env" => self.env(node, &field),
                "profiles" => self.string_list(
                    node,
                    &field,
                    16,
                    &StringRule {
                        min: 1,
                        max: Some(64),
                        pattern: Some((is_slug, "A profile name is a lowercase slug.")),
                        ..StringRule::any()
                    },
                ),
                "timeout_seconds" => {
                    if let Some(value) = self.integer(node, &field) {
                        self.range(node, value, &field, 1, max_timeout);
                    }
                }
                "success_exit_codes" => {
                    if let Some(items) = self.sequence(node, &field)
                        && self.count(node, items.len(), &field, 1, 256)
                    {
                        self.unique(items, &field);
                        for (index, item) in items.iter().enumerate() {
                            let item_field = format!("{field}/{index}");
                            if let Some(value) = self.integer(item, &item_field) {
                                self.range(item, value, &item_field, 0, 255);
                            }
                        }
                    }
                }
                "enabled" => {
                    self.boolean(node, &field);
                }
                "metadata" => {
                    self.mapping(node, &field);
                }
                "aliases" | "cssclasses" => self.inert_list(node, &field),
                "outputs" | "ready" => {
                    self.value_schema(node, &field, true);
                }
                "lifetime" => self.enumeration(node, &field, LIFETIMES),
                "ready_timeout_seconds" => {
                    if let Some(value) = self.integer(node, &field) {
                        self.range(node, value, &field, 1, 1800);
                    }
                }
                "stop_grace_seconds" => {
                    if let Some(value) = self.integer(node, &field) {
                        self.range(node, value, &field, 2, 60);
                    }
                }
                "exclusive" => self.string_list(
                    node,
                    &field,
                    8,
                    &StringRule {
                        pattern: Some((
                            is_resource_name,
                            "A resource name is lowercase letters, digits and underscores, starting with a letter, at most 32 long.",
                        )),
                        ..StringRule::any()
                    },
                ),
                "effects" => self.enumeration(node, &field, EFFECTS),
                "max_parallel" => {
                    if let Some(value) = self.integer(node, &field) {
                        self.range(node, value, &field, 1, 8);
                    }
                }
                _ => {}
            }
        }
        if let Some((node, list)) = schedule {
            self.schedule_rules(entries, node, &list, declared.as_ref(), &infos);
        }
        if let Some(node) = buttons {
            self.button_rules(entries, node);
        }
        declared
    }

    /// `buttons` against its schema: a list of one or two distinct values, each a kind of button.
    /// True when it passed, so the rules that relate it to other members judge it.
    fn buttons(&mut self, node: &Node, field: &str) -> bool {
        let before = self.diagnostics.len();
        if let Some(items) = self.sequence(node, field)
            && self.count(node, items.len(), field, 1, BUTTONS.len())
        {
            self.unique(items, field);
            for (index, item) in items.iter().enumerate() {
                self.enumeration(item, &format!("{field}/{index}"), BUTTONS);
            }
        }
        self.diagnostics.len() == before
    }

    /// The rule of `spec/format/parsing.md`, the buttons: a service, which no button runs, takes
    /// none. Judged over a member whose own schema passed.
    fn button_rules(&mut self, entries: &[Entry], node: &Node) {
        let service = self.version == Version::Two
            && matches!(
                Self::member(entries, "lifetime").map(|node| &node.value),
                Some(Value::String(lifetime)) if lifetime == "service"
            );
        if service {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                node.span,
                "/buttons",
                "A service runs only within a flow\u{2019}s scope, so no button can run it."
                    .to_owned(),
            );
        }
    }

    /// The rules of `spec/format/parsing.md`, the schedule, that relate the entries to the other
    /// members, judged over entries whose own schema passed. A command that can't be
    /// scheduled at all, because it declares a sensitive parameter or is a service, is reported
    /// once at the member, and its entries' inputs aren't judged; nor are they when
    /// `params` isn't a list. An entry with an input no parameter declares doesn't
    /// also report a missing one, as a mapping with an unknown member doesn't.
    fn schedule_rules(
        &mut self,
        entries: &[Entry],
        node: &Node,
        list: &[schedule::EntryInputs<'_>],
        declared: Option<&HashSet<String>>,
        infos: &[ParamInfo<'_>],
    ) {
        let params: &[Node] = match Self::member(entries, "params").map(|params| &params.value) {
            Some(Value::Sequence(items)) => items,
            _ => &[],
        };
        fn declares<'n>(item: &'n Node, member: &str) -> Option<&'n Value> {
            match &item.value {
                Value::Mapping(members) => {
                    Validator::member(members, member).map(|node| &node.value)
                }
                _ => None,
            }
        }
        let service = self.version == Version::Two
            && matches!(
                Self::member(entries, "lifetime").map(|node| &node.value),
                Some(Value::String(lifetime)) if lifetime == "service"
            );
        if service {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                node.span,
                "/schedule",
                "A service runs only within a flow\u{2019}s scope, so it can\u{2019}t have a schedule.".to_owned(),
            );
            return;
        }
        if params
            .iter()
            .any(|item| declares(item, "sensitive") == Some(&Value::Bool(true)))
        {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                node.span,
                "/schedule",
                "A sensitive parameter has no saved form, so a command that declares one can\u{2019}t have a schedule.".to_owned(),
            );
            return;
        }
        let Some(declared) = declared else {
            return;
        };
        let mut names: Vec<&str> = declared.iter().map(String::as_str).collect();
        names.sort_unstable();
        for entry in list {
            let inputs = match entry.inputs.map(|inputs| &inputs.value) {
                Some(Value::Mapping(members)) => members.as_slice(),
                _ if entry.absent => &[],
                _ => continue,
            };
            let inputs_field = pointer(&entry.field, "inputs");
            let mut unknown = false;
            for input in inputs {
                let field = pointer(&inputs_field, &input.key);
                if !declared.contains(&input.key) {
                    unknown = true;
                    let suggestion = closest(&input.key, &names)
                        .map(|name| format!(" Did you mean `{name}`?"))
                        .unwrap_or_default();
                    self.report(
                        DiagnosticCode::FieldUnknown,
                        input.key_span,
                        &field,
                        format!(
                            "No parameter is named `{}`.{suggestion} An input names a declared parameter.",
                            input.key
                        ),
                    );
                    continue;
                }
                let info = infos
                    .iter()
                    .find(|info| info.name.is_some_and(|(name, _)| name == input.key));
                if let Some(problem) = info.and_then(|info| input_problem(&info.kind, &input.value))
                {
                    self.report(
                        DiagnosticCode::ValueNotAllowed,
                        input.value.span,
                        &field,
                        format!(
                            "This input isn\u{2019}t a valid value for `{}`: {problem}.",
                            input.key
                        ),
                    );
                }
            }
            if unknown {
                continue;
            }
            for item in params {
                let Some(Value::String(name)) = declares(item, "name") else {
                    continue;
                };
                if declares(item, "default").is_some()
                    || inputs.iter().any(|input| &input.key == name)
                {
                    continue;
                }
                self.report(
                    DiagnosticCode::FieldMissing,
                    entry.inputs.unwrap_or(entry.entry).span,
                    &pointer(&inputs_field, name),
                    format!(
                        "`{name}` has no default, so the schedule gives it a value in `inputs`."
                    ),
                );
            }
        }
    }

    /// The schema's own rule for a service: with `lifetime: service`, `ready` and
    /// `timeout_seconds` are required. Like every missing member, they aren't reported beside a
    /// near miss of a member, which is where the fix is.
    fn service_members(&mut self, entries: &[Entry]) {
        let is_service = matches!(
            Self::member(entries, "lifetime").map(|node| &node.value),
            Some(Value::String(lifetime)) if lifetime == "service"
        );
        if !is_service || has_near_miss(entries, self.version) {
            return;
        }
        for name in SERVICE_REQUIRED {
            if Self::member(entries, name).is_none() {
                self.report(
                    DiagnosticCode::FieldMissing,
                    self.opening,
                    &pointer("", name),
                    format!("A service declares `{name}`."),
                );
            }
        }
    }

    pub(crate) fn enumeration(&mut self, node: &Node, field: &str, allowed: &[&str]) {
        self.enumeration_with_earlier(node, field, allowed, &[]);
    }

    /// An enumeration whose `earlier` values still read but are never offered in the message.
    fn enumeration_with_earlier(
        &mut self,
        node: &Node,
        field: &str,
        allowed: &[&str],
        earlier: &[&str],
    ) {
        if let Some(text) = self.string(node, field, &StringRule::any())
            && !allowed.contains(&text)
            && !earlier.contains(&text)
        {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                node.span,
                field,
                format!("`{text}` isn\u{2019}t one of {}.", allowed.join(", ")),
            );
        }
    }

    pub(crate) fn string_list(
        &mut self,
        node: &Node,
        field: &str,
        max_items: usize,
        rule: &StringRule,
    ) {
        let Some(items) = self.sequence(node, field) else {
            return;
        };
        if !self.count(node, items.len(), field, 0, max_items) {
            return;
        }
        self.unique(items, field);
        for (index, item) in items.iter().enumerate() {
            self.string(item, &format!("{field}/{index}"), rule);
        }
    }

    fn inert_list(&mut self, node: &Node, field: &str) {
        let Some(items) = self.sequence(node, field) else {
            return;
        };
        if !self.count(node, items.len(), field, 0, 64) {
            return;
        }
        for (index, item) in items.iter().enumerate() {
            self.string(
                item,
                &format!("{field}/{index}"),
                &StringRule {
                    max: Some(256),
                    ..StringRule::any()
                },
            );
        }
    }

    pub(crate) fn cwd(&mut self, node: &Node, field: &str) {
        match &node.value {
            Value::String(text) => {
                self.string_rule(
                    text,
                    node.span,
                    field,
                    &StringRule {
                        min: 1,
                        max: Some(4096),
                        max_bytes: Some(4096),
                        pattern: Some((is_absolute_path, "An absolute working directory starts with / and has no control characters; a workspace path is written as {workspace, path}.")),
                        ..StringRule::any()
                    },
                );
            }
            Value::Mapping(entries) => {
                self.members(
                    entries,
                    &["workspace", "path"],
                    &["workspace", "path"],
                    field,
                    node.span,
                    "A working directory holds only `workspace` and `path`.",
                );
                if let Some(workspace) = Self::member(entries, "workspace") {
                    self.string(
                        workspace,
                        &pointer(field, "workspace"),
                        &StringRule {
                            min: 1,
                            max: Some(64),
                            pattern: Some((is_slug, "A workspace name is a lowercase slug.")),
                            ..StringRule::any()
                        },
                    );
                }
                if let Some(path) = Self::member(entries, "path") {
                    self.string(
                        path,
                        &pointer(field, "path"),
                        &StringRule {
                            min: 1,
                            max: Some(4096),
                            max_bytes: Some(4096),
                            pattern: Some((is_workspace_path, "A workspace path is relative: it can\u{2019}t start with / or contain control characters.")),
                            ..StringRule::any()
                        },
                    );
                }
            }
            _ => self.field_type(
                node,
                field,
                "an absolute path or a {workspace, path} mapping",
            ),
        }
    }

    fn env(&mut self, node: &Node, field: &str) {
        let Some(entries) = self.mapping(node, field) else {
            return;
        };
        if entries.len() > 64 {
            self.report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                format!(
                    "`env` holds {} variables; it may hold at most 64.",
                    entries.len()
                ),
            );
            return;
        }
        for entry in entries {
            let entry_field = pointer(field, &entry.key);
            self.string_rule(
                &entry.key,
                entry.key_span,
                &entry_field,
                &StringRule {
                    min: 1,
                    max: Some(128),
                    pattern: Some((is_env_name, "A variable name is letters, digits and underscores, not starting with a digit.")),
                    not: Some((|s| s.starts_with("OC_"), "Names starting with OC_ belong to parameter bindings and the run\u{2019}s own variables.")),
                    ..StringRule::any()
                },
            );
            match &entry.value.value {
                Value::String(text) => {
                    self.string_rule(
                        text,
                        entry.value.span,
                        &entry_field,
                        &StringRule {
                            max: Some(4096),
                            ..StringRule::any()
                        },
                    );
                }
                Value::Mapping(members) => {
                    self.members(
                        members,
                        &["secret"],
                        &["secret"],
                        &entry_field,
                        entry.value.span,
                        "A secret reference holds only `secret`.",
                    );
                    if let Some(slot) = Self::member(members, "secret") {
                        self.string(
                            slot,
                            &pointer(&entry_field, "secret"),
                            &StringRule {
                                min: 1,
                                max: Some(64),
                                pattern: Some((is_secret_slot, "A secret slot is lowercase letters, digits and underscores, starting with a letter.")),
                                ..StringRule::any()
                            },
                        );
                    }
                }
                _ => self.field_type(
                    &entry.value,
                    &entry_field,
                    "a literal string or a {secret: <slot>} reference",
                ),
            }
        }
    }

    // ----- parameters ---------------------------------------------------------------------------

    /// The declared names, or none when `params` isn't a list, and what each parameter
    /// whose `type` passed constrains.
    fn params<'n>(
        &mut self,
        node: &'n Node,
        field: &str,
    ) -> (Option<HashSet<String>>, Vec<ParamInfo<'n>>) {
        let Some(items) = self.sequence(node, field) else {
            return (None, Vec::new());
        };
        let mut declared = HashSet::new();
        if !self.count(node, items.len(), field, 0, 32) {
            for item in items {
                if let Some(name) = declared_name(item) {
                    declared.insert(name.to_owned());
                }
            }
            return (Some(declared), Vec::new());
        }
        let mut infos: Vec<ParamInfo<'_>> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if let Some(name) = declared_name(item) {
                declared.insert(name.to_owned());
            }
            if let Some(info) = self.param(item, &format!("{field}/{index}")) {
                infos.push(info);
            }
        }
        self.param_rules(&infos);
        (Some(declared), infos)
    }

    fn param<'n>(&mut self, node: &'n Node, field: &str) -> Option<ParamInfo<'n>> {
        let entries = self.mapping(node, field)?;
        let type_field = pointer(field, "type");
        let types = match self.version {
            Version::One => PARAMETER_TYPES,
            Version::Two => PARAMETER_TYPES_2,
        };
        let Some(type_node) = Self::member(entries, "type") else {
            self.report(
                DiagnosticCode::FieldMissing,
                node.span,
                &type_field,
                format!("`type` is required: {}.", types.join(", ")),
            );
            return None;
        };
        let Value::String(type_name) = &type_node.value else {
            self.field_type(type_node, &type_field, "a string");
            return None;
        };
        if !types.contains(&type_name.as_str()) {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                type_node.span,
                &type_field,
                format!(
                    "`{type_name}` isn\u{2019}t a parameter type; use one of {}.",
                    types.join(", ")
                ),
            );
            return None;
        }
        let names_dry_run = matches!(
            Self::member(entries, "name").map(|name| &name.value),
            Some(Value::String(name)) if name == DRY_RUN
        );
        if self.version == Version::Two && names_dry_run && type_name != "boolean" {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                type_node.span,
                &type_field,
                "Verification binds `dry_run` to true, so a parameter of that name is a boolean."
                    .to_owned(),
            );
            return None;
        }
        let extra: &[&str] = match (type_name.as_str(), self.version) {
            ("text", _) => TEXT_MEMBERS,
            ("enum", _) => ENUM_MEMBERS,
            ("integer", _) => INTEGER_MEMBERS,
            ("path", Version::One) => PATH_MEMBERS,
            ("path", Version::Two) => PATH_MEMBERS_2,
            ("json", _) => JSON_MEMBERS,
            _ => &[],
        };
        let mut known: Vec<&str> = PARAMETER_BASE_MEMBERS.to_vec();
        known.extend_from_slice(extra);
        let mut required: Vec<&str> = vec!["name"];
        match type_name.as_str() {
            "enum" => required.push("values"),
            "json" => required.push("schema"),
            _ => {}
        }
        self.members(
            entries,
            &known,
            &required,
            field,
            node.span,
            &format!("A {type_name} parameter holds {}.", known.join(", ")),
        );

        let mut info = ParamInfo {
            field: field.to_owned(),
            name: None,
            sensitive: false,
            default: None,
            kind: match type_name.as_str() {
                "text" => ParamKind::Text {
                    min_length: None,
                    max_length: None,
                    pattern: None,
                    multiline: false,
                },
                "enum" => ParamKind::Enum { values: None },
                "integer" => ParamKind::Integer {
                    min: None,
                    max: None,
                },
                "path" => ParamKind::Path {
                    kind: "any",
                    must_exist: None,
                },
                "json" => ParamKind::Json { schema: None },
                _ => ParamKind::Boolean,
            },
        };
        let reserved = match self.version {
            Version::One => RESERVED_PARAMETER_NAMES,
            Version::Two => RESERVED_PARAMETER_NAMES_2,
        };
        for entry in entries {
            let member = &entry.value;
            let member_field = pointer(field, &entry.key);
            if !known.contains(&entry.key.as_str()) {
                continue;
            }
            match entry.key.as_str() {
                "name" => {
                    if let Some(name) = self.string(
                        member,
                        &member_field,
                        &StringRule {
                            pattern: Some((is_parameter_name, "A parameter name is lowercase letters, digits and underscores, starting with a letter, at most 48 long.")),
                            ..StringRule::any()
                        },
                    ) {
                        if reserved.contains(&name) {
                            self.report(
                                DiagnosticCode::ValueNotAllowed,
                                member.span,
                                &member_field,
                                "This name would bind one of the run\u{2019}s own OC_ variables.".to_owned(),
                            );
                        } else {
                            info.name = Some((name, member.span));
                        }
                    }
                }
                "description" => {
                    self.string(
                        member,
                        &member_field,
                        &StringRule {
                            max: Some(1024),
                            pattern: Some((no_control_except_breaks, "A description can\u{2019}t contain control characters other than tabs and line feeds.")),
                            ..StringRule::any()
                        },
                    );
                }
                "sensitive" => {
                    if let Some(value) = self.boolean(member, &member_field) {
                        if value && matches!(info.kind, ParamKind::Json { .. }) {
                            self.report(
                                DiagnosticCode::ValueNotAllowed,
                                member.span,
                                &member_field,
                                "A json value is delivered as a file, so a json parameter can\u{2019}t be sensitive.".to_owned(),
                            );
                        } else {
                            info.sensitive = value;
                        }
                    }
                }
                "default" => {
                    let valid = match &info.kind {
                        ParamKind::Integer { .. } => self.integer(member, &member_field).is_some(),
                        ParamKind::Boolean => self.boolean(member, &member_field).is_some(),
                        ParamKind::Json { .. } => true,
                        _ => self.string(member, &member_field, &StringRule::any()).is_some(),
                    };
                    if valid {
                        info.default = Some(member);
                    }
                }
                "min_length" | "max_length" => {
                    let (low, high) = if entry.key == "min_length" {
                        (0, 65536)
                    } else {
                        (1, 65536)
                    };
                    let value = self
                        .integer(member, &member_field)
                        .filter(|&value| self.range(member, value, &member_field, low, high));
                    if let ParamKind::Text {
                        min_length,
                        max_length,
                        ..
                    } = &mut info.kind
                    {
                        let slot = if entry.key == "min_length" {
                            min_length
                        } else {
                            max_length
                        };
                        *slot = value.map(|value| (value, member.span));
                    }
                }
                "pattern" => {
                    let valid = self.string(
                        member,
                        &member_field,
                        &StringRule {
                            min: 1,
                            max: Some(256),
                            ..StringRule::any()
                        },
                    );
                    if let (Some(text), ParamKind::Text { pattern, .. }) = (valid, &mut info.kind) {
                        *pattern = Some((text, member.span));
                    }
                }
                "multiline" => {
                    let value = self.boolean(member, &member_field);
                    if let (Some(value), ParamKind::Text { multiline, .. }) = (value, &mut info.kind)
                    {
                        *multiline = value;
                    }
                }
                "values" => {
                    let valid = self.enum_values(member, &member_field);
                    if let ParamKind::Enum { values } = &mut info.kind {
                        *values = valid;
                    }
                }
                "min" | "max" => {
                    let value = self.integer(member, &member_field);
                    if let ParamKind::Integer { min, max } = &mut info.kind {
                        let slot = if entry.key == "min" { min } else { max };
                        *slot = value.map(|value| (value, member.span));
                    }
                }
                "must_exist" => {
                    let value = self.boolean(member, &member_field);
                    if let (Some(value), ParamKind::Path { must_exist, .. }) = (value, &mut info.kind)
                    {
                        *must_exist = Some((value, member.span));
                    }
                }
                "within" => self.within(member, &member_field),
                "schema" => {
                    if self.value_schema(member, &member_field, false)
                        && let ParamKind::Json { schema } = &mut info.kind
                    {
                        *schema = value_schema::typed(member);
                    }
                }
                "kind" => {
                    let valid = self.string(member, &member_field, &StringRule::any());
                    if let Some(text) = valid {
                        if let Some(&name) = PATH_KINDS.iter().find(|&&k| k == text) {
                            if let ParamKind::Path { kind, .. } = &mut info.kind {
                                *kind = name;
                            }
                        } else {
                            self.report(
                                DiagnosticCode::ValueNotAllowed,
                                member.span,
                                &member_field,
                                format!("`{text}` isn\u{2019}t a path kind; use one of {}.", PATH_KINDS.join(", ")),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        Some(info)
    }

    /// A path parameter's `within`: one to sixteen roots, each written as `cwd` is.
    fn within(&mut self, node: &Node, field: &str) {
        let Some(items) = self.sequence(node, field) else {
            return;
        };
        if !self.count(node, items.len(), field, 1, 16) {
            return;
        }
        for (index, item) in items.iter().enumerate() {
            self.cwd(item, &format!("{field}/{index}"));
        }
    }

    /// The enum's values when the list and every item are valid.
    fn enum_values<'n>(&mut self, node: &'n Node, field: &str) -> Option<Vec<&'n str>> {
        let items = self.sequence(node, field)?;
        if !self.count(node, items.len(), field, 1, 64) {
            return None;
        }
        let before = self.diagnostics.len();
        self.unique(items, field);
        let mut values = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            if let Some(text) = self.string(
                item,
                &format!("{field}/{index}"),
                &StringRule {
                    min: 1,
                    max: Some(256),
                    pattern: Some((
                        no_control,
                        "An enum value can\u{2019}t contain control characters.",
                    )),
                    ..StringRule::any()
                },
            ) {
                values.push(text);
            }
        }
        (self.diagnostics.len() == before).then_some(values)
    }

    /// The rules between a parameter's members, and between parameters.
    fn param_rules(&mut self, infos: &[ParamInfo<'_>]) {
        for (index, info) in infos.iter().enumerate() {
            if let Some((name, name_span)) = info.name
                && infos
                    .iter()
                    .take(index)
                    .any(|earlier| earlier.name.is_some_and(|(other, _)| other == name))
            {
                self.report(
                    DiagnosticCode::ListDuplicate,
                    name_span,
                    &pointer(&info.field, "name"),
                    format!("`{name}` is already declared; parameter names are distinct."),
                );
            }
            match &info.kind {
                ParamKind::Text {
                    min_length,
                    max_length,
                    ..
                } => {
                    let low = min_length.map_or(DEFAULT_MIN_LENGTH, |(v, _)| v);
                    let high = max_length.map_or(DEFAULT_MAX_LENGTH, |(v, _)| v);
                    if let Some((_, span)) = min_length
                        && low > high
                    {
                        self.report(
                            DiagnosticCode::ParamConflict,
                            *span,
                            &pointer(&info.field, "min_length"),
                            format!("min_length {low} is above max_length {high}."),
                        );
                    }
                }
                ParamKind::Integer { min, max } => {
                    if let (Some((low, span)), Some((high, _))) = (min, max)
                        && low > high
                    {
                        self.report(
                            DiagnosticCode::ParamConflict,
                            *span,
                            &pointer(&info.field, "min"),
                            format!("min {low} is above max {high}."),
                        );
                    }
                }
                ParamKind::Path { kind, must_exist } => {
                    if let Some((false, span)) = must_exist
                        && *kind != "any"
                    {
                        self.report(
                            DiagnosticCode::ParamConflict,
                            *span,
                            &pointer(&info.field, "must_exist"),
                            format!("kind: {kind} implies that the path exists, so must_exist can\u{2019}t be false."),
                        );
                    }
                }
                _ => {}
            }
            if let ParamKind::Text {
                pattern: Some((pattern, span)),
                ..
            } = &info.kind
                && let Err(pattern::Error(reason)) = pattern::compile(pattern)
            {
                self.report(
                    DiagnosticCode::PatternInvalid,
                    *span,
                    &pointer(&info.field, "pattern"),
                    format!("The pattern isn\u{2019}t valid: {reason}."),
                );
            }
            let Some(default) = info.default else {
                continue;
            };
            let default_field = pointer(&info.field, "default");
            if info.sensitive {
                self.report(
                    DiagnosticCode::ParamConflict,
                    default.span,
                    &default_field,
                    "A sensitive parameter has no default, so it\u{2019}s supplied on every run."
                        .to_owned(),
                );
            }
            if let Some(problem) = default_problem(&info.kind, default) {
                self.report(
                    DiagnosticCode::ParamDefaultInvalid,
                    default.span,
                    &default_field,
                    format!(
                        "The default isn\u{2019}t a valid value for this parameter: {problem}."
                    ),
                );
            }
        }
    }
}

/// The known name within two edits of `key`, for a message's suggestion.
fn closest<'k>(key: &str, known: &[&'k str]) -> Option<&'k str> {
    known
        .iter()
        .map(|&name| (edit_distance(key, name), name))
        .filter(|&(distance, _)| distance <= 2)
        .min_by_key(|&(distance, _)| distance)
        .map(|(_, name)| name)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, &ca) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, &cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != cb);
            let insertion = current[j] + 1;
            let deletion = previous[j + 1] + 1;
            current.push(substitution.min(insertion).min(deletion));
        }
        previous = current;
    }
    previous.last().copied().unwrap_or(0)
}

/// The name a parameter entry declares: a mapping whose `name` is a string, whatever else is
/// wrong with it.
fn declared_name(node: &Node) -> Option<&str> {
    let Value::Mapping(entries) = &node.value else {
        return None;
    };
    match Validator::member(entries, "name").map(|n| &n.value) {
        Some(Value::String(name)) => Some(name),
        _ => None,
    }
}

struct ParamInfo<'n> {
    field: String,
    name: Option<(&'n str, ByteSpan)>,
    sensitive: bool,
    /// The default, when it has the type its declaration requires.
    default: Option<&'n Node>,
    kind: ParamKind<'n>,
}

/// A parameter's constraints, holding only the members that are themselves valid.
enum ParamKind<'n> {
    Text {
        min_length: Option<(i64, ByteSpan)>,
        max_length: Option<(i64, ByteSpan)>,
        pattern: Option<(&'n str, ByteSpan)>,
        multiline: bool,
    },
    Enum {
        values: Option<Vec<&'n str>>,
    },
    Integer {
        min: Option<(i64, ByteSpan)>,
        max: Option<(i64, ByteSpan)>,
    },
    Boolean,
    Path {
        kind: &'static str,
        must_exist: Option<(bool, ByteSpan)>,
    },
    /// The schema, when it has no error.
    Json {
        schema: Option<ValueSchema>,
    },
}

/// Why a schedule's input isn't a valid value for its parameter, as a default must be
/// one: of the type the declaration takes, then valid by the constraints that are valid.
fn input_problem(kind: &ParamKind<'_>, value: &Node) -> Option<String> {
    let typed = matches!(
        (kind, &value.value),
        (ParamKind::Integer { .. }, Value::Integer(_))
            | (ParamKind::Boolean, Value::Bool(_))
            | (ParamKind::Json { .. }, _)
            | (
                ParamKind::Text { .. } | ParamKind::Enum { .. } | ParamKind::Path { .. },
                Value::String(_),
            )
    );
    if !typed {
        let expected = match kind {
            ParamKind::Integer { .. } => "an integer",
            ParamKind::Boolean => "true or false",
            _ => "a string",
        };
        return Some(format!("it must be {expected}"));
    }
    default_problem(kind, value)
}

/// Why a typed default isn't a valid value, checked against the constraints that are valid.
fn default_problem(kind: &ParamKind<'_>, default: &Node) -> Option<String> {
    match (kind, &default.value) {
        (
            ParamKind::Text {
                min_length,
                max_length,
                pattern,
                multiline,
            },
            Value::String(text),
        ) => {
            let len = scalar_len(text);
            let low = min_length.map_or(DEFAULT_MIN_LENGTH, |(v, _)| v);
            let high = max_length.map_or(DEFAULT_MAX_LENGTH, |(v, _)| v);
            if i64::try_from(len).map_or(true, |len| len < low || len > high) {
                return Some(format!(
                    "it is {len} characters long, outside {low} to {high}"
                ));
            }
            if !multiline && text.contains(['\n', '\r']) {
                return Some("it contains a line break, and multiline is false".to_owned());
            }
            if let Some((pattern, _)) = pattern
                && let Ok(compiled) = pattern::compile(pattern)
                && !compiled.matches(text)
            {
                return Some("it doesn\u{2019}t match the pattern".to_owned());
            }
            None
        }
        (ParamKind::Enum { values }, Value::String(text)) => match values {
            Some(values) if !values.contains(&text.as_str()) => {
                Some("it isn\u{2019}t one of the declared values".to_owned())
            }
            _ => None,
        },
        (ParamKind::Integer { min, max }, Value::Integer(value)) => {
            if let Some((low, _)) = min
                && value < low
            {
                return Some(format!("it is below min {low}"));
            }
            if let Some((high, _)) = max
                && value > high
            {
                return Some(format!("it is above max {high}"));
            }
            None
        }
        (ParamKind::Path { .. }, Value::String(text)) => text
            .is_empty()
            .then(|| "a path has at least one character".to_owned()),
        (
            ParamKind::Json {
                schema: Some(schema),
            },
            _,
        ) => value_schema::value_problem(schema, &default.to_json()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comma_that_splits_a_flow_mapping_value_is_named() {
        let file = |description: &str| {
            format!(
                "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: low\ncwd: /tmp\nparams:\n  - {{name: day, type: text, description: {description}}}\n---\n\n# T\n\n## Run\n\n```argv\n[\"/bin/echo\", \"{{day}}\"]\n```\n"
            )
        };
        let split = crate::parse(file("The local day, which names the files.").as_bytes());
        let unknown = split
            .diagnostics
            .iter()
            .find(|d| d.code == DiagnosticCode::FieldUnknown)
            .expect("the split-off text is an unknown member");
        let message = unknown.message.as_deref().unwrap_or_default();
        assert!(message.contains("needs quotes"), "{message}");
        assert!(!message.contains("Did you mean"), "{message}");
        let quoted = crate::parse(file("\"The local day, which names the files.\"").as_bytes());
        assert!(quoted.is_valid(), "{:?}", quoted.diagnostics);
    }

    #[test]
    fn a_misspelled_member_names_the_member_and_an_ignored_property_is_a_note() {
        let file = |extra: &str| {
            format!(
                "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: low\ncwd: /tmp\n{extra}---\n\n# T\n\n## Run\n\n```argv\n[\"/bin/echo\"]\n```\n"
            )
        };
        let misspelled = crate::parse(file("shedule: []\n").as_bytes());
        assert!(!misspelled.is_valid());
        let [unknown] = misspelled.diagnostics.as_slice() else {
            panic!("{:?}", misspelled.diagnostics);
        };
        assert_eq!(unknown.code, DiagnosticCode::FieldUnknown);
        let message = unknown.message.as_deref().unwrap_or_default();
        assert!(message.contains("Did you mean `schedule`?"), "{message}");

        let tagged = crate::parse(file("tags: [a]\ncreated: 2026-12-17\n").as_bytes());
        assert!(tagged.is_valid(), "{:?}", tagged.diagnostics);
        let [ignored] = tagged.diagnostics.as_slice() else {
            panic!("{:?}", tagged.diagnostics);
        };
        assert_eq!(
            (ignored.code, ignored.severity),
            (DiagnosticCode::FieldIgnored, Severity::Note)
        );
    }

    #[test]
    fn the_schema_patterns_match_their_expressions() {
        assert!(is_slug("a-b1"));
        assert!(!is_slug("-a"));
        assert!(!is_slug("a--b"));
        assert!(!is_slug("A"));
        assert!(!is_slug(""));
        assert!(is_uuid("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d"));
        assert!(!is_uuid("4B3A2C1D-0E9F-4A8B-9C7D-6E5F4A3B2C1D"));
        assert!(!is_uuid("4b3a2c1d0e9f4a8b9c7d6e5f4a3b2c1d"));
        assert!(is_env_name("_A1"));
        assert!(!is_env_name("1A"));
        assert!(!is_env_name(""));
        assert!(is_secret_slot("a_1"));
        assert!(!is_secret_slot("_a"));
        assert!(is_parameter_name(&"a".repeat(48)));
        assert!(!is_parameter_name(&"a".repeat(49)));
        assert!(is_absolute_path("/"));
        assert!(!is_absolute_path("/a\u{7f}"));
        assert!(is_workspace_path("."));
        assert!(!is_workspace_path("/x"));
        assert!(no_control_except_breaks("a\tb\nc"));
        assert!(!no_control_except_breaks("a\rb"));
        assert!(!no_control("\u{85}"));
    }

    /// Members both frontmatter schemas declare that the parser doesn't accept yet, set aside
    /// from the comparison below, with the reason beside each. Empty: the parser accepts every
    /// member the schemas declare. The test fails once a list gains a name here, so each entry
    /// goes with its implementation.
    const SPEC_AHEAD_OF_THE_PARSER: &[&str] = &[];

    /// The member lists here are the schemas' own, so neither can drift from its schema.
    #[test]
    fn the_member_lists_are_the_schemas() {
        use overcoil_fixtures::{enum_matches, spec_json};
        let strings = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        for (known, required, schema) in [
            (TOP_LEVEL, REQUIRED, "format/frontmatter.schema.json"),
            (TOP_LEVEL_2, REQUIRED_2, "format/frontmatter-2.schema.json"),
        ] {
            let schema = spec_json(schema).unwrap();
            let declared = schema["properties"].as_object().unwrap();
            for ahead in SPEC_AHEAD_OF_THE_PARSER {
                assert!(declared.contains_key(*ahead), "{ahead} is in the schema");
                assert!(
                    !known.contains(ahead),
                    "{ahead} is parsed: drop it from the list"
                );
                assert!(!required.contains(ahead), "{ahead} is optional");
            }
            let members: Vec<serde_json::Value> = declared
                .keys()
                .filter(|key| !SPEC_AHEAD_OF_THE_PARSER.contains(&key.as_str()))
                .map(|key| serde_json::Value::from(key.as_str()))
                .collect();
            enum_matches(&strings(known), &serde_json::Value::Array(members)).unwrap();
            enum_matches(&strings(required), &schema["required"]).unwrap();
        }
        let schema = spec_json("format/frontmatter-2.schema.json").unwrap();
        enum_matches(
            &strings(LIFETIMES),
            &schema["properties"]["lifetime"]["enum"],
        )
        .unwrap();
        enum_matches(&strings(EFFECTS), &schema["properties"]["effects"]["enum"]).unwrap();
        let version_1 = spec_json("format/frontmatter.schema.json").unwrap();
        let buttons = &version_1["properties"]["buttons"];
        assert_eq!(buttons["items"]["$ref"], "#/$defs/button");
        enum_matches(&strings(BUTTONS), &version_1["$defs"]["button"]["enum"]).unwrap();
        let written: Vec<&str> = crate::Button::ALL.iter().map(|b| b.as_str()).collect();
        assert_eq!(
            written, BUTTONS,
            "Button is the schema's list, in its order"
        );
        assert_eq!(buttons["maxItems"], BUTTONS.len());
        assert_eq!(buttons["minItems"], 1);
        assert_eq!(buttons["uniqueItems"], true);
        enum_matches(
            &strings(PARAMETER_TYPES_2),
            &schema["$defs"]["parameter"]["properties"]["type"]["enum"],
        )
        .unwrap();
        enum_matches(&strings(&SERVICE_REQUIRED), &schema["then"]["required"]).unwrap();
    }

    /// The schedule's bounds and rules that no conformance case pins, each one step inside and
    /// one step outside, with the cascades its rules avoid.
    #[test]
    fn the_schedule_bounds_and_rules_hold_at_their_edges() {
        use DiagnosticCode::*;
        let entry = |timing: &str| format!("  - timing: {timing}");
        let daily = entry("{kind: daily, times: [\"09:00\"], time_zone: UTC}");
        let schedule = |lines: &[String]| format!("schedule:\n{}", lines.join("\n"));
        let times = |n: usize| {
            (0..n)
                .map(|hour| format!("\"{hour:02}:00\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let typed = "params:\n  - {name: count, type: integer, min: 1, default: 1}\n  - {name: flag, type: boolean, default: false}\n  - {name: pick, type: enum, values: [a, b], default: a}";
        let accepted: Vec<String> = vec![
            schedule(&vec![daily.clone(); 16]),
            schedule(&[entry(&format!(
                "{{kind: daily, times: [{}], time_zone: UTC}}",
                times(24)
            ))]),
            schedule(&[entry(
                "{kind: weekly, days: [monday, tuesday, wednesday, thursday, friday, saturday, sunday], times: [\"23:59\"], time_zone: America/Argentina/Buenos_Aires}",
            )]),
            schedule(&[entry(
                "{kind: interval, anchor: \"2026-11-24T08:00:00Z\", every_seconds: 61}",
            )]),
            schedule(&[entry(
                "{kind: interval, anchor: \"2026-11-24T08:00:00Z\", every_seconds: 31622400}",
            )]),
            schedule(&[entry(
                "{kind: once, local: \"2027-01-01T00:00:00\", time_zone: Etc/GMT+1}",
            )]),
            schedule(&[
                daily.clone(),
                "    missed: {policy: run_latest, max_lateness_seconds: 61}".to_owned(),
                "    overlap: skip_quietly".to_owned(),
            ]),
            format!(
                "{typed}\n{}",
                schedule(&[
                    daily.clone(),
                    "    inputs: {count: 1, flag: true, pick: b}".to_owned()
                ])
            ),
        ];
        for text in &accepted {
            assert_eq!(codes(text), vec![], "{text}");
        }
        let rejected: Vec<(String, Vec<(DiagnosticCode, &str)>)> = vec![
            (
                schedule(&vec![daily.clone(); 17]),
                vec![(ItemCount, "/schedule")],
            ),
            ("schedule: {}".to_owned(), vec![(FieldType, "/schedule")]),
            (
                schedule(&["  - inputs: {}".to_owned()]),
                vec![(FieldMissing, "/schedule/0/timing")],
            ),
            (
                schedule(&[entry(&format!(
                    "{{kind: daily, times: [{}], time_zone: UTC}}",
                    times(25).replace("\"24:00\"", "\"23:30\"")
                ))]),
                vec![(ItemCount, "/schedule/0/timing/times")],
            ),
            (
                schedule(&[entry(
                    "{kind: daily, times: [\"09:00\", \"09:00\"], time_zone: UTC}",
                )]),
                vec![(ListDuplicate, "/schedule/0/timing/times/1")],
            ),
            (
                schedule(&[entry("{kind: daily, times: [\"24:00\"], time_zone: UTC}")]),
                vec![(ValueFormat, "/schedule/0/timing/times/0")],
            ),
            (
                schedule(&[entry(
                    "{kind: weekly, days: [monday, monday], times: [\"09:00\"], time_zone: UTC}",
                )]),
                vec![(ListDuplicate, "/schedule/0/timing/days/1")],
            ),
            (
                schedule(&[entry(
                    "{kind: weekly, days: [someday], times: [\"09:00\"], time_zone: UTC}",
                )]),
                vec![(ValueNotAllowed, "/schedule/0/timing/days/0")],
            ),
            (
                schedule(&[entry(
                    "{kind: interval, anchor: \"2026-11-24T08:00:00Z\", every_seconds: 31622401}",
                )]),
                vec![(ValueRange, "/schedule/0/timing/every_seconds")],
            ),
            (
                schedule(&[entry(
                    "{kind: interval, anchor: \"2026-11-24T08:00:00\", every_seconds: 3600}",
                )]),
                vec![(ValueFormat, "/schedule/0/timing/anchor")],
            ),
            (
                schedule(&[entry(
                    "{kind: once, local: \"2027-01-01T00:00:00Z\", time_zone: UTC}",
                )]),
                vec![(ValueFormat, "/schedule/0/timing/local")],
            ),
            (
                schedule(&[entry(
                    "{kind: daily, times: [\"09:00\"], time_zone: Europe/}",
                )]),
                vec![(ValueFormat, "/schedule/0/timing/time_zone")],
            ),
            (
                schedule(&[entry("{kind: daily, times: [\"09:00\"]}")]),
                vec![(FieldMissing, "/schedule/0/timing/time_zone")],
            ),
            (
                schedule(&[entry(
                    "{kind: daily, times: [\"09:00\"], time_zone: UTC, days: [monday]}",
                )]),
                vec![(FieldUnknown, "/schedule/0/timing/days")],
            ),
            (
                schedule(&[entry("{times: [\"09:00\"], time_zone: UTC}")]),
                vec![(FieldMissing, "/schedule/0/timing/kind")],
            ),
            (
                schedule(&[daily.clone(), "    missed: {policy: run_latest}".to_owned()]),
                vec![(FieldMissing, "/schedule/0/missed/max_lateness_seconds")],
            ),
            (
                schedule(&[
                    daily.clone(),
                    "    missed: {policy: skip, max_lateness_seconds: 61}".to_owned(),
                ]),
                vec![(FieldUnknown, "/schedule/0/missed/max_lateness_seconds")],
            ),
            (
                schedule(&[
                    daily.clone(),
                    "    missed: {policy: run_latest, max_lateness_seconds: 60}".to_owned(),
                ]),
                vec![(ValueRange, "/schedule/0/missed/max_lateness_seconds")],
            ),
            (
                schedule(&[daily.clone(), "    overlap: wait".to_owned()]),
                vec![(ValueNotAllowed, "/schedule/0/overlap")],
            ),
            (
                schedule(&[daily.clone(), "    inputs: {Word: x}".to_owned()]),
                vec![(ValueFormat, "/schedule/0/inputs/Word")],
            ),
            (
                schedule(&[daily.clone(), "    inputs: {count: null}".to_owned()]),
                vec![(FieldType, "/schedule/0/inputs/count")],
            ),
            (
                schedule(&[daily.clone(), "    inputs: {count: [1.5]}".to_owned()]),
                vec![(FieldType, "/schedule/0/inputs/count/0")],
            ),
            (
                format!(
                    "{typed}\n{}",
                    schedule(&[
                        daily.clone(),
                        "    inputs: {count: 0, flag: \"true\", pick: c}".to_owned()
                    ])
                ),
                vec![
                    (ValueNotAllowed, "/schedule/0/inputs/count"),
                    (ValueNotAllowed, "/schedule/0/inputs/flag"),
                    (ValueNotAllowed, "/schedule/0/inputs/pick"),
                ],
            ),
            // Without a list of parameters, inputs aren't judged against them.
            (
                format!(
                    "params: {{}}\n{}",
                    schedule(&[daily.clone(), "    inputs: {x: 1}".to_owned()])
                ),
                vec![(FieldType, "/params")],
            ),
        ];
        for (text, expected) in &rejected {
            let expected: Vec<(DiagnosticCode, String)> = expected
                .iter()
                .map(|(code, field)| (*code, (*field).to_owned()))
                .collect();
            assert_eq!(codes(text), expected, "{text}");
        }
    }

    #[test]
    fn suggestions_come_from_close_names_only() {
        assert_eq!(closest("timeout", TOP_LEVEL), None);
        assert_eq!(closest("titel", TOP_LEVEL), Some("title"));
        assert_eq!(closest("slot", &["secret"]), None);
        assert_eq!(closest("secrets", &["secret"]), Some("secret"));
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("", "abc"), 3);
    }

    #[test]
    fn the_restricted_distance_counts_a_swap_once_and_never_edits_swapped_letters_again() {
        assert_eq!(restricted_edit_distance("rnu", "run"), 1);
        assert_eq!(restricted_edit_distance("shedule", "schedule"), 1);
        assert_eq!(restricted_edit_distance("", "abc"), 3);
        // The unrestricted distance is 2 (swap, then insert between the swapped letters); the
        // restricted one never edits a swapped pair again.
        assert_eq!(restricted_edit_distance("ca", "abc"), 3);
    }

    #[test]
    fn a_near_miss_is_within_its_bound_of_a_member_without_case() {
        use Undefined::*;
        for version in [Version::One, Version::Two] {
            // A key of 5 or more characters may be 2 edits away; a shorter one 1.
            assert_eq!(
                undefined("cwdir", version),
                NearMiss { member: "cwd" },
                "{version:?}"
            );
            assert_eq!(undefined("cwdirs", version), Ignored, "{version:?}");
            assert_eq!(
                undefined("rnu", version),
                NearMiss { member: "run" },
                "{version:?}"
            );
            assert_eq!(undefined("tilt", version), Ignored, "{version:?}");
            assert_eq!(
                undefined("TITLE", version),
                NearMiss { member: "title" },
                "{version:?}"
            );
        }
        assert_eq!(
            undefined("effects", Version::One),
            OtherVersion { member: "effects" }
        );
        assert_eq!(
            undefined("outptus", Version::One),
            OtherVersion { member: "outputs" }
        );
        assert_eq!(
            undefined("outptus", Version::Two),
            NearMiss { member: "outputs" }
        );
    }

    /// Two members within the bound of each other would make a typo of one read as the other,
    /// and the properties note editors write must stay outside every member's bound.
    #[test]
    fn no_member_or_note_editor_property_is_a_near_miss_of_another_member() {
        for &a in TOP_LEVEL_2 {
            for &b in TOP_LEVEL_2 {
                if a != b {
                    assert_eq!(nearest(a, &[b]), None, "{a} and {b}");
                }
            }
        }
        let properties = [
            "created",
            "updated",
            "modified",
            "date",
            "publish",
            "permalink",
            "author",
            "source",
            "status",
            "type",
            "category",
        ];
        for property in properties {
            for version in [Version::One, Version::Two] {
                assert_eq!(
                    undefined(property, version),
                    Undefined::Ignored,
                    "{property}"
                );
            }
        }
    }

    #[test]
    fn pointer_segments_are_escaped() {
        assert_eq!(pointer("", "a/b~c"), "/a~1b~0c");
    }

    /// Validates a valid frontmatter plus `extra`, which may replace its `name` or `cwd`, and
    /// returns each diagnostic's code and field.
    fn codes(extra: &str) -> Vec<(DiagnosticCode, String)> {
        let mut text =
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\ntitle: X\nrisk: low\n"
                .to_owned();
        for (key, default) in [("name", "name: x\n"), ("cwd", "cwd: /\n")] {
            if !extra.starts_with(&format!("{key}:")) {
                text.push_str(default);
            }
        }
        text.push_str(extra);
        text.push_str("\n---\n");
        let root =
            crate::yaml::parse_nested(text.as_bytes(), 4, text.len() - 4, crate::yaml::MAX_DEPTH)
                .unwrap_or_else(|error| panic!("{text}: {error:?}"));
        validate(&root, ByteSpan { start: 0, end: 3 }, Version::One)
            .diagnostics
            .into_iter()
            .map(|d| (d.code, d.field.unwrap_or_default()))
            .collect()
    }

    /// The bounds and rules of the schema and `parameters.md` that no conformance case pins:
    /// each one step inside its bound, and one step outside.
    #[test]
    fn bounds_and_rules_hold_at_their_edges() {
        use DiagnosticCode::*;
        let long = |n: usize| "x".repeat(n);
        let list = |n: usize, item: &str| {
            (0..n)
                .map(|i| format!("{item}{i}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let accepted: &[String] = &[
            format!("description: \"{}\"", long(4096)),
            format!("name: {}", long(64)),
            format!("tags: [{}]", list(32, "t")),
            format!("profiles: [{}]", list(16, "p")),
            format!(
                "env:\n{}",
                (0..64)
                    .map(|i| format!("  V{i}: x"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            format!("env:\n  V: \"{}\"", long(4096)),
            format!("env:\n  V: {{secret: {}}}", long(64)),
            format!("aliases: [{}]", list(64, "a")),
            format!("aliases: [\"{}\"]", long(256)),
            "cssclasses: [\"\"]".to_owned(),
            "success_exit_codes: [255, 0]".to_owned(),
            "timeout_seconds: 3600".to_owned(),
            format!(
                "cwd:\n  workspace: {}\n  path: \"{}\"",
                long(64),
                long(4096)
            ),
            format!(
                "params:\n  - name: {}\n    type: text\n    min_length: 65536\n    max_length: 65536",
                long(48)
            ),
            format!(
                "params:\n  - name: a\n    type: text\n    description: \"{}\"\n    pattern: \"{}\"",
                long(1024),
                long(256)
            ),
            format!(
                "params:\n  - name: a\n    type: text\n    min_length: 4096\n    default: \"{}\"",
                long(4096)
            ),
            format!(
                "params:\n  - name: a\n    type: enum\n    values: [{}]",
                list(64, "v")
            ),
            format!(
                "params:\n  - name: a\n    type: enum\n    values: [\"{}\"]",
                long(256)
            ),
            "params:\n  - name: a\n    type: integer\n    min: 3\n    max: 3\n    default: 3".to_owned(),
            "params:\n  - name: a\n    type: integer\n    min: -9007199254740991\n    max: 9007199254740991".to_owned(),
            "params:\n  - name: a\n    type: path\n    kind: file\n    must_exist: true".to_owned(),
            "params:\n  - name: a\n    type: path\n    kind: any\n    must_exist: false\n    default: \"~/x\"".to_owned(),
            "params:\n  - name: a\n    type: boolean\n    default: false\n    sensitive: false".to_owned(),
            "buttons: [raycast]".to_owned(),
            "buttons: [stream_deck, raycast]".to_owned(),
            "params:\n  - name: a\n    type: text\n    max_length: 1\n    default: \"\u{1f600}\""
                .to_owned(),
        ];
        for text in accepted {
            assert_eq!(codes(text), vec![], "{text}");
        }
        let rejected: &[(String, DiagnosticCode, &str)] = &[
            (
                format!("description: \"{}\"", long(4097)),
                ValueLength,
                "/description",
            ),
            (
                "description: \"a\\rb\"".to_owned(),
                ValueFormat,
                "/description",
            ),
            (format!("name: {}", long(65)), ValueLength, "/name"),
            (format!("tags: [{}]", list(33, "t")), ItemCount, "/tags"),
            ("tags: [\"\"]".to_owned(), ValueLength, "/tags/0"),
            ("tags: [a, a]".to_owned(), ListDuplicate, "/tags/1"),
            (
                format!("profiles: [{}]", list(17, "p")),
                ItemCount,
                "/profiles",
            ),
            ("profiles: [P]".to_owned(), ValueFormat, "/profiles/0"),
            (
                format!(
                    "env:\n{}",
                    (0..65)
                        .map(|i| format!("  V{i}: x"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                ItemCount,
                "/env",
            ),
            (
                format!("env:\n  V: \"{}\"", long(4097)),
                ValueLength,
                "/env/V",
            ),
            ("env:\n  \"9V\": x".to_owned(), ValueFormat, "/env/9V"),
            (
                format!("env:\n  V: {{secret: {}}}", long(65)),
                ValueLength,
                "/env/V/secret",
            ),
            (
                "env:\n  V: {secret: Slot}".to_owned(),
                ValueFormat,
                "/env/V/secret",
            ),
            ("env:\n  V: 1".to_owned(), FieldType, "/env/V"),
            (
                format!("aliases: [{}]", list(65, "a")),
                ItemCount,
                "/aliases",
            ),
            (
                format!("cssclasses: [\"{}\"]", long(257)),
                ValueLength,
                "/cssclasses/0",
            ),
            (
                "success_exit_codes: [0, 256]".to_owned(),
                ValueRange,
                "/success_exit_codes/1",
            ),
            (
                "success_exit_codes: [1, 1]".to_owned(),
                ListDuplicate,
                "/success_exit_codes/1",
            ),
            (
                format!("success_exit_codes: [{}]", list(257, "")),
                ItemCount,
                "/success_exit_codes",
            ),
            (
                "timeout_seconds: 3601".to_owned(),
                ValueRange,
                "/timeout_seconds",
            ),
            ("enabled: 1".to_owned(), FieldType, "/enabled"),
            ("buttons: raycast".to_owned(), FieldType, "/buttons"),
            ("buttons: []".to_owned(), ItemCount, "/buttons"),
            (
                "buttons: [raycast, stream_deck, raycast]".to_owned(),
                ItemCount,
                "/buttons",
            ),
            (
                "buttons: [raycast, raycast]".to_owned(),
                ListDuplicate,
                "/buttons/1",
            ),
            (
                "buttons: [Raycast]".to_owned(),
                ValueNotAllowed,
                "/buttons/0",
            ),
            ("metadata: []".to_owned(), FieldType, "/metadata"),
            (
                format!("cwd:\n  workspace: {}\n  path: x", long(65)),
                ValueLength,
                "/cwd/workspace",
            ),
            (
                "cwd:\n  workspace: Home\n  path: x".to_owned(),
                ValueFormat,
                "/cwd/workspace",
            ),
            (
                format!("cwd:\n  workspace: home\n  path: \"{}\"", long(4097)),
                ValueLength,
                "/cwd/path",
            ),
            (
                "cwd:\n  workspace: home\n  path: \"\"".to_owned(),
                ValueLength,
                "/cwd/path",
            ),
            (
                format!("cwd: \"/{}\"", "\u{e9}".repeat(2048)),
                ValueLength,
                "/cwd",
            ),
            ("cwd: 1".to_owned(), FieldType, "/cwd"),
            (
                format!("params:\n  - name: {}\n    type: text", long(49)),
                ValueFormat,
                "/params/0/name",
            ),
            (
                "params:\n  - name: a\n    type: text\n    min_length: 65537".to_owned(),
                ValueRange,
                "/params/0/min_length",
            ),
            (
                "params:\n  - name: a\n    type: text\n    max_length: 0".to_owned(),
                ValueRange,
                "/params/0/max_length",
            ),
            (
                "params:\n  - name: a\n    type: text\n    min_length: 4097".to_owned(),
                ParamConflict,
                "/params/0/min_length",
            ),
            (
                format!(
                    "params:\n  - name: a\n    type: text\n    description: \"{}\"",
                    long(1025)
                ),
                ValueLength,
                "/params/0/description",
            ),
            (
                "params:\n  - name: a\n    type: text\n    pattern: \"\"".to_owned(),
                ValueLength,
                "/params/0/pattern",
            ),
            (
                "params:\n  - name: a\n    type: text\n    max_length: 2\n    default: abc"
                    .to_owned(),
                ParamDefaultInvalid,
                "/params/0/default",
            ),
            (
                "params:\n  - name: a\n    type: text\n    min_length: 2\n    default: a"
                    .to_owned(),
                ParamDefaultInvalid,
                "/params/0/default",
            ),
            (
                "params:\n  - name: a\n    type: text\n    default: 1".to_owned(),
                FieldType,
                "/params/0/default",
            ),
            (
                format!(
                    "params:\n  - name: a\n    type: enum\n    values: [{}]",
                    list(65, "v")
                ),
                ItemCount,
                "/params/0/values",
            ),
            (
                "params:\n  - name: a\n    type: enum\n    values: []".to_owned(),
                ItemCount,
                "/params/0/values",
            ),
            (
                "params:\n  - name: a\n    type: enum\n    values: [a, a]".to_owned(),
                ListDuplicate,
                "/params/0/values/1",
            ),
            (
                "params:\n  - name: a\n    type: enum\n    values: [\"a\\tb\"]".to_owned(),
                ValueFormat,
                "/params/0/values/0",
            ),
            (
                format!(
                    "params:\n  - name: a\n    type: enum\n    values: [\"{}\"]",
                    long(257)
                ),
                ValueLength,
                "/params/0/values/0",
            ),
            (
                "params:\n  - name: a\n    type: integer\n    min: 4\n    max: 3".to_owned(),
                ParamConflict,
                "/params/0/min",
            ),
            (
                "params:\n  - name: a\n    type: integer\n    min: 4\n    default: 3".to_owned(),
                ParamDefaultInvalid,
                "/params/0/default",
            ),
            (
                "params:\n  - name: a\n    type: integer\n    max: 2\n    default: 3".to_owned(),
                ParamDefaultInvalid,
                "/params/0/default",
            ),
            (
                "params:\n  - name: a\n    type: integer\n    min: 1.5".to_owned(),
                FieldType,
                "/params/0/min",
            ),
            (
                "params:\n  - name: a\n    type: boolean\n    default: \"true\"".to_owned(),
                FieldType,
                "/params/0/default",
            ),
            (
                "params:\n  - name: a\n    type: path\n    default: \"\"".to_owned(),
                ParamDefaultInvalid,
                "/params/0/default",
            ),
            (
                "params:\n  - name: a\n    type: path\n    kind: directory\n    must_exist: false"
                    .to_owned(),
                ParamConflict,
                "/params/0/must_exist",
            ),
            (
                "params:\n  - name: a\n    type: path\n    kind: folder".to_owned(),
                ValueNotAllowed,
                "/params/0/kind",
            ),
            (
                "params:\n  - name: a\n    type: path\n    must_exist: yes_".to_owned(),
                FieldType,
                "/params/0/must_exist",
            ),
            (
                "params:\n  - name: a\n    type: boolean\n    sensitive: 1".to_owned(),
                FieldType,
                "/params/0/sensitive",
            ),
            (
                "params:\n  - type: text".to_owned(),
                FieldMissing,
                "/params/0/name",
            ),
            (
                "params:\n  - name: a".to_owned(),
                FieldMissing,
                "/params/0/type",
            ),
            ("params:\n  - a".to_owned(), FieldType, "/params/0"),
            ("params: {}".to_owned(), FieldType, "/params"),
        ];
        for (text, code, field) in rejected {
            assert_eq!(codes(text), vec![(*code, (*field).to_owned())], "{text}");
        }
    }

    /// A default is checked only against the constraints that are themselves valid, and a
    /// `type` failure stops the parameter's other checks.
    #[test]
    fn invalid_constraints_do_not_judge_a_default() {
        use DiagnosticCode::*;
        let text =
            "params:\n  - name: a\n    type: text\n    max_length: 0\n    default: abc".to_owned();
        assert_eq!(
            codes(&text),
            vec![(ValueRange, "/params/0/max_length".to_owned())]
        );
        let text =
            "params:\n  - name: a\n    type: enum\n    values: [a, a]\n    default: b".to_owned();
        assert_eq!(
            codes(&text),
            vec![(ListDuplicate, "/params/0/values/1".to_owned())]
        );
        let text =
            "params:\n  - name: a\n    type: text\n    pattern: \"(\"\n    default: abc".to_owned();
        assert_eq!(
            codes(&text),
            vec![(PatternInvalid, "/params/0/pattern".to_owned())]
        );
        let text = "params:\n  - name: a\n    type: 1\n    default: 1\n    values: 1".to_owned();
        assert_eq!(codes(&text), vec![(FieldType, "/params/0/type".to_owned())]);
    }

    /// In version 1 as in version 2, a member the parameter's type doesn't declare is reported as
    /// unknown and takes part in no other rule (`spec/format/diagnostics.md`, unknown members),
    /// so a value another type would reject isn't also reported for its type.
    #[test]
    fn an_unknown_parameter_member_is_reported_alone() {
        use DiagnosticCode::*;
        for (text, field) in [
            (
                "params:\n  - name: a\n    type: text\n    min: x",
                "/params/0/min",
            ),
            (
                "params:\n  - name: a\n    type: text\n    values: 3",
                "/params/0/values",
            ),
            (
                "params:\n  - name: a\n    type: integer\n    pattern: 1",
                "/params/0/pattern",
            ),
        ] {
            assert_eq!(
                codes(text),
                vec![(FieldUnknown, field.to_owned())],
                "{text}"
            );
        }
    }
}
