//! Deriving a tool's `inputSchema` and `outputSchema` from the operation behind it, by the rules
//! in `spec/mcp/tools.md`, so an operation and its tool can't disagree.
//!
//! The schemas the operations reach are embedded at compile time and found by their `$id`. A
//! derived schema carries every definition it reaches in its own `$defs`, with every reference
//! rewritten to point there, so no reference leaves it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use super::surface::{SchemaKind, Tool};

/// The protocol's operations schema.
pub const OPERATIONS_ID: &str = "urn:overcoil:spec:protocol:operations:1";
/// The protocol's envelope schema.
pub const ENVELOPE_ID: &str = "urn:overcoil:spec:protocol:envelope:1";
/// This area's adapter schema.
pub const ADAPTER_ID: &str = "urn:overcoil:spec:mcp:adapter:1";

/// Every schema a tool's derived schemas may reach, as `(file, bytes)`.
const SCHEMA_FILES: &[(&str, &str)] = &[
    (
        "protocol/operations.schema.json",
        include_str!("../../../../spec/protocol/operations.schema.json"),
    ),
    (
        "protocol/envelope.schema.json",
        include_str!("../../../../spec/protocol/envelope.schema.json"),
    ),
    (
        "protocol/cli-output.schema.json",
        include_str!("../../../../spec/protocol/cli-output.schema.json"),
    ),
    (
        "mcp/adapter.schema.json",
        include_str!("../../../../spec/mcp/adapter.schema.json"),
    ),
    (
        "mcp/surface.schema.json",
        include_str!("../../../../spec/mcp/surface.schema.json"),
    ),
    (
        "scheduling/schedule.schema.json",
        include_str!("../../../../spec/scheduling/schedule.schema.json"),
    ),
    (
        "policy/record.schema.json",
        include_str!("../../../../spec/policy/record.schema.json"),
    ),
    (
        "policy/decisions.schema.json",
        include_str!("../../../../spec/policy/decisions.schema.json"),
    ),
    (
        "policy/invocation.schema.json",
        include_str!("../../../../spec/policy/invocation.schema.json"),
    ),
    (
        "format/frontmatter.schema.json",
        include_str!("../../../../spec/format/frontmatter.schema.json"),
    ),
    (
        "format/flow.schema.json",
        include_str!("../../../../spec/format/flow.schema.json"),
    ),
    (
        "results/flow-result.schema.json",
        include_str!("../../../../spec/results/flow-result.schema.json"),
    ),
    (
        "environment/profile.schema.json",
        include_str!("../../../../spec/environment/profile.schema.json"),
    ),
    (
        "storage/settings-file.schema.json",
        include_str!("../../../../spec/storage/settings-file.schema.json"),
    ),
];

/// Why a schema couldn't be derived. Every variant is a defect in the embedded schemas or in this
/// module, which the surface tests catch for every tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeriveError {
    /// A schema file isn't JSON or has no `$id`.
    Unreadable(String),
    /// A reference names a schema that isn't embedded.
    UnknownSchema(String),
    /// A reference points at nothing.
    Dangling(String),
    /// A reference points somewhere other than a named definition.
    NotADefinition(String),
    /// The operation's params or result isn't an object schema.
    NotAnObject(String),
}

impl fmt::Display for DeriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(file) => write!(f, "{file} is not a schema with an $id"),
            Self::UnknownSchema(reference) => write!(f, "{reference} names no embedded schema"),
            Self::Dangling(reference) => write!(f, "{reference} points at nothing"),
            Self::NotADefinition(reference) => write!(f, "{reference} is not a $defs entry"),
            Self::NotAnObject(pointer) => write!(f, "{pointer} is not an object schema"),
        }
    }
}

impl std::error::Error for DeriveError {}

/// The embedded schemas, by `$id`.
#[derive(Debug)]
pub struct Schemas {
    documents: BTreeMap<String, Value>,
}

/// The embedded schemas, parsed once.
pub fn schemas() -> Result<&'static Schemas, DeriveError> {
    static SCHEMAS: OnceLock<Result<Schemas, DeriveError>> = OnceLock::new();
    SCHEMAS
        .get_or_init(Schemas::load)
        .as_ref()
        .map_err(Clone::clone)
}

/// A definition some reference reaches: the schema that holds it and its name there.
type Origin = (String, String);

impl Schemas {
    fn load() -> Result<Self, DeriveError> {
        let mut documents = BTreeMap::new();
        for (file, text) in SCHEMA_FILES {
            let document: Value = serde_json::from_str(text)
                .map_err(|_| DeriveError::Unreadable((*file).to_owned()))?;
            let id = document
                .get("$id")
                .and_then(Value::as_str)
                .ok_or_else(|| DeriveError::Unreadable((*file).to_owned()))?
                .to_owned();
            documents.insert(id, document);
        }
        Ok(Self { documents })
    }

    /// The document with this `$id`.
    pub fn document(&self, id: &str) -> Option<&Value> {
        self.documents.get(id)
    }

    fn at(&self, id: &str, pointer: &str) -> Result<&Value, DeriveError> {
        self.documents
            .get(id)
            .ok_or_else(|| DeriveError::UnknownSchema(id.to_owned()))?
            .pointer(pointer)
            .ok_or_else(|| DeriveError::Dangling(format!("{id}#{pointer}")))
    }

    /// `$defs/operations/<op>/<member>` in the schema a tool's entry names, with a value that is
    /// only a reference replaced by what it names, so the root is always a schema of its own.
    fn operation_member(&self, tool: &Tool, member: &str) -> Result<(String, Value), DeriveError> {
        let base = match tool.schema {
            SchemaKind::Protocol => OPERATIONS_ID,
            SchemaKind::Adapter => ADAPTER_ID,
        };
        let pointer = format!("/$defs/operations/{}/{member}", escape(&tool.op));
        let mut base = base.to_owned();
        let mut node = self.at(&base, &pointer)?.clone();
        while let Some(reference) = only_reference(&node) {
            let (id, pointer) = split_reference(&base, &reference);
            node = self.at(&id, &pointer)?.clone();
            base = id;
        }
        Ok((base, node))
    }

    /// Where a reference in `base` finally points: a definition that is nothing but a
    /// reference to a definition of the same name elsewhere is the same definition, so it is
    /// followed.
    fn resolve(&self, base: &str, reference: &str) -> Result<(Origin, &Value), DeriveError> {
        let (mut id, mut pointer) = split_reference(base, reference);
        loop {
            let name = definition_name(&pointer)
                .ok_or_else(|| DeriveError::NotADefinition(reference.to_owned()))?
                .to_owned();
            let target = self.at(&id, &pointer)?;
            if let Some(next) = only_reference(target) {
                let (next_id, next_pointer) = split_reference(&id, &next);
                if definition_name(&next_pointer) == Some(name.as_str()) {
                    id = next_id;
                    pointer = next_pointer;
                    continue;
                }
            }
            return Ok(((id, name), target));
        }
    }

    /// The input schema of a tool (`spec/mcp/tools.md`, rules 1 to 3).
    pub fn input_schema(&self, tool: &Tool) -> Result<Value, DeriveError> {
        let (base, params) = self.operation_member(tool, "params")?;
        let Value::Object(mut root) = params else {
            return Err(DeriveError::NotAnObject(format!("{} params", tool.op)));
        };
        if let Some(Value::Object(properties)) = root.get_mut("properties") {
            for supplied in &tool.adapter_supplies {
                properties.remove(supplied);
            }
        }
        if let Some(Value::Array(required)) = root.get_mut("required") {
            required.retain(|name| {
                !tool
                    .adapter_supplies
                    .iter()
                    .any(|supplied| name.as_str() == Some(supplied))
            });
        }
        if self.deduplicated(&tool.op)? {
            let reference = json!({"$ref": format!("{ENVELOPE_ID}#/$defs/request_id")});
            match root.get_mut("properties") {
                Some(Value::Object(properties)) => {
                    properties.insert("request_id".to_owned(), reference);
                }
                _ => {
                    root.insert("properties".to_owned(), json!({"request_id": reference}));
                }
            }
            match root.get_mut("required") {
                Some(Value::Array(required)) => required.push(json!("request_id")),
                _ => {
                    root.insert("required".to_owned(), json!(["request_id"]));
                }
            }
        }
        let mut deriver = Deriver::new(self, &base);
        let root = Value::Object(root);
        deriver.collect(&base, &root)?;
        let names = deriver.names();
        let mut derived = deriver.rewrite(&base, &root, &names)?;
        deriver.attach(&mut derived, &names)?;
        Ok(derived)
    }

    /// The output schema of a tool (`spec/mcp/tools.md`, rule 4): the tool result body with its
    /// `result` replaced by the operation's result. The body's own description, which describes
    /// the template rather than this tool, is left out.
    pub fn output_schema(&self, tool: &Tool) -> Result<Value, DeriveError> {
        let (result_base, result) = self.operation_member(tool, "result")?;
        let mut body = self.at(ADAPTER_ID, "/$defs/tool_result")?.clone();
        let Some(body_object) = body.as_object_mut() else {
            return Err(DeriveError::NotAnObject("tool_result".to_owned()));
        };
        body_object.remove("description");
        if let Some(Value::Object(properties)) = body_object.get_mut("properties") {
            properties.insert("result".to_owned(), Value::Null);
        }
        let mut deriver = Deriver::new(self, &result_base);
        deriver.collect(ADAPTER_ID, &body)?;
        deriver.collect(&result_base, &result)?;
        let names = deriver.names();
        let mut derived = deriver.rewrite(ADAPTER_ID, &body, &names)?;
        let result = deriver.rewrite(&result_base, &result, &names)?;
        if let Some(Value::Object(properties)) = derived.get_mut("properties") {
            properties.insert("result".to_owned(), result);
        }
        deriver.attach(&mut derived, &names)?;
        Ok(derived)
    }

    /// Whether the envelope schema lists the operation as deduplicated.
    pub fn deduplicated(&self, op: &str) -> Result<bool, DeriveError> {
        let listed = self.at(ENVELOPE_ID, "/$defs/deduplicated_operation/enum")?;
        Ok(listed
            .as_array()
            .is_some_and(|ops| ops.iter().any(|listed| listed.as_str() == Some(op))))
    }
}

/// Collects the definitions a schema reaches and names them inside the derived schema.
struct Deriver<'a> {
    schemas: &'a Schemas,
    /// The schema whose definitions keep their own names when two share one.
    primary: String,
    /// Every definition reached, in a stable order.
    reached: BTreeSet<Origin>,
}

impl<'a> Deriver<'a> {
    fn new(schemas: &'a Schemas, primary: &str) -> Self {
        Self {
            schemas,
            primary: primary.to_owned(),
            reached: BTreeSet::new(),
        }
    }

    fn collect(&mut self, base: &str, node: &Value) -> Result<(), DeriveError> {
        match node {
            Value::Object(object) => {
                for (key, value) in object {
                    if is_schema_map(key) {
                        for schema in value.as_object().into_iter().flat_map(Map::values) {
                            self.collect(base, schema)?;
                        }
                    } else if key == "$ref" {
                        let Some(reference) = value.as_str() else {
                            continue;
                        };
                        let (origin, target) = self.schemas.resolve(base, reference)?;
                        if self.reached.insert(origin.clone()) {
                            self.collect(&origin.0, target)?;
                        }
                    } else if !is_literal(key) {
                        self.collect(base, value)?;
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.collect(base, item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The name each reached definition takes. A name reached from one place, or from several
    /// places holding the same reference-free content, is kept. When different definitions
    /// share a name, the primary schema's keeps it and each other one is prefixed with its
    /// schema's name, such as `envelope_next_step`.
    fn names(&self) -> BTreeMap<Origin, String> {
        let mut by_name: BTreeMap<&str, Vec<&Origin>> = BTreeMap::new();
        for origin in &self.reached {
            by_name.entry(origin.1.as_str()).or_default().push(origin);
        }
        let mut names = BTreeMap::new();
        for (name, mut origins) in by_name {
            let content = |origin: &Origin| {
                self.schemas
                    .at(&origin.0, &format!("/$defs/{}", escape(&origin.1)))
                    .ok()
                    .cloned()
            };
            let first = content(origins[0]);
            let same = first.as_ref().is_some_and(|first| !has_reference(first))
                && origins.iter().all(|origin| content(origin) == first);
            if origins.len() == 1 || same {
                for origin in origins {
                    names.insert(origin.clone(), name.to_owned());
                }
                continue;
            }
            origins.sort_by_key(|origin| (origin.0 != self.primary, origin.0.clone()));
            for (index, origin) in origins.into_iter().enumerate() {
                let assigned = if index == 0 {
                    name.to_owned()
                } else {
                    format!("{}_{name}", schema_name(&origin.0))
                };
                names.insert(origin.clone(), assigned);
            }
        }
        names
    }

    fn rewrite(
        &self,
        base: &str,
        node: &Value,
        names: &BTreeMap<Origin, String>,
    ) -> Result<Value, DeriveError> {
        Ok(match node {
            Value::Object(object) => {
                let mut out = Map::new();
                for (key, value) in object {
                    if is_schema_map(key)
                        && let Value::Object(schemas) = value
                    {
                        let mut rewritten = Map::new();
                        for (name, schema) in schemas {
                            rewritten.insert(name.clone(), self.rewrite(base, schema, names)?);
                        }
                        out.insert(key.clone(), Value::Object(rewritten));
                    } else if key == "$ref"
                        && let Some(reference) = value.as_str()
                    {
                        let (origin, _) = self.schemas.resolve(base, reference)?;
                        let name = names
                            .get(&origin)
                            .ok_or_else(|| DeriveError::Dangling(reference.to_owned()))?;
                        out.insert(key.clone(), json!(format!("#/$defs/{name}")));
                    } else if is_literal(key) {
                        out.insert(key.clone(), value.clone());
                    } else {
                        out.insert(key.clone(), self.rewrite(base, value, names)?);
                    }
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.rewrite(base, item, names))
                    .collect::<Result<_, _>>()?,
            ),
            other => other.clone(),
        })
    }

    /// Adds the reached definitions to the derived root as `$defs`, when there are any.
    fn attach(
        &self,
        root: &mut Value,
        names: &BTreeMap<Origin, String>,
    ) -> Result<(), DeriveError> {
        if names.is_empty() {
            return Ok(());
        }
        let mut definitions = Map::new();
        for (origin, name) in names {
            let pointer = format!("/$defs/{}", escape(&origin.1));
            let content = self.schemas.at(&origin.0, &pointer)?;
            definitions.insert(name.clone(), self.rewrite(&origin.0, content, names)?);
        }
        if let Some(object) = root.as_object_mut() {
            object.insert("$defs".to_owned(), Value::Object(definitions));
        }
        Ok(())
    }
}

/// Keywords whose value is data, not a schema, so a `$ref` member inside it is no reference.
fn is_literal(key: &str) -> bool {
    matches!(key, "const" | "enum" | "default" | "examples")
}

/// Keywords whose value maps names to schemas, so every member is a schema whatever its name.
fn is_schema_map(key: &str) -> bool {
    matches!(key, "properties" | "patternProperties" | "$defs")
}

/// The reference a schema consists of, when it is nothing else.
fn only_reference(node: &Value) -> Option<String> {
    let object = node.as_object()?;
    if object.len() != 1 {
        return None;
    }
    object.get("$ref")?.as_str().map(str::to_owned)
}

fn has_reference(node: &Value) -> bool {
    match node {
        Value::Object(object) => object.iter().any(|(key, value)| {
            if is_schema_map(key) {
                value
                    .as_object()
                    .is_some_and(|schemas| schemas.values().any(has_reference))
            } else {
                key == "$ref" || (!is_literal(key) && has_reference(value))
            }
        }),
        Value::Array(items) => items.iter().any(has_reference),
        _ => false,
    }
}

/// A reference as the `$id` of the schema it names and a JSON Pointer inside it.
fn split_reference(base: &str, reference: &str) -> (String, String) {
    match reference.split_once('#') {
        Some(("", pointer)) => (base.to_owned(), pointer.to_owned()),
        Some((id, pointer)) => (id.to_owned(), pointer.to_owned()),
        None => (reference.to_owned(), String::new()),
    }
}

/// The name of the definition a pointer names, when it names one directly.
fn definition_name(pointer: &str) -> Option<&str> {
    let name = pointer.strip_prefix("/$defs/")?;
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

/// The short name of a schema, from its `$id`: `urn:overcoil:spec:protocol:envelope:1` is
/// `envelope`, with `-` written `_`.
fn schema_name(id: &str) -> String {
    let mut parts = id.rsplit(':');
    let _version = parts.next();
    parts.next().unwrap_or(id).replace('-', "_")
}

/// Escapes a JSON Pointer segment (RFC 6901).
fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_split_into_a_schema_and_a_pointer() {
        assert_eq!(
            split_reference(OPERATIONS_ID, "#/$defs/page"),
            (OPERATIONS_ID.to_owned(), "/$defs/page".to_owned())
        );
        assert_eq!(
            split_reference(OPERATIONS_ID, &format!("{ENVELOPE_ID}#/$defs/error")),
            (ENVELOPE_ID.to_owned(), "/$defs/error".to_owned())
        );
        assert_eq!(definition_name("/$defs/page"), Some("page"));
        assert_eq!(
            definition_name("/$defs/operations/run.request/params"),
            None
        );
        assert_eq!(schema_name(ENVELOPE_ID), "envelope");
        assert_eq!(
            schema_name("urn:overcoil:spec:protocol:cli-output:1"),
            "cli_output"
        );
    }

    #[test]
    fn an_alias_of_a_definition_of_the_same_name_is_that_definition() {
        let schemas = schemas().unwrap();
        let ((id, name), _) = schemas.resolve(OPERATIONS_ID, "#/$defs/error").unwrap();
        assert_eq!((id.as_str(), name.as_str()), (ENVELOPE_ID, "error"));
    }
}
