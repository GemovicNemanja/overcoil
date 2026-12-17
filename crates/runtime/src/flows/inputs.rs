//! A flow's own inputs, and the inputs each step binds for its child from them.
//!
//! The runtime holds a sensitive value only in memory and never stores it
//! (`spec/storage/layout.md`, never persisted): the inputs a flow's request bound are held for the
//! flow's life, and after a restart the flow reads its inputs back from its run's record, where
//! a sensitive one is masked and so isn't available any more (`spec/format/flows.md`, when an
//! input isn't available).

use std::collections::BTreeMap;

use serde_json::{Map, Value as JsonValue};

use overcoil_engine::bind::{self, BindError, Bound, BoundVersion2, Value};
use overcoil_format::Parameter;
use overcoil_format::v2::{self, ParameterType};
use overcoil_protocol::ops::{BoundInputs as RecordedInputs, BoundValue as RecordedValue};

use super::plan::{Binding, PlanStep};

/// One of the flow's own inputs: its value, or none when it is sensitive and a restart lost it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowInput {
    pub value: Option<JsonValue>,
    pub sensitive: bool,
}

/// The flow's own inputs by parameter name.
pub type FlowInputs = BTreeMap<String, FlowInput>;

/// The inputs a flow's request bound, every value held.
pub fn from_bound(bound: &BoundVersion2) -> FlowInputs {
    bound
        .iter()
        .map(|(name, input)| {
            (
                name.clone(),
                FlowInput {
                    value: Some(input.value.clone()),
                    sensitive: input.sensitive,
                },
            )
        })
        .collect()
}

/// The inputs a flow's run recorded, read back against the flow's declarations: a masked value
/// is a sensitive one the store never held, and a `json` value is the value itself. A `json`
/// value is never sensitive, so for a `json` parameter an object that reads as a mask is that
/// value.
pub fn from_record(params: &[v2::Parameter], inputs_json: &str) -> FlowInputs {
    let recorded: RecordedInputs = serde_json::from_str(inputs_json).unwrap_or_default();
    params
        .iter()
        .filter_map(|param| {
            let recorded = recorded.get(param.name())?;
            let value = match (recorded, param.parameter_type()) {
                (RecordedValue::Masked(masked), ParameterType::Json) => {
                    serde_json::to_value(masked).ok()
                }
                (RecordedValue::Masked(_), _) => None,
                (RecordedValue::Text(text), _) => Some(JsonValue::String(text.clone())),
                (RecordedValue::Integer(n), _) => Some(JsonValue::from(*n)),
                (RecordedValue::Boolean(b), _) => Some(JsonValue::Bool(*b)),
                (RecordedValue::Json(value), _) => Some(value.clone()),
            };
            Some((
                param.name().to_owned(),
                FlowInput {
                    value,
                    sensitive: bind::is_sensitive_version_2(param),
                },
            ))
        })
        .collect()
}

/// Version 2 bound inputs as the gates take them: each value as a bound [`Value`], a `json` one
/// as itself, whose string form a prepared invocation and a scope hold.
pub fn as_bound(bound: &BoundVersion2) -> Bound {
    bound
        .iter()
        .filter_map(|(name, input)| {
            input.as_value().map(|value| {
                (
                    name.clone(),
                    bind::BoundInput {
                        value,
                        sensitive: input.sensitive,
                        defaulted: input.defaulted,
                    },
                )
            })
        })
        .collect()
}

/// What binding a step's inputs gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepInputs {
    /// Every parameter the child declares, bound.
    Bound(Bound),
    /// A flow input the step reads isn't available: a sensitive one a restart lost.
    Unavailable,
    /// A value the step bound is invalid for its child's declaration.
    Invalid(BindError),
}

/// What the steps that ran produced, which a later step's `{from}` bindings read
/// (`spec/format/flows.md`, bindings): each one's outputs once its run ended and they were
/// accepted, the outputs of each item of a fan-out step in item order, none for an item whose
/// outputs aren't available, and each step's deliverables in result order, each by its label
/// with its resolved absolute path, or none when it doesn't resolve to a file; and what a scope
/// holds for the steps inside it: each service's readiness value once it reported ready, and
/// each lease's integer while its scope holds it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Products {
    pub outputs: BTreeMap<String, Map<String, JsonValue>>,
    pub collected: BTreeMap<String, Vec<Option<Map<String, JsonValue>>>>,
    pub deliverables: BTreeMap<String, Vec<(String, Option<String>)>>,
    pub ready: BTreeMap<String, JsonValue>,
    pub leases: BTreeMap<String, u16>,
}

impl Products {
    /// The value at `pointer` in `step`'s outputs, when they are available and the pointer finds
    /// one.
    pub fn output(&self, step: &str, pointer: &str) -> Option<JsonValue> {
        self.outputs
            .get(step)
            .and_then(|outputs| JsonValue::Object(outputs.clone()).pointer(pointer).cloned())
    }

    /// The values at `pointer` in the outputs of every item of the fan-out step `step`, in item
    /// order, leaving out each item whose value isn't available: always a list, empty when no
    /// item gave one.
    pub fn collect(&self, step: &str, pointer: &str) -> JsonValue {
        JsonValue::Array(
            self.collected
                .get(step)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|outputs| JsonValue::Object(outputs.clone()).pointer(pointer).cloned())
                .collect(),
        )
    }

    /// The resolved path of the first deliverable labelled `label` in `step`'s result.
    fn deliverable(&self, step: &str, label: &str) -> Option<JsonValue> {
        self.deliverables
            .get(step)?
            .iter()
            .find(|(named, _)| named == label)?
            .1
            .clone()
            .map(JsonValue::String)
    }
}

/// The current items a step binds against, each by the name its fan-out gives it: the item of
/// the fan-out scope around it, then the item of its own fan-out.
pub type Items = [(String, JsonValue)];

/// The value a binding reads, or none when it isn't available (`spec/format/flows.md`, when an
/// input isn't available): a literal; a flow input, none when it is a sensitive one a restart
/// lost; an earlier step's output or deliverable; the collected outputs of a fan-out's items,
/// always available; the value at a pointer in the current item of the fan-out it names, its own
/// or its scope's, among `items`; the value at a pointer in a service's readiness value; or a
/// lease's integer.
pub fn resolve(
    binding: &Binding,
    flow: &FlowInputs,
    products: &Products,
    items: &Items,
) -> Option<JsonValue> {
    match binding {
        Binding::Literal(value) => Some(value.clone()),
        Binding::Input(input) => flow.get(input).and_then(|input| input.value.clone()),
        Binding::Output { step, pointer } => products.output(step, pointer),
        Binding::Collect { step, pointer } => Some(products.collect(step, pointer)),
        Binding::Deliverable { step, label } => products.deliverable(step, label),
        Binding::Each { item, pointer } => items
            .iter()
            .find(|(name, _)| name == item)
            .and_then(|(_, value)| value.pointer(pointer).cloned()),
        Binding::Ready { service, pointer } => products
            .ready
            .get(service)
            .and_then(|ready| ready.pointer(pointer).cloned()),
        Binding::Lease(name) => products
            .leases
            .get(name)
            .map(|value| JsonValue::from(*value)),
    }
}

/// A child's parameter declarations, which a step binds its inputs against.
#[derive(Debug, Clone, PartialEq)]
pub enum ChildParams {
    Version1(Vec<Parameter>),
    Version2(Vec<v2::Parameter>),
}

/// The inputs a step binds for its child: each literal, each flow input it reads, each value an
/// earlier step produced and each value its current items hold, with the child's defaults for
/// what it leaves unbound, each checked against the child's declaration. A version 2 child takes
/// each value as JSON, a `json` one as itself.
pub fn bind_step(
    step: &PlanStep,
    child: &ChildParams,
    flow: &FlowInputs,
    products: &Products,
    items: &Items,
) -> StepInputs {
    let Some(supplied) = supplied(step, flow, products, items) else {
        return StepInputs::Unavailable;
    };
    match child {
        ChildParams::Version1(params) => bind_version_1(params, supplied),
        ChildParams::Version2(params) => match bind::bind_version_2(params, &supplied) {
            Ok(bound) => StepInputs::Bound(as_bound(&bound)),
            Err(error) => StepInputs::Invalid(error),
        },
    }
}

/// The inputs a `flow` step binds for its sub-flow, against the sub-flow's declarations as a
/// flow's own request binds them, so the sub-flow holds them as its own inputs; or why they don't
/// bind.
pub fn bind_sub_flow(
    step: &PlanStep,
    params: &[v2::Parameter],
    flow: &FlowInputs,
    products: &Products,
    items: &Items,
) -> Result<BoundVersion2, StepInputs> {
    let supplied = supplied(step, flow, products, items).ok_or(StepInputs::Unavailable)?;
    bind::bind_version_2(params, &supplied).map_err(StepInputs::Invalid)
}

/// The value of each binding a step writes, or none when one isn't available.
fn supplied(
    step: &PlanStep,
    flow: &FlowInputs,
    products: &Products,
    items: &Items,
) -> Option<BTreeMap<String, JsonValue>> {
    step.bindings
        .iter()
        .map(|(name, binding)| Some((name.clone(), resolve(binding, flow, products, items)?)))
        .collect()
}

/// Binds JSON values against a version 1 child, each as the version 1 value of its type.
fn bind_version_1(params: &[Parameter], values: BTreeMap<String, JsonValue>) -> StepInputs {
    let mut supplied = BTreeMap::new();
    for (name, value) in values {
        let value = match value {
            JsonValue::String(text) => Value::Text(text),
            JsonValue::Bool(b) => Value::Boolean(b),
            JsonValue::Number(number) => match number.as_i64() {
                Some(n) => Value::Integer(n),
                None => {
                    return StepInputs::Invalid(BindError::Invalid {
                        name: name.clone(),
                        constraint: "type".to_owned(),
                    });
                }
            },
            _ => {
                return StepInputs::Invalid(BindError::Invalid {
                    name: name.clone(),
                    constraint: "type".to_owned(),
                });
            }
        };
        supplied.insert(name, value);
    }
    match bind::bind(params, &supplied) {
        Ok(bound) => StepInputs::Bound(bound),
        Err(error) => StepInputs::Invalid(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> Vec<v2::Parameter> {
        serde_json::from_value(serde_json::json!([
            {"name": "word", "type": "text"},
            {"name": "token", "type": "text", "sensitive": true},
            {"name": "shape", "type": "json", "schema": {"type": "object"}},
        ]))
        .unwrap()
    }

    #[test]
    fn a_restart_loses_only_the_sensitive_inputs() {
        let supplied = serde_json::from_value(serde_json::json!({
            "word": "hi", "token": "s3cret", "shape": {"b": 1, "a": [2]}
        }))
        .unwrap();
        let bound = bind::bind_version_2(&params(), &supplied).unwrap();
        let held = from_bound(&bound);
        assert_eq!(held["token"].value, Some(JsonValue::from("s3cret")));
        let recorded = crate::gates::masked_inputs(&as_bound(&bound));
        let text = serde_json::to_string(&recorded).unwrap();
        assert!(!text.contains("s3cret"));
        // The record holds a `json` value as itself.
        assert_eq!(
            serde_json::from_str::<JsonValue>(&text).unwrap()["shape"],
            serde_json::json!({"a": [2], "b": 1})
        );
        let read = from_record(&params(), &text);
        assert_eq!(read["word"].value, Some(JsonValue::from("hi")));
        assert_eq!(read["token"].value, None);
        assert!(read["token"].sensitive);
        assert_eq!(
            read["shape"].value,
            Some(serde_json::json!({"a": [2], "b": 1}))
        );
    }

    #[test]
    fn a_recorded_json_value_reads_back_as_itself_whatever_its_shape() {
        let params: Vec<v2::Parameter> = serde_json::from_value(serde_json::json!([
            {"name": "label", "type": "json", "schema": {"type": "string"}},
            {"name": "shape", "type": "json", "schema": {"type": "object"}},
        ]))
        .unwrap();
        // A `json` value that is a string, and an object that reads as a mask, are the values.
        let read = from_record(
            &params,
            r#"{"label": "weekly", "shape": {"masked": true, "param": "shape"}}"#,
        );
        assert_eq!(read["label"].value, Some(JsonValue::from("weekly")));
        assert_eq!(
            read["shape"].value,
            Some(serde_json::json!({"masked": true, "param": "shape"}))
        );
        assert!(!read["shape"].sensitive);
    }

    #[test]
    fn a_version_2_child_takes_a_json_value_as_itself() {
        let child = ChildParams::Version2(
            serde_json::from_value(serde_json::json!([
                {"name": "shape", "type": "json", "schema": {"type": "object", "required": ["n"], "properties": {"n": {"type": "integer"}}}},
                {"name": "word", "type": "text", "default": "hi"},
            ]))
            .unwrap(),
        );
        let step = |value: JsonValue| PlanStep {
            bindings: vec![("shape".to_owned(), Binding::Literal(value))],
            ..PlanStep::new("shape", "c")
        };
        let StepInputs::Bound(bound) = bind_step(
            &step(serde_json::json!({"n": 2})),
            &child,
            &FlowInputs::new(),
            &Products::default(),
            &[],
        ) else {
            panic!("the step binds");
        };
        assert_eq!(
            bound["shape"].value,
            Value::Json(serde_json::json!({"n": 2}))
        );
        assert_eq!(bound["word"].value, Value::Text("hi".to_owned()));
        assert!(bound["word"].defaulted);
        assert_eq!(
            bind_step(
                &step(serde_json::json!({"n": "2"})),
                &child,
                &FlowInputs::new(),
                &Products::default(),
                &[],
            ),
            StepInputs::Invalid(BindError::Invalid {
                name: "shape".to_owned(),
                constraint: "schema".to_owned()
            })
        );
    }

    #[test]
    fn a_step_reads_an_earlier_steps_outputs_and_deliverables() {
        let child = ChildParams::Version2(
            serde_json::from_value(serde_json::json!([
                {"name": "word", "type": "text"},
                {"name": "report", "type": "path", "default": "none"},
            ]))
            .unwrap(),
        );
        let products = Products {
            outputs: [(
                "scan".to_owned(),
                serde_json::from_value(serde_json::json!({"words": ["hi", "there"]})).unwrap(),
            )]
            .into_iter()
            .collect(),
            deliverables: [(
                "scan".to_owned(),
                vec![
                    ("listing".to_owned(), None),
                    (
                        "report".to_owned(),
                        Some("/runs/r/artifacts/report.md".to_owned()),
                    ),
                    (
                        "report".to_owned(),
                        Some("/runs/r/artifacts/later.md".to_owned()),
                    ),
                ],
            )]
            .into_iter()
            .collect(),
            ..Products::default()
        };
        let step = |bindings: Vec<(&str, Binding)>| PlanStep {
            bindings: bindings
                .into_iter()
                .map(|(name, binding)| (name.to_owned(), binding))
                .collect(),
            ..PlanStep::new("use", "c")
        };
        let output = |step: &str, pointer: &str| Binding::Output {
            step: step.to_owned(),
            pointer: pointer.to_owned(),
        };
        let deliverable = |label: &str| Binding::Deliverable {
            step: "scan".to_owned(),
            label: label.to_owned(),
        };
        let bind =
            |bindings| bind_step(&step(bindings), &child, &FlowInputs::new(), &products, &[]);
        let StepInputs::Bound(bound) = bind(vec![
            ("word", output("scan", "/words/1")),
            ("report", deliverable("report")),
        ]) else {
            panic!("the step binds");
        };
        assert_eq!(bound["word"].value, Value::Text("there".to_owned()));
        assert_eq!(
            bound["report"].value,
            Value::Text("/runs/r/artifacts/report.md".to_owned())
        );
        // A pointer that finds nothing, a step with no outputs, a label no deliverable has, and
        // a deliverable that doesn't resolve are each unavailable.
        for binding in [
            output("scan", "/words/2"),
            output("other", ""),
            deliverable("missing"),
        ] {
            assert_eq!(
                bind(vec![
                    ("word", output("scan", "/words/0")),
                    ("report", binding)
                ]),
                StepInputs::Unavailable
            );
        }
        assert_eq!(
            bind(vec![
                ("word", output("scan", "/words/0")),
                ("report", deliverable("listing"))
            ]),
            StepInputs::Unavailable
        );
    }

    #[test]
    fn a_step_binds_literals_and_flow_inputs_against_its_child() {
        let child = ChildParams::Version1(
            serde_json::from_value(serde_json::json!([
                {"name": "word", "type": "text", "max_length": 3},
                {"name": "count", "type": "integer", "default": 2},
            ]))
            .unwrap(),
        );
        let step = |bindings: Vec<(String, Binding)>| PlanStep {
            bindings,
            ..PlanStep::new("say", "c")
        };
        let mut flow = FlowInputs::new();
        flow.insert(
            "word".to_owned(),
            FlowInput {
                value: Some(JsonValue::from("hey")),
                sensitive: false,
            },
        );
        flow.insert(
            "lost".to_owned(),
            FlowInput {
                value: None,
                sensitive: true,
            },
        );
        let StepInputs::Bound(bound) = bind_step(
            &step(vec![("word".to_owned(), Binding::Input("word".to_owned()))]),
            &child,
            &flow,
            &Products::default(),
            &[],
        ) else {
            panic!("the step binds");
        };
        assert_eq!(bound["word"].value, Value::Text("hey".to_owned()));
        assert_eq!(bound["count"].value, Value::Integer(2));
        assert!(bound["count"].defaulted);
        assert_eq!(
            bind_step(
                &step(vec![("word".to_owned(), Binding::Input("lost".to_owned()))]),
                &child,
                &flow,
                &Products::default(),
                &[],
            ),
            StepInputs::Unavailable
        );
        assert_eq!(
            bind_step(
                &step(vec![(
                    "word".to_owned(),
                    Binding::Literal(JsonValue::from("long"))
                )]),
                &child,
                &flow,
                &Products::default(),
                &[],
            ),
            StepInputs::Invalid(BindError::Invalid {
                name: "word".to_owned(),
                constraint: "max_length".to_owned()
            })
        );
    }

    #[test]
    fn an_item_binds_its_value_and_a_collection_is_always_available() {
        let child = ChildParams::Version2(
            serde_json::from_value(serde_json::json!([
                {"name": "word", "type": "text"},
                {"name": "all", "type": "json", "schema": {"type": "array", "maxItems": 10, "items": {"type": "string", "maxLength": 10}}},
            ]))
            .unwrap(),
        );
        let outputs =
            |said: &str| Some(serde_json::from_value(serde_json::json!({"said": said})).unwrap());
        let products = Products {
            collected: [("each".to_owned(), vec![outputs("a"), None, outputs("c")])]
                .into_iter()
                .collect(),
            ..Products::default()
        };
        let step = PlanStep {
            bindings: vec![
                (
                    "word".to_owned(),
                    Binding::Each {
                        item: "name".to_owned(),
                        pointer: "/name".to_owned(),
                    },
                ),
                (
                    "all".to_owned(),
                    Binding::Collect {
                        step: "each".to_owned(),
                        pointer: "/said".to_owned(),
                    },
                ),
            ],
            ..PlanStep::new("use", "c")
        };
        let items = [("name".to_owned(), serde_json::json!({"name": "first"}))];
        let StepInputs::Bound(bound) =
            bind_step(&step, &child, &FlowInputs::new(), &products, &items)
        else {
            panic!("the item binds");
        };
        assert_eq!(bound["word"].value, Value::Text("first".to_owned()));
        // The item whose outputs aren't available is left out of the collection.
        assert_eq!(
            bound["all"].value,
            Value::Json(serde_json::json!(["a", "c"]))
        );
        assert_eq!(
            products.collect("missing", "/said"),
            serde_json::json!([]),
            "a collection that gathers nothing is still available"
        );
        // A step that isn't an item reads no item value, and an item of another name is not
        // the one it reads.
        for items in [
            vec![],
            vec![("other".to_owned(), serde_json::json!({"name": "x"}))],
        ] {
            assert_eq!(
                bind_step(&step, &child, &FlowInputs::new(), &products, &items),
                StepInputs::Unavailable
            );
        }
    }

    #[test]
    fn a_scopes_step_binds_a_readiness_value_and_a_lease() {
        let child = ChildParams::Version2(
            serde_json::from_value(serde_json::json!([
                {"name": "port", "type": "integer"},
                {"name": "slot", "type": "integer"},
            ]))
            .unwrap(),
        );
        let step = PlanStep {
            bindings: vec![
                (
                    "port".to_owned(),
                    Binding::Ready {
                        service: "server".to_owned(),
                        pointer: "/port".to_owned(),
                    },
                ),
                ("slot".to_owned(), Binding::Lease("slot".to_owned())),
            ],
            ..PlanStep::new("check", "c")
        };
        let products = Products {
            ready: [("server".to_owned(), serde_json::json!({"port": 5181}))]
                .into_iter()
                .collect(),
            leases: [("slot".to_owned(), 2)].into_iter().collect(),
            ..Products::default()
        };
        let StepInputs::Bound(bound) = bind_step(&step, &child, &FlowInputs::new(), &products, &[])
        else {
            panic!("the readiness value and the lease bind");
        };
        assert_eq!(bound["port"].value, Value::Integer(5181));
        assert_eq!(bound["slot"].value, Value::Integer(2));
        // A service that hasn't reported ready, or a pointer that finds nothing in its value,
        // gives nothing to bind.
        for ready in [serde_json::json!({}), serde_json::Value::Null] {
            let products = Products {
                ready: if ready.is_null() {
                    BTreeMap::new()
                } else {
                    [("server".to_owned(), ready)].into_iter().collect()
                },
                ..products.clone()
            };
            assert_eq!(
                bind_step(&step, &child, &FlowInputs::new(), &products, &[]),
                StepInputs::Unavailable
            );
        }
    }
}
