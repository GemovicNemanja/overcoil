//! The executable digest's canonical form: `spec/format/canonical.schema.json`, built and
//! serialized as `spec/format/digests.md` says.
//!
//! Every member but `run_setting` and `schedule` is always present, with the frontmatter's
//! defaults materialized, and members are
//! declared in the byte order of their names, which is the order the serialization writes them
//! in. The bytes are the JSON Canonicalization Scheme (RFC 8785): one byte sequence per value,
//! so two files have the same digest exactly when their canonical forms are byte-for-byte equal.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frontmatter::{
    Cwd, DEFAULT_MAX_LENGTH, DEFAULT_MIN_LENGTH, DEFAULT_SUCCESS_EXIT_CODES,
    DEFAULT_TIMEOUT_SECONDS, EnvValue, Parameter, PathKind, Risk, RunSetting, Runner,
};
use crate::parse::Command;
use crate::schedule::CanonicalScheduleEntry;
use crate::yaml::MAX_INTEGER;

/// The canonical form version of a version 1 file, recorded in the `canonicalization` member.
/// Version 2's is [`v2::CANONICALIZATION_VERSION`](crate::v2::CANONICALIZATION_VERSION).
pub const CANONICALIZATION_VERSION: u32 = 1;

/// The value whose serialized bytes are hashed into the executable digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalForm {
    pub canonicalization: u32,
    pub cwd: CanonicalCwd,
    pub env: BTreeMap<String, EnvValue>,
    pub format: u32,
    pub id: String,
    pub params: Vec<CanonicalParameter>,
    pub profiles: Vec<String>,
    pub risk: Risk,
    pub run: CanonicalRun,
    /// Present only when the file's `run` differs from its default, so a file that leaves `run`
    /// out, or writes its default, keeps the bytes it had before the member existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_setting: Option<RunSetting>,
    /// Present only when the file has a schedule, so a file without one keeps the bytes it had
    /// before the member existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Vec<CanonicalScheduleEntry>>,
    pub success_exit_codes: Vec<u8>,
    pub timeout_seconds: u32,
}

/// The working directory with both members present; `workspace` is null for the absolute form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalCwd {
    pub path: String,
    pub workspace: Option<String>,
}

/// The Run block: its runner and its source, LF-normalized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalRun {
    pub runner: Runner,
    pub source: String,
}

/// A parameter declaration with every member of its type present and defaults materialized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum CanonicalParameter {
    #[serde(rename = "text")]
    Text {
        default: Option<String>,
        max_length: u32,
        min_length: u32,
        multiline: bool,
        name: String,
        pattern: Option<String>,
        sensitive: bool,
    },
    #[serde(rename = "enum")]
    Enum {
        default: Option<String>,
        name: String,
        sensitive: bool,
        values: Vec<String>,
    },
    #[serde(rename = "integer")]
    Integer {
        default: Option<i64>,
        max: Option<i64>,
        min: Option<i64>,
        name: String,
        sensitive: bool,
    },
    #[serde(rename = "boolean")]
    Boolean {
        default: Option<bool>,
        name: String,
        sensitive: bool,
    },
    #[serde(rename = "path")]
    Path {
        default: Option<String>,
        kind: PathKind,
        must_exist: bool,
        name: String,
        sensitive: bool,
    },
}

impl CanonicalForm {
    /// The canonical form of a parsed command: the behavior fields with every default
    /// materialized, in the written order of `params`, `profiles`, `success_exit_codes` and enum
    /// `values`.
    pub fn from_command(command: &Command) -> Self {
        let front = &command.frontmatter;
        Self {
            canonicalization: CANONICALIZATION_VERSION,
            cwd: match &front.cwd {
                Cwd::Absolute(path) => CanonicalCwd {
                    path: path.clone(),
                    workspace: None,
                },
                Cwd::Workspace { workspace, path } => CanonicalCwd {
                    path: path.clone(),
                    workspace: Some(workspace.clone()),
                },
            },
            env: front.env.clone().unwrap_or_default(),
            format: front.overcoil,
            id: front.id.clone(),
            params: front
                .params
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(CanonicalParameter::from)
                .collect(),
            profiles: front.profiles.clone().unwrap_or_default(),
            risk: front.risk,
            run: CanonicalRun {
                runner: command.run.runner,
                source: command.run.source.clone(),
            },
            run_setting: RunSetting::canonical(front.run, front.risk),
            schedule: crate::schedule::canonical(front.schedule.as_deref()),
            success_exit_codes: front
                .success_exit_codes
                .clone()
                .unwrap_or_else(|| DEFAULT_SUCCESS_EXIT_CODES.to_vec()),
            timeout_seconds: front.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS),
        }
    }

    /// The canonical bytes: the form as RFC 8785 JSON, which the executable digest hashes.
    pub fn to_bytes(&self) -> Vec<u8> {
        canonical_bytes(self)
    }

    /// The parameter-schema bytes: this form reduced to its `canonicalization`, `format` and
    /// `params` members and written by the same rules, which the parameter-schema digest hashes.
    pub fn schema_bytes(&self) -> Vec<u8> {
        canonical_bytes(&SchemaForm {
            canonicalization: self.canonicalization,
            format: self.format,
            params: &self.params,
        })
    }
}

/// The members of the canonical form the parameter-schema digest covers.
#[derive(Serialize)]
struct SchemaForm<'a> {
    canonicalization: u32,
    format: u32,
    params: &'a [CanonicalParameter],
}

/// A canonical value as RFC 8785 bytes.
fn canonical_bytes<T: Serialize>(value: &T) -> Vec<u8> {
    #[expect(
        clippy::expect_used,
        reason = "every member is a string-keyed map, an integer, a boolean, a string, null or a list of those, which always become a JSON value"
    )]
    let value = serde_json::to_value(value).expect("the canonical form is a JSON value");
    canonical_json(&value)
}

/// A JSON value in the serialization `spec/format/digests.md` defines: members sorted by the
/// bytes of their names, no insignificant whitespace, and strings escaped by its table. For a
/// document whose numbers are all integers within +-(2^53-1) this is RFC 8785, which is what the
/// other areas that hash or sign canonical bytes rely on.
pub fn canonical_json(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(value, &mut out, Order::Bytes);
    out
}

/// A JSON value's string form (`spec/format/value-schemas.md`, string form): RFC 8785, the JSON
/// Canonicalization Scheme, with members sorted by the UTF-16 code units of their names. It is a
/// `json` parameter's binding file and the form in which two `json` values compare. `None` when a
/// number anywhere in the value, in a member a schema declares or not, isn't an integer within
/// +-(2^53-1): such a value has no string form. A `json` value is valid exactly when
/// `ValueSchema::accepts` holds for it and it has a string form within the length bound.
pub fn json_string_form(value: &Value) -> Option<Vec<u8>> {
    integers_only(value).then(|| rfc8785(value))
}

/// RFC 8785 bytes of a value the format has already validated, such as the version 2 canonical
/// form, whose numbers validation has made integers within +-(2^53-1).
pub(crate) fn rfc8785(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(value, &mut out, Order::Utf16);
    out
}

/// Whether every number in a value, at any depth, is an integer within +-(2^53-1), as a value's
/// string form requires.
fn integers_only(value: &Value) -> bool {
    match value {
        Value::Number(number) => number
            .as_i64()
            .is_some_and(|n| (-MAX_INTEGER..=MAX_INTEGER).contains(&n)),
        Value::Array(items) => items.iter().all(integers_only),
        Value::Object(members) => members.values().all(integers_only),
        _ => true,
    }
}

/// How object members are sorted: version 1's canonical form sorts by the UTF-8 bytes of their
/// names, RFC 8785 by their UTF-16 code units. The two agree for names that are all ASCII.
#[derive(Clone, Copy)]
enum Order {
    Bytes,
    Utf16,
}

fn compare_names(order: Order, a: &str, b: &str) -> std::cmp::Ordering {
    match order {
        Order::Bytes => a.as_bytes().cmp(b.as_bytes()),
        Order::Utf16 => a.encode_utf16().cmp(b.encode_utf16()),
    }
}

impl From<&Parameter> for CanonicalParameter {
    fn from(parameter: &Parameter) -> Self {
        match parameter {
            Parameter::Text {
                name,
                sensitive,
                default,
                min_length,
                max_length,
                pattern,
                multiline,
                ..
            } => Self::Text {
                default: default.clone(),
                max_length: max_length.unwrap_or(DEFAULT_MAX_LENGTH),
                min_length: min_length.unwrap_or(DEFAULT_MIN_LENGTH),
                multiline: multiline.unwrap_or(false),
                name: name.clone(),
                pattern: pattern.clone(),
                sensitive: sensitive.unwrap_or(false),
            },
            Parameter::Enum {
                name,
                sensitive,
                default,
                values,
                ..
            } => Self::Enum {
                default: default.clone(),
                name: name.clone(),
                sensitive: sensitive.unwrap_or(false),
                values: values.clone(),
            },
            Parameter::Integer {
                name,
                sensitive,
                default,
                min,
                max,
                ..
            } => Self::Integer {
                default: *default,
                max: *max,
                min: *min,
                name: name.clone(),
                sensitive: sensitive.unwrap_or(false),
            },
            Parameter::Boolean {
                name,
                sensitive,
                default,
                ..
            } => Self::Boolean {
                default: *default,
                name: name.clone(),
                sensitive: sensitive.unwrap_or(false),
            },
            Parameter::Path {
                name,
                sensitive,
                default,
                must_exist,
                kind,
                ..
            } => {
                let kind = kind.unwrap_or(PathKind::Any);
                Self::Path {
                    default: default.clone(),
                    kind,
                    must_exist: must_exist.unwrap_or(false)
                        || matches!(kind, PathKind::File | PathKind::Directory),
                    name: name.clone(),
                    sensitive: sensitive.unwrap_or(false),
                }
            }
        }
    }
}

/// Writes a JSON value with no whitespace and the string escapes `spec/format/digests.md` lists,
/// with members sorted by `order`: the UTF-8 bytes of their names for version 1's canonical form,
/// their UTF-16 code units for RFC 8785's string form.
fn write_value(value: &Value, out: &mut Vec<u8>, order: Order) {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(number) => out.extend_from_slice(number.to_string().as_bytes()),
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_value(item, out, order);
            }
            out.push(b']');
        }
        Value::Object(members) => {
            let mut entries: Vec<(&String, &Value)> = members.iter().collect();
            entries.sort_by(|a, b| compare_names(order, a.0, b.0));
            out.push(b'{');
            for (index, (name, member)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_string(name, out);
                out.push(b':');
                write_value(member, out, order);
            }
            out.push(b'}');
        }
    }
}

fn write_string(text: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for ch in text.chars() {
        match ch {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '\r' => out.extend_from_slice(b"\\r"),
            control if (control as u32) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", control as u32).as_bytes());
            }
            other => {
                let mut buffer = [0; 4];
                out.extend_from_slice(other.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    out.push(b'"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn written(value: Value) -> String {
        String::from_utf8(canonical_json(&value)).unwrap()
    }

    #[test]
    fn members_sort_by_bytes_and_nothing_is_padded() {
        // Uppercase sorts before `_`, which sorts before lowercase, as bytes do.
        assert_eq!(
            written(json!({"b": [1, true, null], "a": {"z": -2, "A": 0, "_": ""}})),
            r#"{"a":{"A":0,"_":"","z":-2},"b":[1,true,null]}"#
        );
        assert_eq!(written(json!({})), "{}");
        assert_eq!(written(json!([])), "[]");
    }

    #[test]
    fn strings_escape_exactly_the_listed_characters() {
        assert_eq!(
            written(json!(
                "\" \\ \u{8} \t \n \u{c} \r \u{1} \u{1f} / \u{7f} \u{2028} é \u{1f600}"
            )),
            "\"\\\" \\\\ \\b \\t \\n \\f \\r \\u0001 \\u001f / \u{7f} \u{2028} é \u{1f600}\""
        );
    }

    /// `run_setting` is a member exactly when `run` differs from the default `risk` gives it:
    /// `touch_id` with `risk: low`, or `automatic` with any other `risk`.
    #[test]
    fn the_run_setting_is_a_member_only_off_its_default() {
        for risk in Risk::ALL {
            for written in [None, Some(RunSetting::Automatic), Some(RunSetting::TouchId)] {
                let expected = match (*risk, written) {
                    (Risk::Low, Some(RunSetting::TouchId)) => Some(RunSetting::TouchId),
                    (Risk::Confirm | Risk::Destructive, Some(RunSetting::Automatic)) => {
                        Some(RunSetting::Automatic)
                    }
                    _ => None,
                };
                assert_eq!(
                    RunSetting::canonical(written, *risk),
                    expected,
                    "{risk:?} {written:?}"
                );
            }
        }
        assert_eq!(RunSetting::in_force(None, Risk::Low), RunSetting::Automatic);
        assert_eq!(
            RunSetting::in_force(None, Risk::Destructive),
            RunSetting::TouchId
        );
    }

    #[test]
    fn the_schema_bytes_keep_the_versions_and_params_only() {
        let form = CanonicalForm {
            canonicalization: 1,
            cwd: CanonicalCwd {
                path: "/tmp".to_owned(),
                workspace: None,
            },
            env: BTreeMap::new(),
            format: 1,
            id: "x".to_owned(),
            params: vec![CanonicalParameter::Boolean {
                default: Some(true),
                name: "b".to_owned(),
                sensitive: false,
            }],
            profiles: vec!["p".to_owned()],
            risk: Risk::Low,
            run: CanonicalRun {
                runner: Runner::Argv,
                source: "[]".to_owned(),
            },
            run_setting: Some(RunSetting::TouchId),
            schedule: None,
            success_exit_codes: vec![0],
            timeout_seconds: 60,
        };
        assert_eq!(
            String::from_utf8(form.schema_bytes()).unwrap(),
            r#"{"canonicalization":1,"format":1,"params":[{"default":true,"name":"b","sensitive":false,"type":"boolean"}]}"#
        );
    }

    #[test]
    fn the_string_form_sorts_members_by_utf_16_code_units() {
        let value = json!({"\u{e000}": 1, "\u{10000}": 2, "b": [{"z": 0, "a": "\u{1}"}]});
        // U+10000 is the surrogate pair D800 DC00, which sorts before E000; UTF-8 bytes sort the
        // other way.
        assert_eq!(
            String::from_utf8(json_string_form(&value).unwrap()).unwrap(),
            "{\"b\":[{\"a\":\"\\u0001\",\"z\":0}],\"\u{10000}\":2,\"\u{e000}\":1}"
        );
        assert_eq!(
            String::from_utf8(canonical_json(&value)).unwrap(),
            "{\"b\":[{\"a\":\"\\u0001\",\"z\":0}],\"\u{e000}\":1,\"\u{10000}\":2}"
        );
    }

    /// A number that isn't an integer within +-(2^53-1) gives no string form, wherever it is,
    /// so no caller of the public API can write a non-canonical one.
    #[test]
    fn a_value_with_a_non_integer_has_no_string_form() {
        assert_eq!(
            json_string_form(
                &json!({"declared": 1, "undeclared": [{"x": 9_007_199_254_740_991_i64}]})
            ),
            Some(br#"{"declared":1,"undeclared":[{"x":9007199254740991}]}"#.to_vec())
        );
        for value in [
            json!({"declared": 1, "undeclared": 1.5}),
            json!([[2.0]]),
            json!(9_007_199_254_740_992_i64),
            json!(-9_007_199_254_740_992_i64),
            json!(u64::MAX),
        ] {
            assert_eq!(json_string_form(&value), None, "{value}");
        }
    }

    #[test]
    fn integers_are_plain_base_ten() {
        assert_eq!(
            written(json!([0, 9_007_199_254_740_991_i64, -1])),
            "[0,9007199254740991,-1]"
        );
    }
}
