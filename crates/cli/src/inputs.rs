//! Turning `--param` strings into typed inputs: the conversion table of `spec/protocol/cli.md`
//! and the string forms of `spec/format/parameters.md`. `--inputs-json` values pass through
//! unchanged.

use std::io::Read;

use serde_json::{Map, Value, json};

use overcoil_format::json_string_form;
use overcoil_format::v2::{Parameter, ParameterType};
use overcoil_protocol::envelope::ProtocolError;

use crate::args::{ParamArg, ParamValue};
use crate::registry;

/// The largest integer the protocol carries.
const MAX_SAFE: i64 = (1 << 53) - 1;

fn field(name: &str) -> String {
    format!("/params/inputs/{name}")
}

/// Reads the `--inputs-json` source: a file, or stdin for `-`. The content must be one JSON
/// object; anything else is a usage error.
pub fn read_inputs_json(
    source: &str,
    stdin: &mut dyn Read,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let bytes = if source == "-" {
        let mut bytes = Vec::new();
        stdin.read_to_end(&mut bytes).map_err(|error| {
            registry::error(
                "usage_error",
                format!("--inputs-json couldn't read stdin: {error}."),
                None,
                json!({"argument": "--inputs-json"}),
            )
        })?;
        bytes
    } else {
        std::fs::read(source).map_err(|error| {
            registry::error(
                "usage_error",
                format!("--inputs-json couldn't read {source}: {error}."),
                None,
                json!({"argument": source}),
            )
        })?
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
        registry::error(
            "usage_error",
            format!("--inputs-json isn't JSON: {error}."),
            None,
            json!({"argument": source}),
        )
    })?;
    require_object(value, source)
}

/// The object an `--inputs-json` source must hold.
pub fn require_object(
    value: Value,
    source: &str,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match value {
        Value::Object(object) => Ok(object),
        _ => Err(registry::error(
            "usage_error",
            "--inputs-json holds a JSON object.",
            None,
            json!({"argument": source}),
        )),
    }
}

/// Converts every `--param` by its declaration and merges the `--inputs-json` object, in the
/// order `cli.md` gives: undeclared names, then sensitive parameters in the argument list, then
/// each value by its type. A name in both sources is a usage error.
pub fn convert(
    declared: &[Parameter],
    params: &[ParamArg],
    inputs_json: Option<Map<String, Value>>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let unknown: Vec<&str> = params
        .iter()
        .filter(|param| !declared.iter().any(|d| d.name() == param.name))
        .map(|param| param.name.as_str())
        .collect();
    if let Some(first) = unknown.first() {
        return Err(registry::error(
            "unknown_input",
            format!("The command declares no parameter {first}."),
            Some(&field(first)),
            json!({"unknown": unknown}),
        ));
    }
    let sensitive: Vec<&str> = params
        .iter()
        .filter(|param| {
            declared
                .iter()
                .any(|d| d.name() == param.name && is_sensitive(d))
        })
        .map(|param| param.name.as_str())
        .collect();
    if let Some(first) = sensitive.first() {
        return Err(registry::error(
            "sensitive_input_in_argv",
            format!("{first} is sensitive; give it with --inputs-json, not in the argument list."),
            Some(&field(first)),
            json!({"names": sensitive}),
        ));
    }
    let mut inputs = inputs_json.unwrap_or_default();
    for param in params {
        if inputs.contains_key(&param.name) {
            return Err(registry::error(
                "usage_error",
                format!("The input {} is given twice.", param.name),
                None,
                json!({"argument": param.written}),
            ));
        }
        let declaration = declared
            .iter()
            .find(|d| d.name() == param.name)
            .ok_or_else(|| registry::simple("internal_error", "unknown parameter after check"))?;
        let value = match &param.value {
            ParamValue::NotUtf8 => {
                return Err(invalid(&param.name, "encoding"));
            }
            ParamValue::Text(text) => match declaration.parameter_type() {
                ParameterType::Text | ParameterType::Enum | ParameterType::Path => {
                    Value::String(text.clone())
                }
                ParameterType::Integer => match integer(text) {
                    Some(n) => Value::from(n),
                    None => return Err(invalid(&param.name, "type")),
                },
                ParameterType::Boolean => match text.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => return Err(invalid(&param.name, "type")),
                },
                ParameterType::Json => match json_text(text) {
                    Some(value) => value,
                    None => return Err(invalid(&param.name, "type")),
                },
            },
        };
        inputs.insert(param.name.clone(), value);
    }
    Ok(inputs)
}

fn invalid(name: &str, constraint: &str) -> Box<ProtocolError> {
    registry::error(
        "invalid_input",
        format!("The value of {name} isn't in its declared form."),
        Some(&field(name)),
        json!({"constraint": constraint}),
    )
}

fn is_sensitive(parameter: &Parameter) -> bool {
    match parameter {
        Parameter::Text { sensitive, .. }
        | Parameter::Enum { sensitive, .. }
        | Parameter::Integer { sensitive, .. }
        | Parameter::Boolean { sensitive, .. }
        | Parameter::Path { sensitive, .. }
        | Parameter::Json { sensitive, .. } => sensitive.unwrap_or(false),
    }
}

/// The value a `json` parameter's string holds: one JSON text (RFC 8259) that isn't `null` and
/// has a string form, so every number in it is an integer within the safe range. Its schema is
/// the runtime's to check.
fn json_text(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text)
        .ok()
        .filter(|value| !value.is_null() && json_string_form(value).is_some())
}

/// The canonical decimal form `^(0|-?[1-9][0-9]*)$`, within the safe range.
fn integer(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.starts_with('0') && (digits.len() > 1 || text.starts_with('-')) {
        return None;
    }
    let value: i64 = text.parse().ok()?;
    (-MAX_SAFE..=MAX_SAFE).contains(&value).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_text_holds_one_value_with_a_string_form() {
        assert_eq!(json_text(" [1, \"a\"] "), Some(serde_json::json!([1, "a"])));
        assert!(json_text("{\"n\": -9007199254740991}").is_some());
        for bad in ["null", "1 2", "[1.5]", "{\"n\": 9007199254740992}", "", "x"] {
            assert_eq!(json_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn integers_take_only_the_canonical_form_within_the_safe_range() {
        assert_eq!(integer("0"), Some(0));
        assert_eq!(integer("-42"), Some(-42));
        assert_eq!(integer("9007199254740991"), Some(MAX_SAFE));
        assert_eq!(integer("-9007199254740991"), Some(-MAX_SAFE));
        for bad in [
            "-0",
            "007",
            "+1",
            "1e3",
            "",
            "-",
            "1.0",
            "9007199254740992",
            " 1",
        ] {
            assert_eq!(integer(bad), None, "{bad}");
        }
    }
}
