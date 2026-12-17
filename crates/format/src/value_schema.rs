//! Value schemas, version 2's bounded subset of JSON Schema: `spec/format/value-schemas.md` and
//! `$defs/value_schema` in `spec/format/frontmatter-2.schema.json`.
//!
//! A command's `outputs`, a service's `ready` and a `json` parameter's `schema` each hold one.
//! The validator reports a schema's problems as diagnostics; [`ValueSchema`] is the shape of a
//! schema with none, which decides whether a value is valid and where a pointer resolves.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::canonical::json_string_form;
use crate::diagnostic::{ByteSpan, DiagnosticCode};
use crate::pattern;
use crate::validate::{StringRule, Validator, pointer, scalar_len};
use crate::yaml::{Entry, MAX_INTEGER, Node};

/// The longest string form a `json` value may have, in bytes (`spec/format/parameters.md`).
pub const MAX_JSON_VALUE_BYTES: usize = 1_048_576;

const TYPES: &[&str] = &["string", "integer", "boolean", "array", "object"];
const STRING_KEYWORDS: &[&str] = &["type", "enum", "minLength", "maxLength", "pattern"];
const INTEGER_KEYWORDS: &[&str] = &["type", "enum", "minimum", "maximum"];
const BOOLEAN_KEYWORDS: &[&str] = &["type"];
const ARRAY_KEYWORDS: &[&str] = &["type", "items", "minItems", "maxItems"];
const OBJECT_KEYWORDS: &[&str] = &["type", "properties", "required"];
const ARRAY_REQUIRED: &[&str] = &["items", "maxItems"];
const MAX_LENGTH_BOUND: i64 = 1_048_576;
const MAX_ITEM_BOUND: i64 = 1000;

/// A value schema with no error: exactly one `type` and only that type's keywords, each as the
/// file writes it. Serialized, it is the schema as written, which the canonical form takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ValueSchema {
    #[serde(rename = "string")]
    String {
        #[serde(rename = "enum", default, skip_serializing_if = "Option::is_none")]
        values: Option<Vec<String>>,
        #[serde(rename = "minLength", default, skip_serializing_if = "Option::is_none")]
        min_length: Option<u64>,
        #[serde(rename = "maxLength", default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
    },
    #[serde(rename = "integer")]
    Integer {
        #[serde(rename = "enum", default, skip_serializing_if = "Option::is_none")]
        values: Option<Vec<i64>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minimum: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        maximum: Option<i64>,
    },
    #[serde(rename = "boolean")]
    Boolean {},
    #[serde(rename = "array")]
    Array {
        items: Box<ValueSchema>,
        #[serde(rename = "minItems", default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u64>,
        #[serde(rename = "maxItems")]
        max_items: u64,
    },
    #[serde(rename = "object")]
    Object {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        properties: Option<BTreeMap<String, ValueSchema>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        required: Option<Vec<String>>,
    },
}

/// Where a value breaks a schema and which keyword it breaks ([`ValueSchema::problem`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueProblem {
    /// A JSON Pointer (RFC 6901) into the value at the part that breaks the schema: empty for
    /// the whole value, and the object itself for a missing `required` member.
    pub at: String,
    pub broken: Broken,
}

/// The keyword a value breaks, with what the schema sets for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Broken {
    /// `type`, as the file writes it: the part is of another type or null, or, where the type
    /// is `integer`, a number that isn't an integer within +-(2^53-1).
    Type(&'static str),
    /// `enum`, with the values it lists.
    Enum(Vec<JsonValue>),
    MinLength(u64),
    MaxLength(u64),
    Pattern(String),
    Minimum(i64),
    Maximum(i64),
    MinItems(u64),
    MaxItems(u64),
    /// `required`, with the member that is absent.
    Required(String),
}

/// A member name as a JSON Pointer token: `~` as `~0` and `/` as `~1` (RFC 6901).
fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

impl ValueSchema {
    /// Whether a JSON value is valid against the schema (`spec/format/value-schemas.md`,
    /// validating a value): its type, every bound, `enum` and `pattern`, and recursively every
    /// element and declared member. Null is never valid, and neither is a number the schema
    /// declares that isn't an integer within +-(2^53-1). Members the schema doesn't declare are
    /// unchecked, so a `json` parameter's value is valid only when this holds and
    /// `json_string_form` gives it a string form within the length bound.
    pub fn accepts(&self, value: &JsonValue) -> bool {
        self.problem(value).is_none()
    }

    /// Where a value first breaks the schema and the keyword it breaks, or `None` exactly when
    /// [`Self::accepts`] holds: a string's or an integer's bounds before its `pattern` and
    /// `enum`, an array's bounds before its elements in order, and an object's `required`
    /// members in the order the schema lists them before its declared members by name.
    pub fn problem(&self, value: &JsonValue) -> Option<ValueProblem> {
        self.problem_at(value, "")
    }

    fn problem_at(&self, value: &JsonValue, at: &str) -> Option<ValueProblem> {
        let broken = |broken: Broken| {
            Some(ValueProblem {
                at: at.to_owned(),
                broken,
            })
        };
        match (self, value) {
            (
                Self::String {
                    values,
                    min_length,
                    max_length,
                    pattern,
                },
                JsonValue::String(text),
            ) => {
                let len = scalar_len(text) as u64;
                if let Some(min) = *min_length
                    && len < min
                {
                    return broken(Broken::MinLength(min));
                }
                if let Some(max) = *max_length
                    && len > max
                {
                    return broken(Broken::MaxLength(max));
                }
                if let Some(pattern) = pattern
                    && !pattern::compile(pattern).is_ok_and(|compiled| compiled.matches(text))
                {
                    return broken(Broken::Pattern(pattern.clone()));
                }
                match values {
                    Some(values) if !values.iter().any(|v| v == text) => broken(Broken::Enum(
                        values.iter().cloned().map(JsonValue::String).collect(),
                    )),
                    _ => None,
                }
            }
            (
                Self::Integer {
                    values,
                    minimum,
                    maximum,
                },
                JsonValue::Number(number),
            ) => {
                let Some(number) = number
                    .as_i64()
                    .filter(|number| (-MAX_INTEGER..=MAX_INTEGER).contains(number))
                else {
                    return broken(Broken::Type(self.type_name()));
                };
                if let Some(min) = *minimum
                    && number < min
                {
                    return broken(Broken::Minimum(min));
                }
                if let Some(max) = *maximum
                    && number > max
                {
                    return broken(Broken::Maximum(max));
                }
                match values {
                    Some(values) if !values.contains(&number) => broken(Broken::Enum(
                        values.iter().copied().map(JsonValue::from).collect(),
                    )),
                    _ => None,
                }
            }
            (Self::Boolean {}, JsonValue::Bool(_)) => None,
            (
                Self::Array {
                    items,
                    min_items,
                    max_items,
                },
                JsonValue::Array(elements),
            ) => {
                let len = elements.len() as u64;
                if let Some(min) = *min_items
                    && len < min
                {
                    return broken(Broken::MinItems(min));
                }
                if len > *max_items {
                    return broken(Broken::MaxItems(*max_items));
                }
                elements.iter().enumerate().find_map(|(index, element)| {
                    items.problem_at(element, &format!("{at}/{index}"))
                })
            }
            (
                Self::Object {
                    properties,
                    required,
                },
                JsonValue::Object(members),
            ) => {
                if let Some(name) = required
                    .iter()
                    .flatten()
                    .find(|name| !members.contains_key(name.as_str()))
                {
                    return broken(Broken::Required(name.clone()));
                }
                properties.iter().flatten().find_map(|(name, schema)| {
                    let member = members.get(name)?;
                    schema.problem_at(member, &format!("{at}/{}", pointer_token(name)))
                })
            }
            _ => broken(Broken::Type(self.type_name())),
        }
    }

    /// The schema's `type`, as the file writes it.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::String { .. } => "string",
            Self::Integer { .. } => "integer",
            Self::Boolean {} => "boolean",
            Self::Array { .. } => "array",
            Self::Object { .. } => "object",
        }
    }

    /// The schema a JSON Pointer (RFC 6901) resolves to (`spec/format/value-schemas.md`,
    /// pointers into a schema): a token `properties` declares resolves to that member's schema in
    /// an object schema, an array index resolves to `items` in an array schema, and every other
    /// token resolves to nothing.
    pub fn resolve(&self, pointer: &str) -> Option<&Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        let rest = pointer.strip_prefix('/')?;
        let mut schema = self;
        for token in rest.split('/') {
            let token = token.replace("~1", "/").replace("~0", "~");
            schema = match schema {
                Self::Object {
                    properties: Some(properties),
                    ..
                } => properties.get(&token)?,
                Self::Array { items, .. } if is_array_index(&token) => items,
                _ => return None,
            };
        }
        Some(schema)
    }
}

/// `0`, or a digit 1 to 9 followed by digits.
fn is_array_index(token: &str) -> bool {
    token == "0"
        || (token.starts_with(|c: char| ('1'..='9').contains(&c))
            && token.bytes().all(|b| b.is_ascii_digit()))
}

/// The schema a node with no error describes.
pub(crate) fn typed(node: &Node) -> Option<ValueSchema> {
    serde_json::from_value(node.to_json()).ok()
}

/// Why a `json` parameter's default isn't a valid value for its schema, or `None` when it is.
pub(crate) fn value_problem(schema: &ValueSchema, value: &JsonValue) -> Option<String> {
    let Some(form) = json_string_form(value) else {
        return Some("every number in a json value is an integer".to_owned());
    };
    if !schema.accepts(value) {
        return Some("it isn\u{2019}t valid against the parameter\u{2019}s schema".to_owned());
    }
    let len = form.len();
    (len > MAX_JSON_VALUE_BYTES)
        .then(|| format!("its string form is {len} bytes long, above {MAX_JSON_VALUE_BYTES}"))
}

/// A plain member name in `properties` and `required`: `^[A-Za-z0-9_-]{1,64}$`.
fn is_member_name(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A keyword's value that passed its own checks, kept for the rules between keywords.
struct Bound {
    value: i64,
    span: ByteSpan,
}

impl Validator {
    /// Validates a value schema, which must have the type `object` when `object_only`, as
    /// `outputs` and `ready` must. Returns whether it has no error.
    pub(crate) fn value_schema(&mut self, node: &Node, field: &str, object_only: bool) -> bool {
        let before = self.diagnostics.len();
        self.schema_node(node, field, object_only);
        self.diagnostics.len() == before
    }

    fn schema_node(&mut self, node: &Node, field: &str, object_only: bool) {
        let Some(entries) = self.mapping(node, field) else {
            return;
        };
        let type_field = pointer(field, "type");
        // A schema whose type is missing or fails gets no other check: which keywords belong to
        // it depends on the type (`spec/format/diagnostics.md`, value schemas).
        let Some(type_node) = Self::member(entries, "type") else {
            self.report(
                DiagnosticCode::FieldMissing,
                node.span,
                &type_field,
                format!("A value schema names its `type`: {}.", TYPES.join(", ")),
            );
            return;
        };
        let Some(type_name) = self.string(type_node, &type_field, &StringRule::any()) else {
            return;
        };
        if !TYPES.contains(&type_name) {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                type_node.span,
                &type_field,
                format!(
                    "`{type_name}` isn\u{2019}t a value schema type; use one of {}.",
                    TYPES.join(", ")
                ),
            );
            return;
        }
        if object_only && type_name != "object" {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                type_node.span,
                &type_field,
                "This schema describes an object of named values, so its type is object."
                    .to_owned(),
            );
            return;
        }
        let (keywords, required): (&[&str], &[&str]) = match type_name {
            "string" => (STRING_KEYWORDS, &[]),
            "integer" => (INTEGER_KEYWORDS, &[]),
            "array" => (ARRAY_KEYWORDS, ARRAY_REQUIRED),
            "object" => (OBJECT_KEYWORDS, &[]),
            _ => (BOOLEAN_KEYWORDS, &[]),
        };
        self.members(
            entries,
            keywords,
            required,
            field,
            node.span,
            &format!("A {type_name} schema takes only {}.", keywords.join(", ")),
        );
        let known = |entry: &&Entry| keywords.contains(&entry.key.as_str());
        match type_name {
            "string" => self.string_schema(entries.iter().filter(known), field),
            "integer" => self.integer_schema(entries.iter().filter(known), field),
            "array" => self.array_schema(entries.iter().filter(known), field),
            "object" => self.object_schema(entries.iter().filter(known), field),
            _ => {}
        }
    }

    fn string_schema<'n>(&mut self, entries: impl Iterator<Item = &'n Entry>, field: &str) {
        let mut values: Option<Vec<(&str, ByteSpan, String)>> = None;
        let mut min = None;
        let mut max = None;
        let mut compiled = None;
        for entry in entries {
            let node = &entry.value;
            let member = pointer(field, &entry.key);
            match entry.key.as_str() {
                "enum" => {
                    values = self.listed(node, &member, |validator, item, item_field| {
                        validator
                            .string(
                                item,
                                item_field,
                                &StringRule {
                                    max: Some(4096),
                                    ..StringRule::any()
                                },
                            )
                            .map(|text| (text, item.span, item_field.to_owned()))
                    });
                }
                "minLength" | "maxLength" => {
                    let bound = self
                        .integer(node, &member)
                        .filter(|&value| self.range(node, value, &member, 0, MAX_LENGTH_BOUND))
                        .map(|value| Bound {
                            value,
                            span: node.span,
                        });
                    if entry.key == "minLength" {
                        min = bound;
                    } else {
                        max = bound;
                    }
                }
                "pattern" => {
                    if let Some(text) = self.string(
                        node,
                        &member,
                        &StringRule {
                            min: 1,
                            max: Some(256),
                            ..StringRule::any()
                        },
                    ) {
                        match pattern::compile(text) {
                            Ok(pattern) => compiled = Some(pattern),
                            Err(pattern::Error(reason)) => self.report(
                                DiagnosticCode::PatternInvalid,
                                node.span,
                                &member,
                                format!("The pattern isn\u{2019}t valid: {reason}."),
                            ),
                        }
                    }
                }
                _ => {}
            }
        }
        self.bounds_conflict(min.as_ref(), max.as_ref(), field, "minLength", "maxLength");
        for (text, span, value_field) in values.into_iter().flatten() {
            let len = i64::try_from(scalar_len(text)).unwrap_or(i64::MAX);
            let fits = min.as_ref().is_none_or(|min| len >= min.value)
                && max.as_ref().is_none_or(|max| len <= max.value)
                && compiled
                    .as_ref()
                    .is_none_or(|pattern| pattern.matches(text));
            if !fits {
                self.report(
                    DiagnosticCode::SchemaConflict,
                    span,
                    &value_field,
                    "This enum value breaks the schema\u{2019}s other keywords, so no value could take it."
                        .to_owned(),
                );
            }
        }
    }

    fn integer_schema<'n>(&mut self, entries: impl Iterator<Item = &'n Entry>, field: &str) {
        let mut values: Option<Vec<(i64, ByteSpan, String)>> = None;
        let mut min = None;
        let mut max = None;
        for entry in entries {
            let node = &entry.value;
            let member = pointer(field, &entry.key);
            match entry.key.as_str() {
                "enum" => {
                    values = self.listed(node, &member, |validator, item, item_field| {
                        validator
                            .integer(item, item_field)
                            .map(|value| (value, item.span, item_field.to_owned()))
                    });
                }
                "minimum" | "maximum" => {
                    let bound = self.integer(node, &member).map(|value| Bound {
                        value,
                        span: node.span,
                    });
                    if entry.key == "minimum" {
                        min = bound;
                    } else {
                        max = bound;
                    }
                }
                _ => {}
            }
        }
        self.bounds_conflict(min.as_ref(), max.as_ref(), field, "minimum", "maximum");
        for (value, span, value_field) in values.into_iter().flatten() {
            let fits = min.as_ref().is_none_or(|min| value >= min.value)
                && max.as_ref().is_none_or(|max| value <= max.value);
            if !fits {
                self.report(
                    DiagnosticCode::SchemaConflict,
                    span,
                    &value_field,
                    "This enum value is outside the schema\u{2019}s minimum and maximum."
                        .to_owned(),
                );
            }
        }
    }

    fn array_schema<'n>(&mut self, entries: impl Iterator<Item = &'n Entry>, field: &str) {
        let mut min = None;
        let mut max = None;
        for entry in entries {
            let node = &entry.value;
            let member = pointer(field, &entry.key);
            match entry.key.as_str() {
                "items" => self.schema_node(node, &member, false),
                "minItems" | "maxItems" => {
                    let bound = self
                        .integer(node, &member)
                        .filter(|&value| self.range(node, value, &member, 0, MAX_ITEM_BOUND))
                        .map(|value| Bound {
                            value,
                            span: node.span,
                        });
                    if entry.key == "minItems" {
                        min = bound;
                    } else {
                        max = bound;
                    }
                }
                _ => {}
            }
        }
        self.bounds_conflict(min.as_ref(), max.as_ref(), field, "minItems", "maxItems");
    }

    fn object_schema<'n>(&mut self, entries: impl Iterator<Item = &'n Entry>, field: &str) {
        // The names `properties` declares, when it is a valid mapping or absent.
        let mut declared: Option<Vec<&str>> = Some(Vec::new());
        let mut required: Option<Vec<(&str, ByteSpan, String)>> = None;
        for entry in entries {
            let node = &entry.value;
            let member = pointer(field, &entry.key);
            match entry.key.as_str() {
                "properties" => declared = self.properties(node, &member),
                "required" => {
                    let Some(items) = self.sequence(node, &member) else {
                        continue;
                    };
                    if !self.count(node, items.len(), &member, 0, 64) {
                        continue;
                    }
                    self.unique(items, &member);
                    let mut names = Vec::new();
                    for (index, item) in items.iter().enumerate() {
                        let item_field = format!("{member}/{index}");
                        if let Some(name) = self.string(item, &item_field, &member_name_rule()) {
                            names.push((name, item.span, item_field));
                        }
                    }
                    required = Some(names);
                }
                _ => {}
            }
        }
        let Some(declared) = declared else {
            return;
        };
        for (name, span, name_field) in required.into_iter().flatten() {
            if !declared.contains(&name) {
                self.report(
                    DiagnosticCode::SchemaConflict,
                    span,
                    &name_field,
                    format!("`{name}` is required but `properties` doesn\u{2019}t declare it."),
                );
            }
        }
    }

    /// An object schema's `properties`: the declared names when the mapping is valid.
    fn properties<'n>(&mut self, node: &'n Node, field: &str) -> Option<Vec<&'n str>> {
        let entries = self.mapping(node, field)?;
        if entries.len() > 64 {
            self.report(
                DiagnosticCode::ItemCount,
                node.span,
                field,
                format!(
                    "`properties` declares {} members; it may declare at most 64.",
                    entries.len()
                ),
            );
            return None;
        }
        let mut names = Vec::with_capacity(entries.len());
        for entry in entries {
            let member = pointer(field, &entry.key);
            self.string_rule(&entry.key, entry.key_span, &member, &member_name_rule());
            self.schema_node(&entry.value, &member, false);
            names.push(entry.key.as_str());
        }
        Some(names)
    }

    /// An `enum` list: one to sixty-four distinct items, each kept by `item` when it passes its
    /// own checks. `None` unless the list and every item are valid.
    fn listed<'n, T>(
        &mut self,
        node: &'n Node,
        field: &str,
        mut item: impl FnMut(&mut Self, &'n Node, &str) -> Option<T>,
    ) -> Option<Vec<T>> {
        let items = self.sequence(node, field)?;
        if !self.count(node, items.len(), field, 1, 64) {
            return None;
        }
        let before = self.diagnostics.len();
        self.unique(items, field);
        let mut kept = Vec::with_capacity(items.len());
        for (index, element) in items.iter().enumerate() {
            if let Some(value) = item(self, element, &format!("{field}/{index}")) {
                kept.push(value);
            }
        }
        (self.diagnostics.len() == before).then_some(kept)
    }

    /// A lower bound above its upper bound, reported at the lower bound's value.
    fn bounds_conflict(
        &mut self,
        min: Option<&Bound>,
        max: Option<&Bound>,
        field: &str,
        low: &str,
        high: &str,
    ) {
        if let (Some(min), Some(max)) = (min, max)
            && min.value > max.value
        {
            self.report(
                DiagnosticCode::SchemaConflict,
                min.span,
                &pointer(field, low),
                format!(
                    "{low} {} is above {high} {}, so no value could be valid.",
                    min.value, max.value
                ),
            );
        }
    }
}

fn member_name_rule() -> StringRule {
    StringRule {
        pattern: Some((
            is_member_name,
            "A member name is 1 to 64 ASCII letters, digits, underscores and hyphens.",
        )),
        ..StringRule::any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema(value: JsonValue) -> ValueSchema {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn values_are_checked_against_every_keyword() {
        let text = schema(
            json!({"type": "string", "minLength": 1, "maxLength": 2, "pattern": "[a-z]+", "enum": ["a", "bc", "B"]}),
        );
        assert!(text.accepts(&json!("a")));
        assert!(text.accepts(&json!("bc")));
        assert!(
            !text.accepts(&json!("B")),
            "the pattern applies to enum values"
        );
        assert!(!text.accepts(&json!("")));
        assert!(!text.accepts(&json!("abc")));
        assert!(!text.accepts(&json!(1)));
        assert!(!text.accepts(&JsonValue::Null));
        let length = schema(json!({"type": "string", "maxLength": 1}));
        assert!(
            length.accepts(&json!("\u{1f600}")),
            "lengths count scalar values"
        );
        let integer = schema(json!({"type": "integer", "minimum": -1, "maximum": 1}));
        assert!(integer.accepts(&json!(-1)));
        assert!(!integer.accepts(&json!(2)));
        assert!(!integer.accepts(&json!(1.0)));
        let unbounded = schema(json!({"type": "integer"}));
        assert!(unbounded.accepts(&json!(9_007_199_254_740_991_i64)));
        assert!(!unbounded.accepts(&json!(9_007_199_254_740_992_i64)));
        let listed = schema(json!({"type": "integer", "enum": [3]}));
        assert!(listed.accepts(&json!(3)));
        assert!(!listed.accepts(&json!(4)));
        assert!(schema(json!({"type": "boolean"})).accepts(&json!(false)));
        let array = schema(
            json!({"type": "array", "minItems": 1, "maxItems": 2, "items": {"type": "boolean"}}),
        );
        assert!(array.accepts(&json!([true, false])));
        assert!(!array.accepts(&json!([])));
        assert!(!array.accepts(&json!([true, true, true])));
        assert!(!array.accepts(&json!([1])));
        let object = schema(json!({
            "type": "object",
            "required": ["a"],
            "properties": {"a": {"type": "integer"}, "b": {"type": "string"}}
        }));
        assert!(object.accepts(&json!({"a": 1})));
        assert!(object.accepts(&json!({"a": 1, "undeclared": null})));
        assert!(!object.accepts(&json!({"b": "x"})));
        assert!(!object.accepts(&json!({"a": 1, "b": null})));
        assert!(!object.accepts(&json!([])));
    }

    /// A refused value names where it breaks the schema, as a pointer into the value, and the
    /// keyword it breaks with what the schema sets for it; the first one in the order `problem`
    /// states, and only for a refused value.
    #[test]
    fn a_problem_names_the_part_and_the_keyword() {
        let issue = schema(json!({
            "type": "object",
            "required": ["title", "labels"],
            "properties": {
                "title": {"type": "string", "minLength": 1, "maxLength": 5, "pattern": "[a-z]+"},
                "labels": {"type": "array", "minItems": 1, "maxItems": 2,
                           "items": {"type": "string", "enum": ["bug", "chore"]}},
                "a/b~c": {"type": "integer", "minimum": 1, "maximum": 3, "enum": [1, 2]},
                "done": {"type": "boolean"}
            }
        }));
        let problem = |value: JsonValue| {
            issue
                .problem(&value)
                .map(|problem| (problem.at, problem.broken))
        };
        let at = |at: &str, broken: Broken| Some((at.to_owned(), broken));
        let valid = json!({"title": "ab", "labels": ["bug"], "a/b~c": 2, "done": true, "x": null});
        assert_eq!(problem(valid.clone()), None);
        assert!(issue.accepts(&valid));
        let cases = [
            (json!(null), at("", Broken::Type("object"))),
            (
                json!({"labels": []}),
                at("", Broken::Required("title".to_owned())),
            ),
            (
                json!({"title": "ab"}),
                at("", Broken::Required("labels".to_owned())),
            ),
            (
                json!({"title": "", "labels": ["bug"]}),
                at("/title", Broken::MinLength(1)),
            ),
            (
                json!({"title": "abcdef", "labels": ["bug"]}),
                at("/title", Broken::MaxLength(5)),
            ),
            (
                json!({"title": "AB", "labels": ["bug"]}),
                at("/title", Broken::Pattern("[a-z]+".to_owned())),
            ),
            (
                json!({"title": 1, "labels": ["bug"]}),
                at("/title", Broken::Type("string")),
            ),
            (
                json!({"title": "ab", "labels": []}),
                at("/labels", Broken::MinItems(1)),
            ),
            (
                json!({"title": "ab", "labels": ["bug", "bug", "bug"]}),
                at("/labels", Broken::MaxItems(2)),
            ),
            (
                json!({"title": "ab", "labels": ["bug", "feature"]}),
                at(
                    "/labels/1",
                    Broken::Enum(vec![json!("bug"), json!("chore")]),
                ),
            ),
            (
                json!({"title": "ab", "labels": ["bug"], "a/b~c": 0}),
                at("/a~1b~0c", Broken::Minimum(1)),
            ),
            (
                json!({"title": "ab", "labels": ["bug"], "a/b~c": 4}),
                at("/a~1b~0c", Broken::Maximum(3)),
            ),
            (
                json!({"title": "ab", "labels": ["bug"], "a/b~c": 3}),
                at("/a~1b~0c", Broken::Enum(vec![json!(1), json!(2)])),
            ),
            (
                json!({"title": "ab", "labels": ["bug"], "a/b~c": 1.5}),
                at("/a~1b~0c", Broken::Type("integer")),
            ),
            (
                json!({"title": "ab", "labels": ["bug"], "done": "yes"}),
                at("/done", Broken::Type("boolean")),
            ),
        ];
        for (value, expected) in cases {
            assert!(!issue.accepts(&value), "{value}");
            assert_eq!(problem(value.clone()), expected, "{value}");
        }
    }

    /// An undeclared member is unchecked by the schema, but a non-integer in it leaves the value
    /// with no string form, so a `json` value holding one is invalid.
    #[test]
    fn a_non_integer_in_an_undeclared_member_has_no_string_form() {
        let object = schema(json!({"type": "object", "properties": {"a": {"type": "integer"}}}));
        let value = json!({"a": 1, "undeclared": 1.5});
        assert!(object.accepts(&value));
        assert_eq!(json_string_form(&value), None);
        assert!(value_problem(&object, &value).is_some());
        assert_eq!(
            value_problem(&object, &json!({"a": 1, "undeclared": 2})),
            None
        );
    }

    #[test]
    fn pointers_resolve_through_properties_and_items() {
        let outputs = schema(json!({
            "type": "object",
            "properties": {
                "files": {"type": "array", "maxItems": 3, "items": {"type": "string"}},
                "a/b": {"type": "boolean"}
            }
        }));
        assert_eq!(outputs.resolve(""), Some(&outputs));
        assert_eq!(
            outputs.resolve("/files/0"),
            Some(&schema(json!({"type": "string"})))
        );
        assert!(outputs.resolve("/files/10").is_some());
        assert_eq!(outputs.resolve("/files/01"), None);
        assert_eq!(outputs.resolve("/files/-"), None);
        assert_eq!(outputs.resolve("/files/x"), None);
        assert_eq!(outputs.resolve("/missing"), None);
        assert_eq!(outputs.resolve("/files/0/deeper"), None);
        assert_eq!(
            outputs.resolve("/a~1b"),
            Some(&schema(json!({"type": "boolean"})))
        );
        assert_eq!(outputs.resolve("files"), None);
    }

    #[test]
    fn a_schema_serializes_as_written() {
        let written = json!({
            "type": "object",
            "required": [],
            "properties": {"n": {"type": "integer", "enum": [1, 2], "minimum": 0}}
        });
        assert_eq!(
            serde_json::to_value(schema(written.clone())).unwrap(),
            written
        );
        assert!(
            serde_json::from_value::<ValueSchema>(json!({"type": "string", "items": {}})).is_err()
        );
    }

    #[test]
    fn member_names_and_indexes_follow_their_patterns() {
        assert!(is_member_name("a-B_9"));
        assert!(is_member_name(&"a".repeat(64)));
        assert!(!is_member_name(&"a".repeat(65)));
        assert!(!is_member_name(""));
        assert!(!is_member_name("a b"));
        assert!(is_array_index("0"));
        assert!(is_array_index("10"));
        assert!(!is_array_index("01"));
        assert!(!is_array_index(""));
    }
}
