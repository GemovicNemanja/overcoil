//! Input binding: the value rules, string forms and environment bindings of
//! `spec/format/parameters.md`.
//!
//! Binding is pure. It takes a command's declarations and the values a requester supplied, and
//! it returns every parameter bound, by a supplied value or its default, or the first failure in
//! the order the `protocol` area fixes: missing inputs, then unknown ones, then invalid values.
//! Path existence is a file-system fact and is checked where a run is prepared, not here.
//!
//! [`bind_version_2`] binds a version 2 command's declarations the same way, taking each value as
//! JSON and deciding its validity with the format's own [`v2::Parameter::accepts`].

use std::collections::BTreeMap;

use serde_json::Value as JsonValue;

use overcoil_format::v2::{self, MAX_JSON_VALUE_BYTES, ParameterType};
use overcoil_format::{Parameter, Pattern, json_string_form};

/// The largest magnitude an integer input may have: 2^53 - 1.
pub const MAX_INTEGER: i64 = 9_007_199_254_740_991;

/// A typed value a requester supplies, or a declaration's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Integer(i64),
    Boolean(bool),
    /// A version 2 `json` parameter's value, as itself. No version 1 declaration accepts one.
    Json(JsonValue),
}

impl Value {
    /// The string form of `spec/format/parameters.md`: what an `argv` reference and an `OC_`
    /// binding carry, and for a `json` value its RFC 8785 form (`spec/format/value-schemas.md`),
    /// which a prepared invocation and a scope hold. A `json` value binding accepted always has
    /// one; a value with none, such as a float no declaration accepts, gives the empty string.
    pub fn string_form(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Integer(value) => value.to_string(),
            Self::Boolean(value) => value.to_string(),
            Self::Json(value) => json_string_form(value)
                .and_then(|form| String::from_utf8(form).ok())
                .unwrap_or_default(),
        }
    }
}

/// One bound parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundInput {
    pub value: Value,
    /// Whether the declaration is sensitive, so surfaces mask the value.
    pub sensitive: bool,
    /// Whether the value came from the declaration's default rather than the request.
    pub defaulted: bool,
}

/// Every declared parameter bound, by name.
pub type Bound = BTreeMap<String, BoundInput>;

/// Why binding failed, in the order the checks run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    /// Declared parameters with neither a value nor a default, in declaration order.
    Missing { names: Vec<String> },
    /// Supplied names no parameter declares, in name order.
    Unknown { names: Vec<String> },
    /// A value that breaks its declaration; `constraint` names the member it breaks, or `type`
    /// when the value has the wrong type, or `nul` when it holds U+0000.
    Invalid { name: String, constraint: String },
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing { names } => write!(f, "missing inputs: {}", names.join(", ")),
            Self::Unknown { names } => write!(f, "unknown inputs: {}", names.join(", ")),
            Self::Invalid { name, constraint } => {
                write!(f, "input {name} breaks its {constraint} constraint")
            }
        }
    }
}

impl std::error::Error for BindError {}

/// Binds every declared parameter, or reports the first kind of failure.
pub fn bind(params: &[Parameter], supplied: &BTreeMap<String, Value>) -> Result<Bound, BindError> {
    let missing: Vec<String> = params
        .iter()
        .filter(|param| !supplied.contains_key(param.name()) && default_of(param).is_none())
        .map(|param| param.name().to_owned())
        .collect();
    if !missing.is_empty() {
        return Err(BindError::Missing { names: missing });
    }
    let unknown: Vec<String> = supplied
        .keys()
        .filter(|name| !params.iter().any(|param| param.name() == *name))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(BindError::Unknown { names: unknown });
    }
    let mut bound = Bound::new();
    for param in params {
        let name = param.name();
        let (value, defaulted) = match supplied.get(name) {
            Some(value) => (value.clone(), false),
            None => match default_of(param) {
                Some(value) => (value, true),
                None => {
                    return Err(BindError::Missing {
                        names: vec![name.to_owned()],
                    });
                }
            },
        };
        if let Err(constraint) = check(param, &value) {
            return Err(BindError::Invalid {
                name: name.to_owned(),
                constraint: constraint.to_owned(),
            });
        }
        bound.insert(
            name.to_owned(),
            BoundInput {
                value,
                sensitive: is_sensitive(param),
                defaulted,
            },
        );
    }
    Ok(bound)
}

/// The declaration's default as a value, when it has one.
pub fn default_of(param: &Parameter) -> Option<Value> {
    match param {
        Parameter::Text { default, .. }
        | Parameter::Enum { default, .. }
        | Parameter::Path { default, .. } => default.clone().map(Value::Text),
        Parameter::Integer { default, .. } => default.map(Value::Integer),
        Parameter::Boolean { default, .. } => default.map(Value::Boolean),
    }
}

/// Whether the declaration is sensitive.
pub fn is_sensitive(param: &Parameter) -> bool {
    match param {
        Parameter::Text { sensitive, .. }
        | Parameter::Enum { sensitive, .. }
        | Parameter::Integer { sensitive, .. }
        | Parameter::Boolean { sensitive, .. }
        | Parameter::Path { sensitive, .. } => sensitive.unwrap_or(false),
    }
}

/// One parameter of a version 2 declaration, bound to its JSON value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundJson {
    pub value: JsonValue,
    pub parameter_type: ParameterType,
    /// Whether the declaration is sensitive, so surfaces mask the value.
    pub sensitive: bool,
    /// Whether the value came from the declaration's default rather than the request.
    pub defaulted: bool,
}

impl BoundJson {
    /// The value as a bound [`Value`]: a `json` parameter's as itself, whose string form a
    /// prepared invocation and a scope hold (`spec/policy/dispatch.md`), and every other type as
    /// the version 1 value of its type. None for a value of no such type, which binding refuses.
    pub fn as_value(&self) -> Option<Value> {
        match (self.parameter_type, &self.value) {
            (ParameterType::Json, value) => Some(Value::Json(value.clone())),
            (_, JsonValue::String(text)) => Some(Value::Text(text.clone())),
            (_, JsonValue::Bool(value)) => Some(Value::Boolean(*value)),
            (_, JsonValue::Number(number)) => number.as_i64().map(Value::Integer),
            _ => None,
        }
    }
}

/// Every declared version 2 parameter bound, by name.
pub type BoundVersion2 = BTreeMap<String, BoundJson>;

/// Binds every declared version 2 parameter, or reports the first kind of failure, in the order
/// [`bind`] reports them. A value is valid exactly when [`v2::Parameter::accepts`] holds; the
/// constraint a refusal names is the member the value breaks (`spec/protocol/errors.md`), `schema`
/// for a `json` value its schema refuses and `type` for one whose string form is too long
/// (`spec/protocol/operations.md`, `run.request`).
pub fn bind_version_2(
    params: &[v2::Parameter],
    supplied: &BTreeMap<String, JsonValue>,
) -> Result<BoundVersion2, BindError> {
    let missing: Vec<String> = params
        .iter()
        .filter(|param| {
            !supplied.contains_key(param.name()) && default_of_version_2(param).is_none()
        })
        .map(|param| param.name().to_owned())
        .collect();
    if !missing.is_empty() {
        return Err(BindError::Missing { names: missing });
    }
    let unknown: Vec<String> = supplied
        .keys()
        .filter(|name| !params.iter().any(|param| param.name() == *name))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(BindError::Unknown { names: unknown });
    }
    let mut bound = BoundVersion2::new();
    for param in params {
        let name = param.name();
        let (value, defaulted) = match supplied.get(name) {
            Some(value) => (value.clone(), false),
            None => match default_of_version_2(param) {
                Some(value) => (value, true),
                None => {
                    return Err(BindError::Missing {
                        names: vec![name.to_owned()],
                    });
                }
            },
        };
        if !param.accepts(&value) {
            return Err(BindError::Invalid {
                name: name.to_owned(),
                constraint: broken_constraint(param, &value).to_owned(),
            });
        }
        bound.insert(
            name.to_owned(),
            BoundJson {
                value,
                parameter_type: param.parameter_type(),
                sensitive: is_sensitive_version_2(param),
                defaulted,
            },
        );
    }
    Ok(bound)
}

/// A version 2 declaration's default as JSON, when it has one.
pub fn default_of_version_2(param: &v2::Parameter) -> Option<JsonValue> {
    match param {
        v2::Parameter::Text { default, .. }
        | v2::Parameter::Enum { default, .. }
        | v2::Parameter::Path { default, .. } => default.clone().map(JsonValue::String),
        v2::Parameter::Integer { default, .. } => default.map(JsonValue::from),
        v2::Parameter::Boolean { default, .. } => default.map(JsonValue::Bool),
        v2::Parameter::Json { default, .. } => default.clone(),
    }
}

/// Whether a version 2 declaration is sensitive. A `json` parameter never is.
pub fn is_sensitive_version_2(param: &v2::Parameter) -> bool {
    match param {
        v2::Parameter::Text { sensitive, .. }
        | v2::Parameter::Enum { sensitive, .. }
        | v2::Parameter::Integer { sensitive, .. }
        | v2::Parameter::Boolean { sensitive, .. }
        | v2::Parameter::Path { sensitive, .. } => sensitive.unwrap_or(false),
        v2::Parameter::Json { .. } => false,
    }
}

/// The member a value [`v2::Parameter::accepts`] refused breaks: for a type version 1 has, the
/// one [`check`] names against the declaration as version 1 writes it; for a `json` value,
/// `schema`, or `type` when it has no string form within its length bound.
fn broken_constraint(param: &v2::Parameter, value: &JsonValue) -> &'static str {
    let Some(declared) = param.version_1() else {
        return if json_string_form(value).is_some_and(|form| form.len() <= MAX_JSON_VALUE_BYTES) {
            "schema"
        } else {
            "type"
        };
    };
    let value = match value {
        JsonValue::String(text) => Value::Text(text.clone()),
        JsonValue::Bool(flag) => Value::Boolean(*flag),
        JsonValue::Number(number) => match number.as_i64() {
            Some(number) => Value::Integer(number),
            None => return "type",
        },
        _ => return "type",
    };
    // Both validators state the same rules, so a value `accepts` refused breaks one `check`
    // names; a value `check` lets through names its type.
    check(&declared, &value).err().unwrap_or("type")
}

/// The `OC_` variable a parameter binds: `OC_` and the name in ASCII uppercase.
pub fn binding_name(param_name: &str) -> String {
    format!("OC_{}", param_name.to_ascii_uppercase())
}

/// Checks one value against its declaration; the error names the constraint it breaks.
fn check(param: &Parameter, value: &Value) -> Result<(), &'static str> {
    if let Value::Text(text) = value
        && text.contains('\0')
    {
        return Err("nul");
    }
    match (param, value) {
        (
            Parameter::Text {
                min_length,
                max_length,
                pattern,
                multiline,
                ..
            },
            Value::Text(text),
        ) => {
            let length = text.chars().count();
            let min = usize::try_from(min_length.unwrap_or(0)).unwrap_or(usize::MAX);
            let max = usize::try_from(max_length.unwrap_or(4096)).unwrap_or(usize::MAX);
            if length < min {
                return Err("min_length");
            }
            if length > max {
                return Err("max_length");
            }
            if !multiline.unwrap_or(false) && (text.contains('\n') || text.contains('\r')) {
                return Err("multiline");
            }
            if let Some(pattern) = pattern {
                // A declaration that passed validation compiles; one that somehow doesn't can
                // match nothing, so the value is refused rather than let through.
                let matched = Pattern::compile(pattern).is_ok_and(|p| p.matches(text));
                if !matched {
                    return Err("pattern");
                }
            }
            Ok(())
        }
        (Parameter::Enum { values, .. }, Value::Text(text)) => {
            if values.iter().any(|allowed| allowed == text) {
                Ok(())
            } else {
                Err("values")
            }
        }
        (Parameter::Integer { min, max, .. }, Value::Integer(number)) => {
            if number.unsigned_abs() > MAX_INTEGER.unsigned_abs() {
                return Err("type");
            }
            if min.is_some_and(|min| *number < min) {
                return Err("min");
            }
            if max.is_some_and(|max| *number > max) {
                return Err("max");
            }
            Ok(())
        }
        (Parameter::Boolean { .. }, Value::Boolean(_)) => Ok(()),
        (Parameter::Path { .. }, Value::Text(text)) => {
            if text.is_empty() {
                Err("min_length")
            } else {
                Ok(())
            }
        }
        _ => Err("type"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str) -> Parameter {
        Parameter::Text {
            name: name.to_owned(),
            description: None,
            sensitive: None,
            default: None,
            min_length: None,
            max_length: None,
            pattern: None,
            multiline: None,
        }
    }

    fn supplied(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect()
    }

    #[test]
    fn missing_comes_before_unknown_and_invalid() {
        let params = [text("a"), text("b")];
        let error = bind(&params, &supplied(&[("zzz", Value::Integer(1))])).unwrap_err();
        assert_eq!(
            error,
            BindError::Missing {
                names: vec!["a".to_owned(), "b".to_owned()]
            }
        );
        let error = bind(
            &params,
            &supplied(&[
                ("a", Value::Integer(1)),
                ("b", Value::Text("x".to_owned())),
                ("zzz", Value::Boolean(true)),
            ]),
        )
        .unwrap_err();
        assert_eq!(
            error,
            BindError::Unknown {
                names: vec!["zzz".to_owned()]
            }
        );
        let error = bind(
            &params,
            &supplied(&[("a", Value::Integer(1)), ("b", Value::Text("x".to_owned()))]),
        )
        .unwrap_err();
        assert_eq!(
            error,
            BindError::Invalid {
                name: "a".to_owned(),
                constraint: "type".to_owned()
            }
        );
    }

    #[test]
    fn defaults_bind_and_are_marked() {
        let params = [Parameter::Integer {
            name: "n".to_owned(),
            description: None,
            sensitive: None,
            default: Some(3),
            min: Some(1),
            max: Some(5),
        }];
        let bound = bind(&params, &BTreeMap::new()).unwrap();
        assert_eq!(bound["n"].value, Value::Integer(3));
        assert!(bound["n"].defaulted);
        assert_eq!(
            bind(&params, &supplied(&[("n", Value::Integer(9))])).unwrap_err(),
            BindError::Invalid {
                name: "n".to_owned(),
                constraint: "max".to_owned()
            }
        );
        assert_eq!(
            bind(&params, &supplied(&[("n", Value::Integer(0))])).unwrap_err(),
            BindError::Invalid {
                name: "n".to_owned(),
                constraint: "min".to_owned()
            }
        );
        for beyond in [MAX_INTEGER + 1, i64::MIN] {
            assert_eq!(
                bind(&params, &supplied(&[("n", Value::Integer(beyond))])).unwrap_err(),
                BindError::Invalid {
                    name: "n".to_owned(),
                    constraint: "type".to_owned()
                }
            );
        }
    }

    #[test]
    fn text_constraints_name_the_member_they_break() {
        let param = Parameter::Text {
            name: "t".to_owned(),
            description: None,
            sensitive: Some(true),
            default: None,
            min_length: Some(2),
            max_length: Some(3),
            pattern: Some("[a-z]+".to_owned()),
            multiline: None,
        };
        let check = |value: &str| {
            bind(
                std::slice::from_ref(&param),
                &supplied(&[("t", Value::Text(value.to_owned()))]),
            )
        };
        assert!(
            matches!(check("a").unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "min_length")
        );
        assert!(
            matches!(check("abcd").unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "max_length")
        );
        assert!(
            matches!(check("a\nb").unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "multiline")
        );
        assert!(
            matches!(check("ab1").unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "pattern")
        );
        assert!(
            matches!(check("a\0b").unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "nul")
        );
        let bound = check("abc").unwrap();
        assert!(bound["t"].sensitive);
        assert!(!bound["t"].defaulted);
    }

    #[test]
    fn enums_paths_and_booleans() {
        let params = [
            Parameter::Enum {
                name: "e".to_owned(),
                description: None,
                sensitive: None,
                default: None,
                values: vec!["x".to_owned()],
            },
            Parameter::Path {
                name: "p".to_owned(),
                description: None,
                sensitive: None,
                default: None,
                must_exist: None,
                kind: None,
            },
            Parameter::Boolean {
                name: "b".to_owned(),
                description: None,
                sensitive: None,
                default: None,
            },
        ];
        let ok = supplied(&[
            ("e", Value::Text("x".to_owned())),
            ("p", Value::Text("./a".to_owned())),
            ("b", Value::Boolean(false)),
        ]);
        assert_eq!(bind(&params, &ok).unwrap().len(), 3);
        let mut bad = ok.clone();
        bad.insert("e".to_owned(), Value::Text("y".to_owned()));
        assert!(
            matches!(bind(&params, &bad).unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "values")
        );
        let mut bad = ok.clone();
        bad.insert("p".to_owned(), Value::Text(String::new()));
        assert!(
            matches!(bind(&params, &bad).unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "min_length")
        );
        let mut bad = ok;
        bad.insert("b".to_owned(), Value::Text("true".to_owned()));
        assert!(
            matches!(bind(&params, &bad).unwrap_err(), BindError::Invalid { constraint, .. } if constraint == "type")
        );
    }

    fn version_2(yaml_params: serde_json::Value) -> Vec<v2::Parameter> {
        serde_json::from_value(yaml_params).unwrap()
    }

    fn json_supplied(pairs: serde_json::Value) -> BTreeMap<String, JsonValue> {
        serde_json::from_value(pairs).unwrap()
    }

    #[test]
    fn version_2_binding_reports_failures_in_the_same_order() {
        let params = version_2(serde_json::json!([
            {"name": "a", "type": "text"},
            {"name": "b", "type": "integer", "default": 3, "min": 1, "max": 5},
        ]));
        assert_eq!(
            bind_version_2(&params, &json_supplied(serde_json::json!({"zzz": 1}))).unwrap_err(),
            BindError::Missing {
                names: vec!["a".to_owned()]
            }
        );
        assert_eq!(
            bind_version_2(
                &params,
                &json_supplied(serde_json::json!({"a": "x", "zzz": 1}))
            )
            .unwrap_err(),
            BindError::Unknown {
                names: vec!["zzz".to_owned()]
            }
        );
        let bound = bind_version_2(&params, &json_supplied(serde_json::json!({"a": "x"}))).unwrap();
        assert_eq!(bound["b"].value, serde_json::json!(3));
        assert!(bound["b"].defaulted && !bound["a"].defaulted);
        assert_eq!(bound["b"].as_value(), Some(Value::Integer(3)));
        for (value, constraint) in [
            (serde_json::json!(9), "max"),
            (serde_json::json!(0), "min"),
            (serde_json::json!("3"), "type"),
            (serde_json::json!(MAX_INTEGER + 1), "type"),
            (serde_json::json!(i64::MIN), "type"),
            (serde_json::json!(u64::MAX), "type"),
        ] {
            assert_eq!(
                bind_version_2(
                    &params,
                    &json_supplied(serde_json::json!({"a": "x", "b": value}))
                )
                .unwrap_err(),
                BindError::Invalid {
                    name: "b".to_owned(),
                    constraint: constraint.to_owned()
                },
                "{value}"
            );
        }
    }

    #[test]
    fn version_2_values_are_valid_exactly_when_the_declaration_accepts_them() {
        let params = version_2(serde_json::json!([
            {"name": "t", "type": "text", "min_length": 2, "max_length": 3, "pattern": "[a-z]+", "sensitive": true},
            {"name": "e", "type": "enum", "values": ["x"]},
            {"name": "p", "type": "path"},
            {"name": "f", "type": "boolean"},
            {"name": "j", "type": "json", "schema": {"type": "object", "required": ["n"], "properties": {"n": {"type": "integer"}}}},
        ]));
        let base = serde_json::json!({"t": "ab", "e": "x", "p": "./a", "f": true, "j": {"n": 1}});
        let bound = bind_version_2(&params, &json_supplied(base.clone())).unwrap();
        assert!(bound["t"].sensitive && !bound["j"].sensitive);
        assert_eq!(
            bound["j"].as_value(),
            Some(Value::Json(serde_json::json!({"n": 1})))
        );
        for (name, value, constraint) in [
            ("t", serde_json::json!("a"), "min_length"),
            ("t", serde_json::json!("abcd"), "max_length"),
            ("t", serde_json::json!("a\nb"), "multiline"),
            ("t", serde_json::json!("ab1"), "pattern"),
            ("t", serde_json::json!("a\0b"), "nul"),
            ("e", serde_json::json!("y"), "values"),
            ("p", serde_json::json!(""), "min_length"),
            ("f", serde_json::json!("true"), "type"),
            ("j", serde_json::json!({"n": "1"}), "schema"),
            ("j", serde_json::json!({"n": 1.5}), "type"),
        ] {
            let param = params.iter().find(|param| param.name() == name).unwrap();
            assert!(!param.accepts(&value), "{name} {value}");
            let mut supplied = base.clone();
            supplied[name] = value.clone();
            assert_eq!(
                bind_version_2(&params, &json_supplied(supplied)).unwrap_err(),
                BindError::Invalid {
                    name: name.to_owned(),
                    constraint: constraint.to_owned()
                },
                "{name} {value}"
            );
        }
    }

    #[test]
    fn string_forms_and_binding_names() {
        assert_eq!(Value::Integer(-7).string_form(), "-7");
        assert_eq!(Value::Integer(0).string_form(), "0");
        assert_eq!(Value::Boolean(true).string_form(), "true");
        assert_eq!(Value::Text(String::new()).string_form(), "");
        assert_eq!(
            Value::Json(serde_json::json!({"b": [true, "x"], "a": 1})).string_form(),
            r#"{"a":1,"b":[true,"x"]}"#
        );
        assert_eq!(Value::Json(serde_json::json!(1.5)).string_form(), "");
        assert_eq!(binding_name("max_age_2"), "OC_MAX_AGE_2");
    }

    #[test]
    fn no_version_1_declaration_accepts_a_json_value() {
        for param in [
            text("t"),
            Parameter::Path {
                name: "t".to_owned(),
                description: None,
                sensitive: None,
                default: None,
                must_exist: None,
                kind: None,
            },
        ] {
            assert_eq!(
                bind(
                    &[param],
                    &supplied(&[("t", Value::Json(serde_json::json!(["a"])))])
                )
                .unwrap_err(),
                BindError::Invalid {
                    name: "t".to_owned(),
                    constraint: "type".to_owned()
                }
            );
        }
    }
}
