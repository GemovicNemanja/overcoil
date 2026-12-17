//! Typed inputs from the file's declarations (`spec/format/`, parameters): each parameter's
//! default as text, whether it is sensitive, and a `json` value checked by the rule binding
//! applies, for an offer's inputs and setup's example. The runtime binds every value again.

use overcoil_format::json_string_form;
use overcoil_format::v2::{self};
use serde_json::Value as JsonValue;

use overcoil_protocol::ops::{InputValue, Inputs};

use super::error::ActionError;
use super::model::SheetModel;
use super::strings;

/// The parameters a form has a field for: every one the file declares, in its order.
fn sheet_parameters(sheet: &SheetModel) -> &[v2::Parameter] {
    sheet
        .show
        .authored
        .as_ref()
        .map(|authored| authored.params.as_slice())
        .unwrap_or_default()
}

/// Whether the file declares the parameter sensitive.
pub(crate) fn is_sensitive(parameter: &v2::Parameter) -> bool {
    let sensitive = match parameter {
        v2::Parameter::Text { sensitive, .. }
        | v2::Parameter::Path { sensitive, .. }
        | v2::Parameter::Enum { sensitive, .. }
        | v2::Parameter::Integer { sensitive, .. }
        | v2::Parameter::Boolean { sensitive, .. }
        | v2::Parameter::Json { sensitive, .. } => sensitive,
    };
    sensitive.unwrap_or(false)
}

/// The defaults a form starts with, as its fields hold them (`sheet_default`).
pub(crate) fn defaults(parameters: &[v2::Parameter]) -> std::collections::BTreeMap<String, String> {
    parameters
        .iter()
        .filter_map(|parameter| {
            sheet_default(parameter).map(|default| (parameter.name().to_owned(), default))
        })
        .collect()
}

/// Whether the file declares a default for the parameter, which a run that sends no value for
/// it binds.
pub(crate) fn has_default(parameter: &v2::Parameter) -> bool {
    match parameter {
        v2::Parameter::Text { default, .. }
        | v2::Parameter::Enum { default, .. }
        | v2::Parameter::Path { default, .. } => default.is_some(),
        v2::Parameter::Integer { default, .. } => default.is_some(),
        v2::Parameter::Boolean { default, .. } => default.is_some(),
        v2::Parameter::Json { default, .. } => default.is_some(),
    }
}

/// A declaration's default as its field holds it: a `json` one indented over several lines for
/// the person to edit, any other as `default_text` gives it.
fn sheet_default(parameter: &v2::Parameter) -> Option<String> {
    match parameter {
        v2::Parameter::Json { default, .. } => default.as_ref().map(json_field_text),
        other => default_text(other),
    }
}

/// A declaration's default as text, a `json` one as its string form; none without a default.
pub(crate) fn default_text(parameter: &v2::Parameter) -> Option<String> {
    match parameter {
        v2::Parameter::Text { default, .. }
        | v2::Parameter::Enum { default, .. }
        | v2::Parameter::Path { default, .. } => default.clone(),
        v2::Parameter::Integer { default, .. } => default.map(|value| value.to_string()),
        v2::Parameter::Boolean { default, .. } => default.map(|value| value.to_string()),
        v2::Parameter::Json { default, .. } => default
            .as_ref()
            .and_then(json_string_form)
            .and_then(|form| String::from_utf8(form).ok()),
    }
}

/// A JSON value indented over several lines, as a `json` field holds it.
fn json_field_text(value: &JsonValue) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

/// Whether a field's text holds nothing but white space, which sends nothing.
fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// The JSON value a `json` field's text holds, checked as binding checks it
/// (`v2::Parameter::accepts`), or why it isn't one the parameter takes: where the text stops
/// being JSON, or where the value breaks the parameter's schema and which keyword it breaks.
pub(crate) fn json_value(parameter: &v2::Parameter, text: &str) -> Result<JsonValue, String> {
    let value: JsonValue = serde_json::from_str(text)
        .map_err(|error| strings::json_syntax(error.line(), error.column(), error.is_eof()))?;
    if parameter.accepts(&value) {
        return Ok(value);
    }
    if let Some(problem) = parameter.value_schema().problem(&value) {
        return Err(strings::json_problem(&problem));
    }
    if value.as_str().is_some_and(|text| text.contains('\0')) {
        return Err(strings::JSON_STRING_HOLDS_NUL.to_owned());
    }
    // The rules `accepts` applies beyond the schema and U+0000 are the string form's: that it
    // has one, and its length.
    Err(match json_string_form(&value) {
        None => strings::JSON_NOT_WHOLE_NUMBERS.to_owned(),
        Some(form) => strings::json_too_long(form.len()),
    })
}

/// The typed inputs a form's values make. An empty value sends nothing, so a declared default
/// applies; a value that isn't its type is refused before anything is sent.
pub(crate) fn inputs(sheet: &SheetModel) -> Result<Inputs, ActionError> {
    let mut inputs = Inputs::new();
    for parameter in sheet_parameters(sheet) {
        let name = parameter.name();
        let Some(value) = sheet.values.get(name) else {
            continue;
        };
        let invalid = || ActionError::InvalidInput(name.to_owned());
        let typed = match parameter {
            _ if value.is_empty() => continue,
            v2::Parameter::Json { .. } if is_blank(value) => continue,
            v2::Parameter::Text { .. }
            | v2::Parameter::Enum { .. }
            | v2::Parameter::Path { .. } => InputValue::Text(value.clone()),
            v2::Parameter::Integer { .. } => {
                InputValue::Integer(value.parse().map_err(|_| invalid())?)
            }
            v2::Parameter::Boolean { .. } => {
                InputValue::Boolean(value.parse().map_err(|_| invalid())?)
            }
            v2::Parameter::Json { .. } => {
                InputValue::Json(json_value(parameter, value).map_err(|_| invalid())?)
            }
        };
        inputs.insert(name.to_owned(), typed);
    }
    Ok(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each reason a `json` field's value is refused has its own words: every keyword of the
    /// schema with the count's number agreeing, every type, a string holding U+0000, and a
    /// value whose string form is past the length bound.
    #[test]
    fn a_json_values_refusal_says_which_rule_it_breaks() {
        let declared = |schema: JsonValue| -> v2::Parameter {
            serde_json::from_value(
                serde_json::json!({"type": "json", "name": "v", "schema": schema}),
            )
            .unwrap()
        };
        let string = serde_json::json!({"type": "string"});
        let cases = [
            (
                serde_json::json!({"type": "string", "enum": ["a", "b"]}),
                "\"c\"",
                "The value must be one of \"a\", \"b\" (enum).",
            ),
            (
                serde_json::json!({"type": "string", "pattern": "^[a-z]+$"}),
                "\"A\"",
                "The value must match ^[a-z]+$ (pattern).",
            ),
            (
                serde_json::json!({"type": "string", "maxLength": 2}),
                "\"abc\"",
                "The value must be at most 2 characters long (maxLength).",
            ),
            (
                serde_json::json!({"type": "integer", "maximum": 5}),
                "6",
                "The value must be at most 5 (maximum).",
            ),
            (
                serde_json::json!({"type": "array", "minItems": 2, "maxItems": 9, "items": string}),
                "[\"a\"]",
                "The value must hold at least 2 items (minItems).",
            ),
            (
                serde_json::json!({"type": "array", "minItems": 1, "maxItems": 9, "items": string}),
                "[]",
                "The value must hold at least 1 item (minItems).",
            ),
            (
                serde_json::json!({"type": "integer"}),
                "\"x\"",
                "The value must be an integer (type).",
            ),
            (
                serde_json::json!({"type": "boolean"}),
                "1",
                "The value must be true or false (type).",
            ),
            (
                serde_json::json!({"type": "array", "maxItems": 9, "items": string}),
                "{}",
                "The value must be an array (type).",
            ),
            (string.clone(), "1", "The value must be a string (type)."),
            (
                string.clone(),
                "\"a\\u0000\"",
                strings::JSON_STRING_HOLDS_NUL,
            ),
        ];
        for (schema, text, refusal) in cases {
            let parameter = declared(schema);
            assert_eq!(
                json_value(&parameter, text),
                Err(refusal.to_owned()),
                "{text}"
            );
        }

        let long = JsonValue::String("x".repeat(v2::MAX_JSON_VALUE_BYTES + 1));
        let form = json_string_form(&long).unwrap();
        assert!(form.len() > v2::MAX_JSON_VALUE_BYTES);
        assert_eq!(
            json_value(&declared(string), &long.to_string()),
            Err(strings::json_too_long(form.len()))
        );
    }
}
