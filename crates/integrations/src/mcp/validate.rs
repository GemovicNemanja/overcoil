//! Checking a tool's arguments against its derived input schema before anything is sent
//! (`spec/mcp/errors.md`): arguments the schema rejects are an MCP fault and never reach the
//! runtime.
//!
//! This is the part of JSON Schema draft 2020-12 the protocol's parameter schemas use, over a
//! derived schema whose every reference is `#/$defs/<name>` inside it. [`KEYWORDS`] lists what is
//! evaluated; annotations such as `description` and `default` are ignored, and the surface tests
//! check that no derived input schema uses any other keyword.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use regex::Regex;
use serde_json::{Map, Value};

/// The keywords this validator evaluates, and the annotations it ignores.
pub const KEYWORDS: &[&str] = &[
    "$defs",
    "$ref",
    "additionalProperties",
    "allOf",
    "anyOf",
    "const",
    "contains",
    "default",
    "dependentRequired",
    "description",
    "else",
    "enum",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "if",
    "items",
    "maxItems",
    "maxLength",
    "maxProperties",
    "maximum",
    "minItems",
    "minLength",
    "minProperties",
    "minimum",
    "not",
    "oneOf",
    "pattern",
    "properties",
    "propertyNames",
    "required",
    "then",
    "title",
    "type",
    "uniqueItems",
];

/// Where an instance fails its schema: a JSON Pointer into the arguments and what failed there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub pointer: String,
    pub reason: String,
}

/// Checks `instance` against `schema`, whose references point into its own `$defs`.
pub fn validate(schema: &Value, instance: &Value) -> Result<(), Failure> {
    Validator { root: schema }.check(schema, instance, "")
}

struct Validator<'a> {
    root: &'a Value,
}

fn fail(pointer: &str, reason: impl Into<String>) -> Result<(), Failure> {
    Err(Failure {
        pointer: pointer.to_owned(),
        reason: reason.into(),
    })
}

impl Validator<'_> {
    fn check(&self, schema: &Value, instance: &Value, at: &str) -> Result<(), Failure> {
        let schema = match schema {
            Value::Bool(true) => return Ok(()),
            Value::Bool(false) => return fail(at, "no value is allowed here"),
            Value::Object(schema) => schema,
            _ => return fail(at, "the schema is not a schema"),
        };
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            let target = reference
                .strip_prefix('#')
                .and_then(|pointer| self.root.pointer(pointer));
            match target {
                Some(target) => self.check(target, instance, at)?,
                None => return fail(at, format!("{reference} points at nothing")),
            }
        }
        if let Some(types) = schema.get("type") {
            let allowed = match types {
                Value::String(name) => has_type(instance, name),
                Value::Array(names) => names
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|name| has_type(instance, name)),
                _ => false,
            };
            if !allowed {
                return fail(at, format!("expected type {types}"));
            }
        }
        if let Some(expected) = schema.get("const")
            && !same(expected, instance)
        {
            return fail(at, format!("expected {expected}"));
        }
        if let Some(Value::Array(values)) = schema.get("enum")
            && !values.iter().any(|value| same(value, instance))
        {
            return fail(at, "not one of the allowed values");
        }
        self.combinators(schema, instance, at)?;
        match instance {
            Value::Object(object) => self.object(schema, object, at)?,
            Value::Array(items) => self.array(schema, items, at)?,
            Value::String(text) => string(schema, text, at)?,
            Value::Number(_) => number(schema, instance, at)?,
            _ => {}
        }
        Ok(())
    }

    fn combinators(
        &self,
        schema: &Map<String, Value>,
        instance: &Value,
        at: &str,
    ) -> Result<(), Failure> {
        if let Some(Value::Array(all)) = schema.get("allOf") {
            for sub in all {
                self.check(sub, instance, at)?;
            }
        }
        if let Some(Value::Array(any)) = schema.get("anyOf")
            && !any.iter().any(|sub| self.check(sub, instance, at).is_ok())
        {
            return fail(at, "matches none of the allowed forms");
        }
        if let Some(Value::Array(one)) = schema.get("oneOf") {
            let matching = one
                .iter()
                .filter(|sub| self.check(sub, instance, at).is_ok())
                .count();
            if matching != 1 {
                return fail(at, "matches none of the allowed forms, or more than one");
            }
        }
        if let Some(not) = schema.get("not")
            && self.check(not, instance, at).is_ok()
        {
            return fail(at, "matches a form that is not allowed");
        }
        if let Some(condition) = schema.get("if") {
            let branch = if self.check(condition, instance, at).is_ok() {
                schema.get("then")
            } else {
                schema.get("else")
            };
            if let Some(branch) = branch {
                self.check(branch, instance, at)?;
            }
        }
        Ok(())
    }

    fn object(
        &self,
        schema: &Map<String, Value>,
        object: &Map<String, Value>,
        at: &str,
    ) -> Result<(), Failure> {
        if let Some(Value::Array(required)) = schema.get("required") {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    return fail(at, format!("{name} is required"));
                }
            }
        }
        if let Some(Value::Object(dependent)) = schema.get("dependentRequired") {
            for (name, needs) in dependent {
                if object.contains_key(name) {
                    for needed in needs.as_array().into_iter().flatten() {
                        if let Some(needed) = needed.as_str()
                            && !object.contains_key(needed)
                        {
                            return fail(at, format!("{needed} is required with {name}"));
                        }
                    }
                }
            }
        }
        if let Some(limit) = schema.get("maxProperties").and_then(Value::as_u64)
            && object.len() as u64 > limit
        {
            return fail(at, format!("at most {limit} members"));
        }
        if let Some(limit) = schema.get("minProperties").and_then(Value::as_u64)
            && (object.len() as u64) < limit
        {
            return fail(at, format!("at least {limit} members"));
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        for (name, value) in object {
            let member = format!("{at}/{}", escape(name));
            if let Some(names) = schema.get("propertyNames") {
                self.check(names, &Value::String(name.clone()), &member)?;
            }
            match properties.and_then(|properties| properties.get(name)) {
                Some(property) => self.check(property, value, &member)?,
                None => {
                    if let Some(additional) = schema.get("additionalProperties") {
                        self.check(additional, value, &member)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn array(&self, schema: &Map<String, Value>, items: &[Value], at: &str) -> Result<(), Failure> {
        if let Some(limit) = schema.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < limit
        {
            return fail(at, format!("at least {limit} items"));
        }
        if let Some(limit) = schema.get("maxItems").and_then(Value::as_u64)
            && items.len() as u64 > limit
        {
            return fail(at, format!("at most {limit} items"));
        }
        if schema.get("uniqueItems") == Some(&Value::Bool(true)) {
            for (index, item) in items.iter().enumerate() {
                if items[..index].iter().any(|earlier| same(earlier, item)) {
                    return fail(&format!("{at}/{index}"), "a repeated item");
                }
            }
        }
        if let Some(each) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                self.check(each, item, &format!("{at}/{index}"))?;
            }
        }
        if let Some(contains) = schema.get("contains")
            && !items
                .iter()
                .any(|item| self.check(contains, item, at).is_ok())
        {
            return fail(at, "no item has the required form");
        }
        Ok(())
    }
}

fn string(schema: &Map<String, Value>, text: &str, at: &str) -> Result<(), Failure> {
    let length = text.chars().count() as u64;
    if let Some(limit) = schema.get("minLength").and_then(Value::as_u64)
        && length < limit
    {
        return fail(at, format!("at least {limit} characters"));
    }
    if let Some(limit) = schema.get("maxLength").and_then(Value::as_u64)
        && length > limit
    {
        return fail(at, format!("at most {limit} characters"));
    }
    if let Some(pattern) = schema.get("pattern").and_then(Value::as_str) {
        match Pattern::compiled(pattern) {
            Some(compiled) if compiled.matches(text) => {}
            Some(_) => return fail(at, format!("does not match {pattern}")),
            None => return fail(at, format!("the pattern {pattern} can't be evaluated")),
        }
    }
    Ok(())
}

fn number(schema: &Map<String, Value>, instance: &Value, at: &str) -> Result<(), Failure> {
    let Some(value) = instance.as_f64() else {
        return Ok(());
    };
    let bound = |key: &str| schema.get(key).and_then(Value::as_f64);
    if bound("minimum").is_some_and(|limit| value < limit)
        || bound("maximum").is_some_and(|limit| value > limit)
        || bound("exclusiveMinimum").is_some_and(|limit| value <= limit)
        || bound("exclusiveMaximum").is_some_and(|limit| value >= limit)
    {
        return fail(at, "out of range");
    }
    Ok(())
}

fn has_type(instance: &Value, name: &str) -> bool {
    match name {
        "null" => instance.is_null(),
        "boolean" => instance.is_boolean(),
        "object" => instance.is_object(),
        "array" => instance.is_array(),
        "string" => instance.is_string(),
        "number" => instance.is_number(),
        "integer" => {
            instance.is_i64()
                || instance.is_u64()
                || instance.as_f64().is_some_and(|value| value.fract() == 0.0)
        }
        _ => false,
    }
}

/// JSON Schema equality: numbers compare by value, so `1` and `1.0` are the same.
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a == b || a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| same(value, other)))
        }
        _ => left == right,
    }
}

fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// A `pattern` as the `regex` crate can run it. The crate has no lookaround, so the negative
/// lookaheads a pattern opens with right after `^` are split off and checked as anchored
/// patterns the text must not match, which is what they mean in that position.
#[derive(Debug)]
pub struct Pattern {
    rejected: Vec<Regex>,
    accepted: Regex,
}

impl Pattern {
    /// Compiles a pattern, or none when it uses what this engine can't run.
    pub fn compile(pattern: &str) -> Option<Self> {
        let mut rejected = Vec::new();
        let mut accepted = pattern.to_owned();
        if let Some(mut rest) = pattern.strip_prefix('^') {
            while let Some(inside) = rest.strip_prefix("(?!") {
                let end = group_end(inside)?;
                rejected.push(Regex::new(&format!("^(?:{})", &inside[..end])).ok()?);
                rest = &inside[end + 1..];
            }
            accepted = format!("^{rest}");
        }
        Some(Self {
            rejected,
            accepted: Regex::new(&accepted).ok()?,
        })
    }

    /// A compiled pattern from a cache shared by every call, since a schema's patterns repeat.
    fn compiled(pattern: &str) -> Option<std::sync::Arc<Self>> {
        static CACHE: OnceLock<Mutex<HashMap<String, Option<std::sync::Arc<Pattern>>>>> =
            OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .entry(pattern.to_owned())
            .or_insert_with(|| Self::compile(pattern).map(std::sync::Arc::new))
            .clone()
    }

    /// Whether the text matches: no rejected prefix matches, and the rest of the pattern does.
    pub fn matches(&self, text: &str) -> bool {
        !self.rejected.iter().any(|regex| regex.is_match(text)) && self.accepted.is_match(text)
    }
}

/// The index of the `)` closing a group whose contents start at `text[0]`, skipping escapes,
/// character classes and nested groups.
fn group_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' => escaped = true,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class => depth += 1,
            ')' if !in_class => {
                if depth == 0 {
                    return Some(index);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn leading_negative_lookaheads_reject_what_they_name() {
        let path = Pattern::compile(r"^(?!/)(?!(.*/)?\.{1,2}(/|$))[^\u0000]+$").unwrap();
        assert!(path.matches("reports/weekly.md"));
        assert!(!path.matches("/etc/passwd"));
        assert!(!path.matches("../up.md"));
        assert!(!path.matches("a/./b.md"));
        assert!(!path.matches("a/.."));
        assert!(path.matches("a/..b.md"));
        let plain = Pattern::compile("^[a-z]+$").unwrap();
        assert!(plain.matches("abc") && !plain.matches("aBc"));
        let unanchored = Pattern::compile(r"\.md$").unwrap();
        assert!(unanchored.matches("x.md") && !unanchored.matches("x.txt"));
    }

    #[test]
    fn the_keywords_the_parameter_schemas_use_are_evaluated() {
        let schema = json!({
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {"$ref": "#/$defs/name"},
                "count": {"type": "integer", "minimum": 1, "maximum": 3},
                "tags": {"type": "array", "uniqueItems": true, "items": {"type": "string"}},
                "mode": {"oneOf": [{"const": "a"}, {"type": "null"}]}
            },
            "additionalProperties": false,
            "$defs": {"name": {"type": "string", "pattern": "^[a-z]+$", "maxLength": 4}}
        });
        assert!(validate(&schema, &json!({"name": "abc"})).is_ok());
        assert!(validate(&schema, &json!({"name": "abc", "count": 2.0})).is_ok());
        assert!(validate(&schema, &json!({"name": "abc", "mode": null})).is_ok());
        let failures = [
            (json!({}), ""),
            (json!({"name": 7}), "/name"),
            (json!({"name": "abcde"}), "/name"),
            (json!({"name": "ABC"}), "/name"),
            (json!({"name": "abc", "count": 4}), "/count"),
            (json!({"name": "abc", "count": 1.5}), "/count"),
            (json!({"name": "abc", "tags": ["x", "x"]}), "/tags/1"),
            (json!({"name": "abc", "mode": "b"}), "/mode"),
            (json!({"name": "abc", "approve": true}), "/approve"),
        ];
        for (instance, pointer) in failures {
            let failure = validate(&schema, &instance).unwrap_err();
            assert_eq!(failure.pointer, pointer, "{instance}");
        }
    }

    #[test]
    fn conditionals_and_dependencies_apply() {
        let schema = json!({
            "type": "object",
            "dependentRequired": {"a": ["b"]},
            "if": {"properties": {"kind": {"const": "x"}}, "required": ["kind"]},
            "then": {"required": ["x"]},
            "else": {"not": {"required": ["x"]}}
        });
        assert!(validate(&schema, &json!({"kind": "x", "x": 1})).is_ok());
        assert!(validate(&schema, &json!({"kind": "x"})).is_err());
        assert!(validate(&schema, &json!({"kind": "y", "x": 1})).is_err());
        assert!(validate(&schema, &json!({"a": 1})).is_err());
        assert!(validate(&schema, &json!({"a": 1, "b": 2})).is_ok());
    }
}
