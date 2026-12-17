//! The types composition compares: what a source reads, what a place takes, and when one fits
//! the other (`spec/format/composition.md`, type checks).
//!
//! Every type is read from declarations alone. A declared type is a value schema; a literal, or
//! an item of a literal list, is the values themselves, which are checked whole against where
//! they go because they are known.

use overcoil_format::v2::{Parameter, ValueSchema};
use serde_json::Value;

/// Any integer a value may hold, which takes a key that is an integer.
const ANY_INTEGER: ValueSchema = ValueSchema::Integer {
    values: None,
    minimum: None,
    maximum: None,
};

/// What a source reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Type {
    /// Any value valid against the schema.
    Schema(ValueSchema),
    /// One of these values, each known: a literal, or every element of literal lists.
    Values(Vec<Value>),
}

impl Type {
    /// The type a JSON Pointer resolves to, or `None` when it resolves nowhere: in a schema as
    /// `spec/format/value-schemas.md` resolves it, and in known values only when it finds
    /// something in every one.
    pub(crate) fn resolve(&self, pointer: &str) -> Option<Self> {
        match self {
            Self::Schema(schema) => schema.resolve(pointer).cloned().map(Self::Schema),
            Self::Values(values) => values
                .iter()
                .map(|value| value.pointer(pointer).cloned())
                .collect::<Option<Vec<_>>>()
                .map(Self::Values),
        }
    }

    /// The type of a list's elements, or `None` when the type isn't a list.
    pub(crate) fn items(&self) -> Option<Self> {
        match self {
            Self::Schema(ValueSchema::Array { items, .. }) => Some(Self::Schema((**items).clone())),
            Self::Schema(_) => None,
            Self::Values(values) => values
                .iter()
                .map(|value| value.as_array().cloned())
                .collect::<Option<Vec<_>>>()
                .map(|lists| Self::Values(lists.into_iter().flatten().collect())),
        }
    }

    /// The most elements a list of this type can hold: the schema's `maxItems`, or the longest
    /// known list. `None` when the type isn't a list.
    pub(crate) fn max_items(&self) -> Option<u64> {
        match self {
            Self::Schema(ValueSchema::Array { max_items, .. }) => Some(*max_items),
            Self::Schema(_) => None,
            Self::Values(values) => values.iter().try_fold(0, |longest, value| {
                value
                    .as_array()
                    .map(|list| longest.max(u64::try_from(list.len()).unwrap_or(u64::MAX)))
            }),
        }
    }

    /// Whether every value is a string or an integer, as `dedupe_key` needs.
    pub(crate) fn is_key(&self) -> bool {
        match self {
            Self::Schema(schema) => matches!(
                schema,
                ValueSchema::String { .. } | ValueSchema::Integer { .. }
            ),
            Self::Values(values) => values
                .iter()
                .all(|value| value.is_string() || ANY_INTEGER.accepts(value)),
        }
    }
}

/// Whether a source's type fits a parameter: as [`fits`] does against the declaration's type,
/// and every value the source can give is valid for the declaration
/// ([`Parameter::accepts`]).
pub(crate) fn fits_parameter(source: &Type, parameter: &Parameter) -> bool {
    match source {
        Type::Values(values) => values.iter().all(|value| parameter.accepts(value)),
        Type::Schema(schema) => {
            fits_schema(schema, &parameter.value_schema())
                && listed(schema)
                    .iter()
                    .flatten()
                    .all(|value| parameter.accepts(value))
        }
    }
}

/// Whether a source's type fits a place's value schema.
pub(crate) fn fits(source: &Type, place: &ValueSchema) -> bool {
    match source {
        Type::Values(values) => values.iter().all(|value| place.accepts(value)),
        Type::Schema(schema) => fits_schema(schema, place),
    }
}

/// `P` fits `C` unless, recursively, they are different types; `C` lists values and `P` lists
/// none or one `C` doesn't; a value `P` lists is invalid against `C`; or, for objects, `C`
/// requires a member `P` doesn't require. Every other bound is checked against the value when a
/// step binds it.
fn fits_schema(source: &ValueSchema, place: &ValueSchema) -> bool {
    match (source, place) {
        (ValueSchema::String { .. }, ValueSchema::String { .. })
        | (ValueSchema::Integer { .. }, ValueSchema::Integer { .. }) => match listed(source) {
            None => listed(place).is_none(),
            Some(values) => values.iter().all(|value| place.accepts(value)),
        },
        (ValueSchema::Boolean {}, ValueSchema::Boolean {}) => true,
        (ValueSchema::Array { items: source, .. }, ValueSchema::Array { items: place, .. }) => {
            fits_schema(source, place)
        }
        (
            ValueSchema::Object {
                properties: source_properties,
                required: source_required,
            },
            ValueSchema::Object {
                properties: place_properties,
                required: place_required,
            },
        ) => {
            let required = |name: &String| source_required.iter().flatten().any(|n| n == name);
            place_required.iter().flatten().all(required)
                && place_properties.iter().flatten().all(|(name, place)| {
                    source_properties
                        .as_ref()
                        .and_then(|properties| properties.get(name))
                        .is_none_or(|source| fits_schema(source, place))
                })
        }
        _ => false,
    }
}

/// The values a string or integer schema lists through `enum`, as JSON values.
fn listed(schema: &ValueSchema) -> Option<Vec<Value>> {
    match schema {
        ValueSchema::String {
            values: Some(values),
            ..
        } => Some(values.iter().cloned().map(Value::String).collect()),
        ValueSchema::Integer {
            values: Some(values),
            ..
        } => Some(values.iter().map(|value| Value::from(*value)).collect()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema(value: Value) -> ValueSchema {
        serde_json::from_value(value).unwrap()
    }

    fn parameter(value: Value) -> Parameter {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn different_types_never_fit() {
        let string = schema(json!({"type": "string"}));
        let integer = schema(json!({"type": "integer"}));
        assert!(!fits_schema(&string, &integer));
        assert!(!fits_schema(&integer, &string));
        assert!(!fits_schema(&schema(json!({"type": "boolean"})), &string));
        assert!(fits_schema(&string, &string));
    }

    #[test]
    fn a_place_that_lists_values_takes_only_sources_listing_some_of_them() {
        let place = schema(json!({"type": "string", "enum": ["a", "b"]}));
        assert!(!fits_schema(&schema(json!({"type": "string"})), &place));
        assert!(fits_schema(
            &schema(json!({"type": "string", "enum": ["a"]})),
            &place
        ));
        assert!(!fits_schema(
            &schema(json!({"type": "string", "enum": ["a", "c"]})),
            &place
        ));
        let integers = schema(json!({"type": "integer", "enum": [1, 2]}));
        assert!(!fits_schema(&schema(json!({"type": "integer"})), &integers));
        assert!(fits_schema(
            &schema(json!({"type": "integer", "enum": [2]})),
            &integers
        ));
    }

    #[test]
    fn listed_values_must_be_valid_against_the_place() {
        let place = schema(json!({"type": "string", "maxLength": 2}));
        assert!(fits_schema(
            &schema(json!({"type": "string", "enum": ["ab"]})),
            &place
        ));
        assert!(!fits_schema(
            &schema(json!({"type": "string", "enum": ["abc"]})),
            &place
        ));
        let bounded = schema(json!({"type": "integer", "minimum": 0}));
        assert!(!fits_schema(
            &schema(json!({"type": "integer", "enum": [-1]})),
            &bounded
        ));
    }

    #[test]
    fn other_bounds_are_left_to_binding() {
        assert!(fits_schema(
            &schema(json!({"type": "string", "maxLength": 100})),
            &schema(json!({"type": "string", "maxLength": 2, "pattern": "[a-z]+"}))
        ));
        assert!(fits_schema(
            &schema(json!({"type": "array", "maxItems": 100, "items": {"type": "integer"}})),
            &schema(
                json!({"type": "array", "minItems": 1, "maxItems": 2, "items": {"type": "integer"}})
            )
        ));
    }

    #[test]
    fn arrays_fit_by_their_items() {
        let place = schema(json!({"type": "array", "maxItems": 3, "items": {"type": "string"}}));
        assert!(!fits_schema(
            &schema(json!({"type": "array", "maxItems": 3, "items": {"type": "integer"}})),
            &place
        ));
    }

    #[test]
    fn objects_fit_by_required_and_shared_members() {
        let place = schema(json!({
            "type": "object",
            "required": ["a"],
            "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}
        }));
        let missing = schema(json!({"type": "object", "properties": {"a": {"type": "string"}}}));
        assert!(!fits_schema(&missing, &place));
        let wrong_member = schema(json!({
            "type": "object",
            "required": ["a"],
            "properties": {"a": {"type": "string"}, "b": {"type": "string"}}
        }));
        assert!(!fits_schema(&wrong_member, &place));
        let fits_it = schema(json!({
            "type": "object",
            "required": ["a", "c"],
            "properties": {"a": {"type": "string"}, "c": {"type": "boolean"}}
        }));
        assert!(fits_schema(&fits_it, &place));
    }

    #[test]
    fn parameters_are_their_types() {
        let enumerated = parameter(json!({"name": "e", "type": "enum", "values": ["x"]}));
        assert!(!fits_parameter(
            &Type::Schema(schema(json!({"type": "string"}))),
            &enumerated
        ));
        let path = parameter(json!({"name": "p", "type": "path"}));
        assert!(fits_parameter(
            &Type::Schema(schema(json!({"type": "string"}))),
            &path
        ));
        let json_parameter = parameter(json!({
            "name": "j", "type": "json", "schema": {"type": "array", "maxItems": 2, "items": {"type": "boolean"}}
        }));
        assert!(fits_parameter(
            &Type::Schema(schema(
                json!({"type": "array", "maxItems": 9, "items": {"type": "boolean"}})
            )),
            &json_parameter
        ));
    }

    #[test]
    fn listed_values_meet_every_constraint_of_a_parameter() {
        let single_line = parameter(json!({"name": "t", "type": "text"}));
        let listing = |text: &str| {
            Type::Schema(ValueSchema::String {
                values: Some(vec![text.to_owned()]),
                min_length: None,
                max_length: None,
                pattern: None,
            })
        };
        assert!(fits_parameter(&listing("one line"), &single_line));
        assert!(!fits_parameter(&listing("two\nlines"), &single_line));
        let multiline = parameter(json!({"name": "t", "type": "text", "multiline": true}));
        assert!(fits_parameter(&listing("two\nlines"), &multiline));
    }

    #[test]
    fn a_literal_is_checked_whole() {
        let literal = |value: Value| Type::Values(vec![value]);
        let text = parameter(json!({"name": "t", "type": "text", "max_length": 3}));
        assert!(fits_parameter(&literal(json!("abc")), &text));
        assert!(!fits_parameter(&literal(json!("abcd")), &text));
        assert!(!fits_parameter(&literal(json!("a\0")), &text));
        let json_parameter = parameter(json!({
            "name": "j", "type": "json", "schema": {"type": "array", "maxItems": 1, "items": {"type": "integer"}}
        }));
        assert!(fits_parameter(&literal(json!([1])), &json_parameter));
        assert!(!fits_parameter(&literal(json!([1, 2])), &json_parameter));
        assert!(!fits(
            &literal(json!([1, 2])),
            &json_parameter.value_schema()
        ));
    }

    #[test]
    fn known_values_resolve_and_list_in_every_value() {
        let values = Type::Values(vec![json!([{"a": 1}]), json!([{"a": 2}, {"a": 3}])]);
        assert_eq!(values.max_items(), Some(2));
        let items = values.items().unwrap();
        assert_eq!(
            items.resolve("/a"),
            Some(Type::Values(vec![json!(1), json!(2), json!(3)]))
        );
        assert_eq!(items.resolve("/b"), None);
        assert_eq!(Type::Values(vec![json!("x")]).items(), None);
        assert!(Type::Values(vec![json!("x"), json!(2)]).is_key());
        assert!(!Type::Values(vec![json!(true)]).is_key());
        assert!(!Type::Schema(schema(json!({"type": "boolean"}))).is_key());
    }
}
