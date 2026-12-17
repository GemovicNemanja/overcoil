//! Deterministic serialization of a command file (`ARCHITECTURE.md` §3.8): the same frontmatter and body
//! always yield the same bytes.
//!
//! The frontmatter is written in one style, so a generated file has no style to vary: members
//! in the schema's order, block mappings, flow lists for lists of scalars, a plain scalar only
//! where the YAML subset resolves it back to the same string, and a double-quoted scalar
//! everywhere else. The Run block and the prose are Markdown the caller already holds, so the
//! body is written as given.

use serde_json::{Map, Value};

use crate::frontmatter::{Frontmatter, Runner};
use crate::validate::TOP_LEVEL;
use crate::yaml::{Resolution, Value as YamlValue, resolve_plain};

/// The members of a parameter declaration, in the order they're written: the members every type
/// shares, then the type-specific ones in the schema's order.
const PARAMETER_MEMBERS: &[&str] = &[
    "name",
    "type",
    "description",
    "sensitive",
    "default",
    "min_length",
    "max_length",
    "pattern",
    "multiline",
    "values",
    "min",
    "max",
    "must_exist",
    "kind",
];
const CWD_MEMBERS: &[&str] = &["workspace", "path"];
/// A schedule entry's members, then a timing's and a missed-run policy's, each in the order the
/// scheduling grammar reads: what kind of thing it is first.
const SCHEDULE_MEMBERS: &[&str] = &["timing", "inputs", "missed", "overlap"];
const TIMING_MEMBERS: &[&str] = &[
    "kind",
    "local",
    "anchor",
    "every_seconds",
    "days",
    "times",
    "time_zone",
];
const MISSED_MEMBERS: &[&str] = &["policy", "max_lateness_seconds"];

/// A node about to be written: scalars already rendered, mappings in their written order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Yaml {
    Scalar(String),
    Sequence(Vec<Yaml>),
    Mapping(Vec<(String, Yaml)>),
    /// A one-line `{key: scalar}` mapping, the style of a secret reference.
    Flow(Vec<(String, String)>),
}

/// Writes a command file: the frontmatter between its `---` lines, then the body, which holds
/// the Markdown documentation and the Run section (see [`run_section`]).
pub fn serialize(frontmatter: &Frontmatter, body: &str) -> String {
    let mut out = String::from("---\n");
    for (key, value) in frontmatter_yaml(frontmatter) {
        write_member(&key, &value, 0, &mut out);
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

/// Writes a Run section: the `## Run` heading and one fenced block holding `source`, whose
/// lines are LF-terminated. The fence is backticks, one longer than the longest run of
/// backticks that starts a source line, so no source line can close it.
pub fn run_section(runner: Runner, source: &str) -> String {
    let longest = source
        .split('\n')
        .map(|line| line.bytes().take_while(|&b| b == b'`').count())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let mut out = format!("## Run\n\n{fence}{runner}\n{source}");
    if !source.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fence);
    out.push('\n');
    out
}

/// The frontmatter's members in the schema's order, each shaped for writing.
fn frontmatter_yaml(frontmatter: &Frontmatter) -> Vec<(String, Yaml)> {
    #[expect(
        clippy::expect_used,
        reason = "the frontmatter's members are strings, integers, booleans, string-keyed maps and lists of those, which always become a JSON value"
    )]
    let value = serde_json::to_value(frontmatter).expect("the frontmatter is a JSON value");
    let Value::Object(members) = value else {
        return Vec::new();
    };
    ordered(&members, TOP_LEVEL)
        .into_iter()
        .map(|(key, value)| (key.clone(), member_yaml(key, value)))
        .collect()
}

/// A top-level member shaped for writing: `cwd`, `params` and `env` in their schema's member
/// order and style, everything else generically.
pub(crate) fn member_yaml(key: &str, value: &Value) -> Yaml {
    match (key, value) {
        ("cwd", Value::Object(members)) => shaped(members, CWD_MEMBERS),
        ("params", Value::Array(items)) => Yaml::Sequence(
            items
                .iter()
                .map(|item| match item {
                    Value::Object(members) => shaped(members, PARAMETER_MEMBERS),
                    other => yaml(other),
                })
                .collect(),
        ),
        ("env", Value::Object(members)) => Yaml::Mapping(
            members
                .iter()
                .map(|(name, value)| {
                    let written = match value {
                        Value::Object(reference) => Yaml::Flow(
                            reference
                                .iter()
                                .map(|(key, slot)| (key.clone(), scalar(slot)))
                                .collect(),
                        ),
                        other => yaml(other),
                    };
                    (name.clone(), written)
                })
                .collect(),
        ),
        ("schedule", Value::Array(entries)) => Yaml::Sequence(
            entries
                .iter()
                .map(|entry| match entry {
                    Value::Object(members) => Yaml::Mapping(
                        ordered(members, SCHEDULE_MEMBERS)
                            .into_iter()
                            .map(|(key, value)| {
                                let written = match (key.as_str(), value) {
                                    ("timing", Value::Object(timing)) => {
                                        shaped(timing, TIMING_MEMBERS)
                                    }
                                    ("missed", Value::Object(missed)) => {
                                        shaped(missed, MISSED_MEMBERS)
                                    }
                                    _ => yaml(value),
                                };
                                (key.clone(), written)
                            })
                            .collect(),
                    ),
                    other => yaml(other),
                })
                .collect(),
        ),
        (_, other) => yaml(other),
    }
}

/// A schedule entry's `timing` shaped for writing, as [`member_yaml`] shapes it within
/// `schedule`: `kind` first, then the members the scheduling grammar reads after it.
pub(crate) fn timing_yaml(value: &Value) -> Yaml {
    match value {
        Value::Object(timing) => shaped(timing, TIMING_MEMBERS),
        other => yaml(other),
    }
}

/// A node written on one line in flow style, as it reads inside a flow collection: mappings in
/// braces and lists in brackets, scalars as [`write_member`] writes them.
pub(crate) fn flow_text(value: &Yaml) -> String {
    match value {
        Yaml::Scalar(text) => text.clone(),
        Yaml::Flow(entries) => {
            let mut out = String::new();
            write_flow(entries, &mut out);
            out
        }
        Yaml::Sequence(items) => {
            let items: Vec<String> = items.iter().map(flow_text).collect();
            format!("[{}]", items.join(", "))
        }
        Yaml::Mapping(entries) => {
            let entries: Vec<String> = entries
                .iter()
                .map(|(key, value)| format!("{}: {}", string(key), flow_text(value)))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
    }
}

/// A mapping with the named members first, in that order, then the rest sorted by name.
fn shaped(members: &Map<String, Value>, order: &[&str]) -> Yaml {
    Yaml::Mapping(
        ordered(members, order)
            .into_iter()
            .map(|(key, value)| (key.clone(), yaml(value)))
            .collect(),
    )
}

fn ordered<'m>(members: &'m Map<String, Value>, order: &[&str]) -> Vec<(&'m String, &'m Value)> {
    let mut entries: Vec<(&String, &Value)> = order
        .iter()
        .filter_map(|&name| members.get_key_value(name))
        .collect();
    let mut rest: Vec<(&String, &Value)> = members
        .iter()
        .filter(|(key, _)| !order.contains(&key.as_str()))
        .collect();
    rest.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    entries.extend(rest);
    entries
}

/// Any JSON value as YAML: mappings with members sorted by name, lists and scalars.
fn yaml(value: &Value) -> Yaml {
    match value {
        Value::Object(members) => shaped(members, &[]),
        Value::Array(items) => Yaml::Sequence(items.iter().map(yaml).collect()),
        other => Yaml::Scalar(scalar(other)),
    }
}

/// A scalar's written form: `null`, `true`, `false`, a number's digits, or a string plain or
/// double-quoted.
fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(true) => "true".to_owned(),
        Value::Bool(false) => "false".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => string(text),
        Value::Array(_) | Value::Object(_) => "null".to_owned(),
    }
}

/// A string written plain when the subset reads it back as the same string, otherwise
/// double-quoted.
fn string(text: &str) -> String {
    if plain_safe(text) {
        text.to_owned()
    } else {
        double_quoted(text)
    }
}

/// A plain scalar that no context can misread: ASCII letters, digits, spaces and `_-./` only,
/// starting with a letter, `/` or `_`, not ending in a space, and resolving to a string.
fn plain_safe(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/' || *b == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.' | b'/'))
        && !text.ends_with(' ')
        && matches!(resolve_plain(text), Resolution::Value(YamlValue::String(_)))
}

fn double_quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{85}' => out.push_str("\\N"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            control if control.is_control() => out.push_str(&format!("\\x{:02x}", control as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn spaces(indent: usize, out: &mut String) {
    for _ in 0..indent {
        out.push(' ');
    }
}

/// Writes `key:` at `indent` and its value, ending with a line feed.
pub(crate) fn write_member(key: &str, value: &Yaml, indent: usize, out: &mut String) {
    spaces(indent, out);
    out.push_str(&string(key));
    out.push(':');
    write_after_key(value, indent, out);
}

/// Writes a value after `key:` or after `-`, with nested lines at `indent + 2`.
fn write_after_key(value: &Yaml, indent: usize, out: &mut String) {
    match value {
        Yaml::Scalar(text) => {
            out.push(' ');
            out.push_str(text);
            out.push('\n');
        }
        Yaml::Flow(entries) => {
            out.push(' ');
            write_flow(entries, out);
            out.push('\n');
        }
        Yaml::Sequence(items) if items.iter().all(|item| matches!(item, Yaml::Scalar(_))) => {
            out.push(' ');
            write_flow_sequence(items, out);
            out.push('\n');
        }
        Yaml::Sequence(items) => {
            out.push('\n');
            for item in items {
                write_item(item, indent + 2, out);
            }
        }
        Yaml::Mapping(entries) if entries.is_empty() => out.push_str(" {}\n"),
        Yaml::Mapping(entries) => {
            out.push('\n');
            for (key, value) in entries {
                write_member(key, value, indent + 2, out);
            }
        }
    }
}

/// Writes a block sequence item at `indent`.
fn write_item(item: &Yaml, indent: usize, out: &mut String) {
    spaces(indent, out);
    out.push('-');
    match item {
        Yaml::Mapping(entries) if !entries.is_empty() => {
            for (index, (key, value)) in entries.iter().enumerate() {
                if index == 0 {
                    out.push(' ');
                    out.push_str(&string(key));
                    out.push(':');
                    write_after_key(value, indent + 2, out);
                } else {
                    write_member(key, value, indent + 2, out);
                }
            }
        }
        other => write_after_key(other, indent, out),
    }
}

fn write_flow(entries: &[(String, String)], out: &mut String) {
    out.push('{');
    for (index, (key, value)) in entries.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&string(key));
        out.push_str(": ");
        out.push_str(value);
    }
    out.push('}');
}

fn write_flow_sequence(items: &[Yaml], out: &mut String) {
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        if let Yaml::Scalar(text) = item {
            out.push_str(text);
        }
    }
    out.push(']');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn written(key: &str, value: Value) -> String {
        let mut out = String::new();
        write_member(key, &member_yaml(key, &value), 0, &mut out);
        out
    }

    #[test]
    fn strings_are_plain_only_when_the_subset_reads_them_back() {
        for plain in ["a", "Base command", "/tmp/x", "_x", "a.b-c/d", "x 1", "e1x"] {
            assert_eq!(string(plain), plain);
        }
        for quoted in [
            "", " a", "a ", "yes", "No", "null", "true", "~", "1", "-1", ".5", "1e5", "a: b",
            "a #b", "-a", "a,b", "[a]", "é", "a\nb", "\"", "\\", "a\tb", "@x", "`x",
        ] {
            assert!(string(quoted).starts_with('"'), "{quoted:?}");
        }
        assert_eq!(
            double_quoted("\"\\\n\r\t\u{85}\u{2028}\u{2029}\u{1}\u{7f}\u{9f}é"),
            "\"\\\"\\\\\\n\\r\\t\\N\\L\\P\\x01\\x7f\\x9fé\""
        );
    }

    #[test]
    fn collections_take_one_style_each() {
        assert_eq!(written("tags", json!([])), "tags: []\n");
        assert_eq!(written("tags", json!(["a", "yes"])), "tags: [a, \"yes\"]\n");
        assert_eq!(written("metadata", json!({})), "metadata: {}\n");
        assert_eq!(
            written(
                "metadata",
                json!({"z": 1, "a": {"b": [1, {"c": null}], "d": 1.5}})
            ),
            "metadata:\n  a:\n    b:\n      - 1\n      - c: null\n    d: 1.5\n  z: 1\n"
        );
        assert_eq!(
            written("metadata", json!({"a": [[1, 2], [[3]]]})),
            "metadata:\n  a:\n    - [1, 2]\n    -\n      - [3]\n"
        );
        assert_eq!(
            written("env", json!({"B": "x", "A": {"secret": "slot"}})),
            "env:\n  A: {secret: slot}\n  B: x\n"
        );
        assert_eq!(
            written("cwd", json!({"path": ".", "workspace": "home"})),
            "cwd:\n  workspace: home\n  path: \".\"\n"
        );
        assert_eq!(
            written(
                "params",
                json!([{"type": "text", "name": "word", "default": "hi", "max_length": 3}])
            ),
            "params:\n  - name: word\n    type: text\n    default: hi\n    max_length: 3\n"
        );
    }

    #[test]
    fn a_run_section_fence_outruns_the_source() {
        assert_eq!(
            run_section(Runner::Bash, "echo hi"),
            "## Run\n\n```bash\necho hi\n```\n"
        );
        assert_eq!(
            run_section(Runner::Argv, "[\"x\"]\n"),
            "## Run\n\n```argv\n[\"x\"]\n```\n"
        );
        assert_eq!(
            run_section(Runner::Bash, "````\n```\n"),
            "## Run\n\n`````bash\n````\n```\n`````\n"
        );
    }
}
