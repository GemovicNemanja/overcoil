//! Values a routine reports and a flow reads: a command's outputs and a service's readiness
//! value, each checked after redaction against the value schema its command declares
//! (`spec/results/result-file.md`, Outputs; `spec/results/flows.md`, Readiness).
//!
//! Both checks point at what they refuse in the order the document writes it, so they walk the
//! strict [`json`](crate::json) tree, which keeps member order, rather than a `serde_json::Value`,
//! which sorts members. Whether a value is valid is the `format` area's rule
//! (`spec/format/value-schemas.md`, validating a value): [`first_invalid`] finds nothing exactly
//! when `ValueSchema::accepts` holds, and only adds where the first fault is.

use overcoil_format::v2::ValueSchema;

use crate::json::{self, Node};
use crate::redact::Redaction;

/// `node` with every string and member name redacted of the known values, one marker for each
/// covered run (`spec/results/result-file.md`, Reading it). `changed` receives the pointer of the
/// first string redaction changed, or of the first member whose name it changed, in the order
/// the document writes them, unless it already holds one. A member's pointer is built from its
/// redacted name, so no pointer carries a known value.
pub fn redact(node: Node, redaction: &Redaction, at: &str, changed: &mut Option<String>) -> Node {
    if redaction.is_empty() {
        return node;
    }
    match node {
        Node::String(text) => {
            let redacted = redaction.redact_text(&text);
            if redacted != text && changed.is_none() {
                *changed = Some(at.to_owned());
            }
            Node::String(redacted)
        }
        Node::Array(items) => Node::Array(
            items
                .into_iter()
                .enumerate()
                .map(|(index, item)| {
                    redact(
                        item,
                        redaction,
                        &json::child(at, &index.to_string()),
                        changed,
                    )
                })
                .collect(),
        ),
        Node::Object(members) => Node::Object(redact_members(members, redaction, at, changed)),
        other => other,
    }
}

/// An object's members, each name and value redacted as [`redact`] redacts a node.
fn redact_members(
    members: Vec<(String, Node)>,
    redaction: &Redaction,
    at: &str,
    changed: &mut Option<String>,
) -> Vec<(String, Node)> {
    if redaction.is_empty() {
        return members;
    }
    members
        .into_iter()
        .map(|(name, value)| {
            let redacted = redaction.redact_text(&name);
            let pointer = json::child(at, &redacted);
            if redacted != name && changed.is_none() {
                *changed = Some(pointer.clone());
            }
            let value = redact(value, redaction, &pointer, changed);
            (redacted, value)
        })
        .collect()
}

/// The pointer of the first value in `node` that breaks `schema`, with `at` the pointer of
/// `node` itself, or `None` when the value is valid. A container is judged before what it holds,
/// so a wrong type or a count out of bounds points at the container; an array's elements and an
/// object's members follow in the order the document writes them; and a required member that is
/// absent points where it would be, after every member its object holds, in the order `required`
/// lists them.
pub fn first_invalid(schema: &ValueSchema, node: &Node, at: &str) -> Option<String> {
    match (schema, node) {
        (
            ValueSchema::Array {
                items,
                min_items,
                max_items,
            },
            Node::Array(elements),
        ) => {
            let count = elements.len() as u64;
            if min_items.is_some_and(|min| count < min) || count > *max_items {
                return Some(at.to_owned());
            }
            elements.iter().enumerate().find_map(|(index, element)| {
                first_invalid(items, element, &json::child(at, &index.to_string()))
            })
        }
        (
            ValueSchema::Object {
                properties,
                required,
            },
            Node::Object(members),
        ) => {
            let declared = members.iter().find_map(|(name, value)| {
                let member = properties.as_ref()?.get(name)?;
                first_invalid(member, value, &json::child(at, name))
            });
            declared.or_else(|| {
                required
                    .iter()
                    .flatten()
                    .find(|name| !members.iter().any(|(member, _)| member == *name))
                    .map(|name| json::child(at, name))
            })
        }
        (ValueSchema::Array { .. } | ValueSchema::Object { .. }, _) => Some(at.to_owned()),
        // A scalar schema: the format's rule decides, and the scalar is the first fault.
        _ => (!schema.accepts(&json::to_value(node))).then(|| at.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn schema(value: Value) -> ValueSchema {
        serde_json::from_value(value).unwrap()
    }

    fn node(text: &str) -> Node {
        json::parse(text, 64).unwrap()
    }

    fn files() -> ValueSchema {
        schema(json!({
            "type": "object",
            "required": ["count", "files"],
            "properties": {
                "count": {"type": "integer", "minimum": 0},
                "files": {"type": "array", "maxItems": 2, "items": {"type": "string", "maxLength": 4}},
                "nested": {
                    "type": "object",
                    "required": ["ok"],
                    "properties": {"ok": {"type": "boolean"}}
                }
            }
        }))
    }

    #[test]
    fn the_first_fault_is_found_in_the_order_the_document_writes_it() {
        let schema = files();
        for (text, expected) in [
            (r#"{"count":1,"files":["a"]}"#, None),
            (r#"{"count":1,"files":[],"extra":1.5}"#, None),
            (r#"{"files":["a"],"count":-1}"#, Some("/count")),
            (r#"{"count":-1,"files":["toolong"]}"#, Some("/count")),
            (r#"{"files":["toolong"],"count":-1}"#, Some("/files/0")),
            (r#"{"count":1,"files":["a","b","c"]}"#, Some("/files")),
            (r#"{"count":1,"files":"a"}"#, Some("/files")),
            (r#"{"files":[]}"#, Some("/count")),
            (r#"{}"#, Some("/count")),
            (r#"{"count":1}"#, Some("/files")),
            (r#"{"count":1,"files":[],"nested":{}}"#, Some("/nested/ok")),
            (r#"{"nested":{"ok":1}}"#, Some("/nested/ok")),
            (r#"{"count":1.5,"files":[]}"#, Some("/count")),
            (r#"[1]"#, Some("")),
            (r#"null"#, Some("")),
        ] {
            let found = first_invalid(&schema, &node(text), "");
            assert_eq!(found.as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn a_pointer_escapes_member_names() {
        let schema = schema(json!({
            "type": "object",
            "properties": {"a/b~c": {"type": "integer"}}
        }));
        assert_eq!(
            first_invalid(&schema, &node(r#"{"a/b~c":"x"}"#), "/outputs").as_deref(),
            Some("/outputs/a~1b~0c")
        );
    }

    /// Finding no fault is exactly the format's verdict, over every value the documents above
    /// and a few more hold.
    #[test]
    fn no_fault_exactly_when_the_format_accepts_the_value() {
        let schema = files();
        let texts = [
            r#"{"count":1,"files":["a"]}"#,
            r#"{"count":0,"files":[],"nested":{"ok":true}}"#,
            r#"{"count":0,"files":[],"nested":{"ok":true,"more":[1,2]}}"#,
            r#"{"count":1,"files":["a","b","c"]}"#,
            r#"{"count":"1","files":[]}"#,
            r#"{"count":1,"files":[1]}"#,
            r#"{"count":1}"#,
            r#""text""#,
            r#"true"#,
            r#"{"count":9007199254740991,"files":["abcd","x"]}"#,
        ];
        for text in texts {
            let parsed = node(text);
            assert_eq!(
                first_invalid(&schema, &parsed, "").is_none(),
                schema.accepts(&json::to_value(&parsed)),
                "{text}"
            );
        }
    }

    #[test]
    fn redaction_reports_the_first_change_in_document_order() {
        let redaction = Redaction::new(["fake-secret"]);
        let mut changed = None;
        let redacted = redact(
            node(r#"{"a":"plain","fake-secret":1,"b":["x","fake-secret"]}"#),
            &redaction,
            "/outputs",
            &mut changed,
        );
        assert_eq!(changed.as_deref(), Some("/outputs/[redacted]"));
        assert_eq!(
            json::to_value(&redacted),
            json!({"a": "plain", "[redacted]": 1, "b": ["x", "[redacted]"]})
        );

        let mut changed = None;
        redact(
            node(r#"{"a":"plain","b":["x","a fake-secret here"]}"#),
            &redaction,
            "",
            &mut changed,
        );
        assert_eq!(changed.as_deref(), Some("/b/1"));

        let mut changed = None;
        let untouched = node(r#"{"a":"plain","b":[1,true,null]}"#);
        assert_eq!(
            redact(untouched.clone(), &redaction, "", &mut changed),
            untouched
        );
        assert_eq!(changed, None);
    }
}
