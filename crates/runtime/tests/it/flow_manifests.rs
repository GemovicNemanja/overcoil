//! The flow manifests of `spec/policy/fixtures/`, those of `spec/results/fixtures/`,
//! `spec/environment/fixtures/` and `spec/scheduling/fixtures/` that typed outputs, services and
//! flows add, and those of `spec/protocol/fixtures/` that flows add, against the schemas and
//! registries they name: every decision, grant, verdict,
//! invocation, result, case, report and forecast they hold validates against its schema, and
//! every code, reason, fact, gate, payload kind and run state they expect is one the registries
//! define, so a renamed member or code can't leave a manifest stale. Where a verdict follows from
//! what the format already implements, such as a value against a value schema, a file's string
//! form or an assertion over a document, the case is checked against it too, and where a rule is
//! small enough to state here, such as a detached hand-off's deduplication and caps or reading a
//! step run as its origin, against a model of it. What each case expects of a running flow is for
//! the tests of the code that implements it: `tests/it/flows.rs` drives the coordinator, and the
//! runtime reads a version 3 result only for a command that declares no outputs.
//!
//! Schemas are checked with the MCP adapter's validator, over one document that holds every
//! schema under `spec/` and points each reference inside it. That validator evaluates the
//! keywords `KEYWORDS` lists, so every definition a check reaches is first walked for any other
//! keyword, and one it would skip fails the check instead of passing unevaluated.

use overcoil_fixtures::{Manifest, check_cases, spec_json};
use schemas::{
    Bundle, Codes, DECISIONS, INVOCATION, OPERATIONS, RECORD, assign, check_appended, json_input,
    payload_kinds, world,
};
use serde_json::{Value, json};

/// The bundle of schemas, the registries and the world edits the checks below share.
#[cfg(test)]
mod schemas {
    use std::collections::BTreeSet;
    use std::fs;

    use overcoil_fixtures::{Manifest, spec_dir, spec_json};
    use overcoil_integrations::mcp::validate::{KEYWORDS, validate};
    use serde_json::{Map, Value, json};

    pub const RECORD: &str = "urn:overcoil:spec:policy:record:1";
    pub const DECISIONS: &str = "urn:overcoil:spec:policy:decisions:1";
    pub const INVOCATION: &str = "urn:overcoil:spec:policy:invocation:1";
    pub const OPERATIONS: &str = "urn:overcoil:spec:protocol:operations:1";

    /// Annotations the validator ignores that a schema may still carry.
    const ANNOTATIONS: &[&str] = &["$schema", "$id", "$comment", "examples"];

    fn escape(segment: &str) -> String {
        segment.replace('~', "~0").replace('/', "~1")
    }

    /// Every reference in `node`, which sits in the schema `id`, rewritten to point under
    /// `#/$defs/<id>` of the bundle.
    fn rewrite(node: &Value, id: &str) -> Value {
        match node {
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(key, value)| match (key.as_str(), value.as_str()) {
                        ("$ref", Some(reference)) => {
                            let (target, pointer) =
                                reference.split_once('#').unwrap_or((reference, ""));
                            let target = if target.is_empty() { id } else { target };
                            (
                                key.clone(),
                                json!(format!("#/$defs/{}{pointer}", escape(target))),
                            )
                        }
                        _ => (key.clone(), rewrite(value, id)),
                    })
                    .collect(),
            ),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| rewrite(item, id)).collect())
            }
            other => other.clone(),
        }
    }

    /// Every schema under `spec/`, each under `$defs` by its `$id`.
    pub struct Bundle {
        defs: Map<String, Value>,
    }

    impl Bundle {
        pub fn load() -> Self {
            let mut defs = Map::new();
            for area in fs::read_dir(spec_dir()).unwrap() {
                let area = area.unwrap().path();
                if !area.is_dir() {
                    continue;
                }
                for file in fs::read_dir(&area).unwrap() {
                    let path = file.unwrap().path();
                    if !path.to_string_lossy().ends_with(".schema.json") {
                        continue;
                    }
                    let schema: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    let id = schema["$id"].as_str().unwrap().to_owned();
                    let rewritten = rewrite(&schema, &id);
                    assert!(
                        defs.insert(id, rewritten).is_none(),
                        "{path:?}: a repeated $id"
                    );
                }
            }
            assert!(defs.contains_key(RECORD) && defs.contains_key(DECISIONS));
            Self { defs }
        }

        /// The same bundle with `keyword` removed from the definition at `pointer` in the schema
        /// `id`, for a check that states what the keyword would have checked another way.
        pub fn without(&self, id: &str, pointer: &str, keyword: &str) -> Self {
            let mut defs = self.defs.clone();
            if let Some(Value::Object(definition)) = defs
                .get_mut(id)
                .and_then(|schema| schema.pointer_mut(pointer))
            {
                definition.remove(keyword);
            }
            Self { defs }
        }

        /// The definition at `pointer` in the schema `id`, as a schema the validator can take.
        pub fn at(&self, id: &str, pointer: &str) -> Value {
            json!({"$ref": format!("#/$defs/{}{pointer}", escape(id))})
        }

        /// Whether `instance` validates against `schema`, whose references are already the
        /// bundle's, after checking that every keyword it reaches is one the validator evaluates.
        pub fn check(&self, schema: &Value, instance: &Value) -> Result<(), String> {
            let mut root = schema
                .as_object()
                .cloned()
                .ok_or("the schema is not an object")?;
            root.insert("$defs".to_owned(), Value::Object(self.defs.clone()));
            let root = Value::Object(root);
            let mut unevaluated = BTreeSet::new();
            walk(&root, schema, &mut BTreeSet::new(), &mut unevaluated);
            if !unevaluated.is_empty() {
                return Err(format!(
                    "the schema uses keywords never evaluated: {unevaluated:?}"
                ));
            }
            validate(&root, instance)
                .map_err(|failure| format!("{} at {:?}", failure.reason, failure.pointer))
        }
    }

    /// Collects every keyword `node` reaches, through its references, that the validator neither
    /// evaluates nor ignores as an annotation.
    fn walk(root: &Value, node: &Value, seen: &mut BTreeSet<String>, found: &mut BTreeSet<String>) {
        let Value::Object(schema) = node else {
            return;
        };
        for (key, value) in schema {
            if !KEYWORDS.contains(&key.as_str()) && !ANNOTATIONS.contains(&key.as_str()) {
                found.insert(key.clone());
            }
            match key.as_str() {
                "$ref" => {
                    let reference = value.as_str().unwrap_or_default().to_owned();
                    if seen.insert(reference.clone()) {
                        let target = reference
                            .strip_prefix('#')
                            .and_then(|pointer| root.pointer(pointer));
                        match target {
                            Some(target) => walk(root, target, seen, found),
                            None => {
                                found.insert(format!("$ref to nothing: {reference}"));
                            }
                        }
                    }
                }
                "properties" => {
                    for sub in value.as_object().into_iter().flat_map(Map::values) {
                        walk(root, sub, seen, found);
                    }
                }
                "allOf" | "anyOf" | "oneOf" => {
                    for sub in value.as_array().into_iter().flatten() {
                        walk(root, sub, seen, found);
                    }
                }
                "items"
                | "not"
                | "if"
                | "then"
                | "else"
                | "additionalProperties"
                | "propertyNames"
                | "contains" => walk(root, value, seen, found),
                _ => {}
            }
        }
    }

    /// Assigns `value` at a JSON Pointer, the edit form of the policy manifests' worlds: the member
    /// is replaced, or added when its parent is an object without it.
    pub fn assign(document: &mut Value, pointer: &str, value: Value) -> Result<(), String> {
        if let Some(target) = document.pointer_mut(pointer) {
            *target = value;
            return Ok(());
        }
        let (parent, last) = pointer.rsplit_once('/').ok_or("not a pointer")?;
        match document.pointer_mut(parent) {
            Some(Value::Object(members)) => {
                members.insert(last.replace("~1", "/").replace("~0", "~"), value);
                Ok(())
            }
            _ => Err(format!("{pointer} names no member to set")),
        }
    }

    /// The world a case's `json` input names, its base with its edits applied in order.
    pub fn world(manifest: &Manifest, input: &Value) -> Result<Value, String> {
        let named = &input["world"];
        let base = named["base"].as_str().ok_or("no base")?;
        let mut built = manifest.document["worlds"]
            .get(base)
            .cloned()
            .ok_or_else(|| format!("no world {base}"))?;
        for edit in named["edits"].as_array().ok_or("no edits")? {
            let pointer = edit["set"].as_str().ok_or("an edit without set")?;
            assign(&mut built, pointer, edit["value"].clone())?;
        }
        Ok(built)
    }

    pub fn json_input(case: &overcoil_fixtures::Case) -> Result<&Value, String> {
        case.input()
            .and_then(|input| input.get("json"))
            .ok_or_else(|| "no json input".to_owned())
    }

    /// Every error code the two registries define, with its `details` schema.
    pub struct Codes {
        entries: Vec<(String, Value)>,
    }

    impl Codes {
        pub fn load() -> Self {
            let mut entries = Vec::new();
            for registry in ["policy/errors.json", "protocol/errors.json"] {
                for entry in spec_json(registry).unwrap()["codes"].as_array().unwrap() {
                    let code = entry["code"].as_str().unwrap().to_owned();
                    entries.push((code, entry["details"].clone()));
                }
            }
            assert!(!entries.is_empty());
            Self { entries }
        }

        pub fn details(&self, code: &str) -> Option<&Value> {
            self.entries
                .iter()
                .find(|(name, _)| name == code)
                .map(|(_, details)| details)
        }

        /// A refusal's code and `details`: null, or a registered code whose details validate.
        pub fn check(&self, bundle: &Bundle, code: &Value, details: &Value) -> Result<(), String> {
            if code.is_null() {
                return details
                    .is_null()
                    .then_some(())
                    .ok_or_else(|| "details without a code".to_owned());
            }
            let name = code.as_str().ok_or("a code that isn't a string")?;
            let schema = self
                .details(name)
                .ok_or_else(|| format!("{name} isn't a registered code"))?;
            if details.is_null() {
                return Ok(());
            }
            bundle
                .check(&rewrite(schema, ""), details)
                .map_err(|failure| format!("{name} details: {failure}"))
        }

        /// The values a code's `details` member allows, such as `not_approved`'s reasons.
        pub fn allowed(&self, code: &str, member: &str) -> Vec<Value> {
            self.details(code)
                .and_then(|details| details.pointer(&format!("/properties/{member}/enum")))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        }
    }

    pub fn payload_kinds() -> Vec<Value> {
        spec_json("policy/records.json").unwrap()["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|kind| kind["kind"].clone())
            .collect()
    }

    pub fn check_appended(expected: &Value, kinds: &[Value]) -> Result<(), String> {
        for appended in expected["appended"].as_array().ok_or("no appended")? {
            if !kinds.contains(&appended["kind"]) {
                return Err(format!("{} isn't a payload kind", appended["kind"]));
            }
        }
        Ok(())
    }
}

/// `flow-admissions.json`: every decision is an `admission_decision`, but for the one case that
/// carries `widen`, a member the schema doesn't have, whose decision the schema refuses at that
/// member and nowhere else; and every refusal a registered code with valid details at a decision
/// member.
#[test]
fn flow_admission_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let codes = Codes::load();
    let kinds = payload_kinds();
    let decision = bundle.at(DECISIONS, "/$defs/admission_decision");
    let manifest = Manifest::load("policy", "flow-admissions").unwrap();
    let mut widening = 0;
    check_cases(&manifest, |case| {
        let world = world(&manifest, json_input(case)?)?;
        let mut decided = world["decision"].clone();
        if let Some(members) = decided.as_object_mut()
            && members.remove("widen").is_some()
        {
            widening += 1;
            if bundle.check(&decision, &world["decision"]).is_ok() {
                return Err("the schema takes a decision that widens a child".to_owned());
            }
        }
        bundle.check(&decision, &decided)?;
        let expected = case.expected().ok_or("no expected")?;
        if expected["accepted"].as_bool() != Some(expected["code"].is_null()) {
            return Err("a case is accepted exactly when it has no code".to_owned());
        }
        codes.check(&bundle, &expected["code"], &expected["details"])?;
        if let Some(field) = expected["field"].as_str()
            && !field.starts_with("/params/decision")
        {
            return Err(format!("{field} isn't a decision member"));
        }
        check_appended(expected, &kinds)
    })
    .unwrap();
    assert_eq!(widening, 1, "one case carries widen");
}

/// `step-grants.json`: every grant is a `step_grant` and every child's policy in force a
/// `run_policy`, each given the identifying members the case leaves out, and every expected
/// policy, target and rule one the schemas define.
#[test]
fn step_grant_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let codes = Codes::load();
    let rules = codes.allowed("step_grant_exceeds_child", "reason");
    assert!(!rules.is_empty());
    let manifest = Manifest::load("policy", "step-grants").unwrap();
    let command_id = "00000000-0000-4000-8000-0000000000a1";
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let mut grant = input["grant"].clone();
        assign(&mut grant, "/step", json!("list"))?;
        assign(&mut grant, "/command_id", json!(command_id))?;
        bundle.check(&bundle.at(RECORD, "/$defs/step_grant"), &grant)?;
        let mut child = input["child"].clone();
        assign(&mut child, "/kind", json!("run_policy"))?;
        assign(&mut child, "/command_id", json!(command_id))?;
        assign(&mut child, "/generation", json!(1))?;
        bundle.check(&bundle.at(RECORD, "/$defs/run_policy"), &child)?;
        let expected = case.expected().ok_or("no expected")?;
        bundle.check(&bundle.at(RECORD, "/$defs/policy"), &expected["policy"])?;
        bundle.check(&bundle.at(RECORD, "/$defs/target"), &expected["target"])?;
        if !expected["reason"].is_null() && !rules.contains(&expected["reason"]) {
            return Err(format!(
                "{} isn't a rule a grant can fail",
                expected["reason"]
            ));
        }
        Ok(())
    })
    .unwrap();
}

/// `unattended.json`: every verdict is an `unattended_verdict` and every effective risk a
/// `risk`.
#[test]
fn unattended_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let verdict = bundle.at(RECORD, "/$defs/unattended_verdict");
    let risk = bundle.at("urn:overcoil:spec:format:frontmatter:1", "/properties/risk");
    let manifest = Manifest::load("policy", "unattended").unwrap();
    check_cases(&manifest, |case| {
        world(&manifest, json_input(case)?)?;
        let expected = case.expected().ok_or("no expected")?;
        bundle.check(
            &verdict,
            &json!({"eligible": expected["eligible"], "reasons": expected["reasons"]}),
        )?;
        bundle.check(&risk, &expected["effective_risk"])
    })
    .unwrap();
}

/// `reacknowledgments.json`: every flow's verdicts are `unattended_verdict`s, and every refusal
/// a registered code whose details, the reason and the fact included, validate.
#[test]
fn reacknowledgment_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let codes = Codes::load();
    let kinds = payload_kinds();
    let verdict = bundle.at(RECORD, "/$defs/unattended_verdict");
    let manifest = Manifest::load("policy", "reacknowledgments").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, json_input(case)?)?;
        for flow in world["flows"].as_object().ok_or("no flows")?.values() {
            bundle.check(&verdict, &flow["verdict"])?;
            bundle.check(&verdict, &flow["verdict_with_the_new_child"])?;
        }
        let expected = case.expected().ok_or("no expected")?;
        if expected["accepted"].as_bool() != Some(expected["code"].is_null()) {
            return Err("a case is accepted exactly when it has no code".to_owned());
        }
        codes.check(&bundle, &expected["code"], &expected["details"])?;
        check_appended(expected, &kinds)
    })
    .unwrap();
}

/// `forecasts.json`: every forecast's parameters and result validate against
/// `admission.forecast`'s schemas, every refusal names a parameter and every refusal and
/// re-acknowledgment is a registered code with valid details, the lists of re-acknowledgments
/// carry the flows the world lists up the chain, each in its order, and each step's grant agrees
/// with its scope as `spec/policy/decisions.md` (`admission.forecast`) states. The one case whose
/// parameters carry `step_choices`, a member the schema doesn't have, is refused by the schema at
/// that member and nowhere else.
#[test]
fn forecast_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let codes = Codes::load();
    let params = bundle.at(DECISIONS, "/$defs/operations/admission.forecast/params");
    let result_schema = bundle.at(DECISIONS, "/$defs/operations/admission.forecast/result");
    let manifest = Manifest::load("policy", "forecasts").unwrap();
    let mut choosing = 0;
    check_cases(&manifest, |case| {
        let world = world(&manifest, json_input(case)?)?;
        let forecast = &world["forecast"];
        let mut asked = forecast.clone();
        if let Some(members) = asked.as_object_mut()
            && members.remove("step_choices").is_some()
        {
            choosing += 1;
            if bundle.check(&params, forecast).is_ok() {
                return Err("the schema takes step choices".to_owned());
            }
        }
        bundle.check(&params, &asked)?;
        let expected = case.expected().ok_or("no expected")?;
        codes.check(&bundle, &expected["code"], &expected["details"])?;
        let result = &expected["result"];
        if expected["code"].is_null() == result.is_null() {
            return Err("a case has a result exactly when it has no code".to_owned());
        }
        if result.is_null() {
            let field = expected["field"]
                .as_str()
                .ok_or("a refusal without a field")?;
            return (field.starts_with("/params/") && !field.starts_with("/params/decision"))
                .then_some(())
                .ok_or_else(|| format!("{field} isn't a forecast parameter"));
        }
        bundle.check(&result_schema, result)?;
        if result["command_id"] != forecast["command_id"] {
            return Err("the result names another command".to_owned());
        }
        let mut lists: Vec<(&Value, &[Value])> = Vec::new();
        let own = result["reacknowledgments"]
            .as_array()
            .ok_or("no reacknowledgments")?;
        lists.push((&forecast["command_id"], own));
        for entry in lists.iter().flat_map(|(_, entries)| entries.iter()) {
            codes.check(&bundle, &entry["code"], &entry["details"])?;
        }
        reacknowledgments_follow_the_chain(&world, &forecast["command_id"], &lists)?;
        if result["flow"].is_null() {
            return Ok(());
        }
        forecast_steps_hold_their_derived_grants(&result["flow"])
    })
    .unwrap();
    assert_eq!(choosing, 1, "one case carries step choices");
}

/// A forecast's lists of re-acknowledgments, `lists`, each with the command it re-acknowledges
/// flows for: the decision's own alone, since no decision widens a child, which the rule below
/// reads as a list of one. Together they hold the
/// flows the world lists with an approval in force that pin one of those commands, and up the
/// chain the flows that pin a listed flow that could be re-acknowledged, each once across the
/// lists: in the last list that holds a command it pins, the list's own or a flow listed there
/// that could be re-acknowledged, and after every listed flow it pins that could be, which
/// `pins_flows` names with the other flows listed before it that it pins. A widening's list never
/// holds the flow being approved, `approved`, or a flow above it.
fn reacknowledgments_follow_the_chain(
    world: &Value,
    approved: &Value,
    lists: &[(&Value, &[Value])],
) -> Result<(), String> {
    let dependents = world["dependents"].as_object().ok_or("no dependents")?;
    let flows = || dependents.values().filter_map(Value::as_array).flatten();
    let name = |id: &Value| {
        let child = world["children"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(_, child)| child["command_id"] == *id)
            .map(|(name, _)| name.as_str());
        let flow = flows()
            .find(|flow| flow["command_id"] == *id)
            .and_then(|flow| flow["name"].as_str());
        child.or(flow)
    };
    let pinning = |id: &Value| -> Vec<&Value> {
        name(id)
            .and_then(|name| dependents.get(name))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect()
    };
    let pins = |flow: &Value, id: &Value| {
        pinning(id)
            .iter()
            .any(|pinner| pinner["command_id"] == *flow)
    };
    let mut above: Vec<&Value> = vec![approved];
    let mut next = 0;
    while let Some(id) = above.get(next).copied() {
        for flow in pinning(id) {
            if !above.contains(&&flow["command_id"]) {
                above.push(&flow["command_id"]);
            }
        }
        next += 1;
    }
    let own = lists.len() - 1;
    let carried = |entry: &Value| entry["code"].is_null();
    let holds = |list: usize, flow: &Value| {
        let (command_id, entries) = lists[list];
        pins(flow, command_id)
            || entries
                .iter()
                .any(|entry| carried(entry) && pins(flow, &entry["command_id"]))
    };
    let all: Vec<(usize, &Value)> = lists
        .iter()
        .enumerate()
        .flat_map(|(list, (_, entries))| entries.iter().map(move |entry| (list, entry)))
        .collect();
    for (index, (list, entry)) in all.iter().enumerate() {
        let id = &entry["command_id"];
        if all.iter().position(|(_, e)| e["command_id"] == *id) != Some(index) {
            return Err(format!("{id} is listed twice"));
        }
        if !flows().any(|flow| flow["command_id"] == *id && flow["approval_in_force"] == true) {
            return Err(format!("{id} has no approval in force"));
        }
        if *list != own && above.contains(&id) {
            return Err(format!(
                "a widening lists {id}, the flow being approved or one above it"
            ));
        }
        let named = entry["pins_flows"].as_array().ok_or("no pins_flows")?;
        let pinned: Vec<&Value> = all[..index]
            .iter()
            .map(|(_, before)| &before["command_id"])
            .filter(|before| pins(id, before))
            .collect();
        if named.iter().collect::<Vec<_>>() != pinned {
            return Err(format!(
                "{id}'s pins_flows aren't the flows listed before it that it pins"
            ));
        }
        if all[index..]
            .iter()
            .any(|(_, after)| carried(after) && pins(id, &after["command_id"]))
        {
            return Err(format!("{id} is listed before a flow it pins"));
        }
        if (list + 1..lists.len()).any(|later| holds(later, id)) {
            return Err(format!(
                "{id} isn't in the last list that holds what it pins"
            ));
        }
        if !holds(*list, id) {
            return Err(format!(
                "{id} pins neither its list's command nor a flow listed there that can be carried"
            ));
        }
    }
    for flow in flows() {
        let id = &flow["command_id"];
        let owed = flow["approval_in_force"] == true
            && (0..lists.len())
                .any(|list| (list == own || !above.contains(&id)) && holds(list, id));
        if owed && !all.iter().any(|(_, entry)| entry["command_id"] == *id) {
            return Err(format!("{id} is missing from the lists"));
        }
    }
    Ok(())
}

/// Each step of a flow's forecast: a grant names its step and child and, for `allow_scoped`,
/// carries the step's scope and no target, and otherwise no scope; `exceeds` is a reason only
/// beside a grant.
fn forecast_steps_hold_their_derived_grants(flow: &Value) -> Result<(), String> {
    for step in flow["steps"].as_array().ok_or("no steps")? {
        let grant = &step["grant"];
        if grant.is_null() {
            if !step["exceeds"].is_null() {
                return Err(format!("{}: exceeds without a grant", step["step"]));
            }
            continue;
        }
        if grant["step"] != step["step"] || grant["command_id"] != step["command_id"] {
            return Err(format!("{}: the grant names another step", step["step"]));
        }
        let scoped = grant["policy"] == "allow_scoped";
        if (scoped && (grant["scope"] != step["scope"] || !grant["target"].is_null()))
            || (!scoped && !grant["scope"].is_null())
        {
            return Err(format!(
                "{}: the grant's scope isn't the step's",
                step["step"]
            ));
        }
    }
    Ok(())
}

/// `flow-gates.json`: every gate or boundary check a case names is in `gates.json`, with an
/// outcome and code that gate or check can give, every `not_approved` reason is the
/// registry's, and every choice a decision that withdrew the requester made is the schema's
/// `running_flows` or absent.
#[test]
fn flow_gate_cases_name_what_the_registry_defines() {
    let gates = spec_json("policy/gates.json").unwrap();
    let codes = Codes::load();
    let reasons = codes.allowed("not_approved", "reason");
    assert!(!reasons.is_empty());
    let bundle = Bundle::load();
    let running_flows = bundle.at(DECISIONS, "/$defs/running_flows");
    let manifest = Manifest::load("policy", "flow-gates").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, json_input(case)?)?;
        for withdrawals in [
            &world["requester_withdrawn_before_this_boundary"],
            &world["requester_withdrawn_since_the_flows_boundary"],
        ] {
            for withdrawal in withdrawals.as_array().into_iter().flatten() {
                let choice = &withdrawal["running_flows"];
                if !choice.is_null() {
                    bundle.check(&running_flows, choice)?;
                }
            }
        }
        let expected = case.expected().ok_or("no expected")?;
        let outcome = expected["outcome"].as_str().ok_or("no outcome")?;
        let code = &expected["code"];
        if !code.is_null() && codes.details(code.as_str().unwrap_or_default()).is_none() {
            return Err(format!("{code} isn't a registered code"));
        }
        let Some(name) = expected["gate"].as_str() else {
            return (outcome == "dispatch" && code.is_null())
                .then_some(())
                .ok_or_else(|| "only a dispatch names no gate".to_owned());
        };
        let gate = gates["gates"]
            .as_array()
            .and_then(|all| all.iter().find(|gate| gate["gate"] == name));
        let check = gates["boundary_checks"]
            .as_array()
            .and_then(|all| all.iter().find(|check| check["check"] == name));
        match (gate, check) {
            (Some(gate), None) => {
                if gate["boundary_failure"] != outcome {
                    return Err(format!("{name} gives {}", gate["boundary_failure"]));
                }
                let listed = gate["codes"].as_array().ok_or("no codes")?;
                if !code.is_null() && !listed.contains(code) {
                    return Err(format!("{name} can't give {code}"));
                }
            }
            (None, Some(check)) => {
                let fits = match outcome {
                    "queue" => code.is_null(),
                    "reject" => *code == check["code"],
                    _ => false,
                };
                if !fits {
                    return Err(format!("{name} can't {outcome} with {code}"));
                }
            }
            _ => return Err(format!("{name} isn't one gate or one boundary check")),
        }
        if !expected["reason"].is_null()
            && (*code != "not_approved" || !reasons.contains(&expected["reason"]))
        {
            return Err(format!(
                "{} isn't a not_approved reason",
                expected["reason"]
            ));
        }
        Ok(())
    })
    .unwrap();
}

/// `person-steps.json`: every refusal is a registered code.
#[test]
fn person_step_cases_name_registered_codes() {
    let codes = Codes::load();
    let manifest = Manifest::load("policy", "person-steps").unwrap();
    check_cases(&manifest, |case| {
        let refusal = &case.expected().ok_or("no expected")?["refusal"];
        if refusal.is_null()
            || codes
                .details(refusal.as_str().unwrap_or_default())
                .is_some()
        {
            Ok(())
        } else {
            Err(format!("{refusal} isn't a registered code"))
        }
    })
    .unwrap();
}

/// Every run state a step list of `flow-recovery.json` names, a sub-flow's included.
fn step_run_states(steps: &Value, states: &mut Vec<Value>) {
    for step in steps.as_array().into_iter().flatten() {
        states.push(step["run_state"].clone());
        step_run_states(&step["sub_flow"]["steps"], states);
    }
}

/// `flow-recovery.json`: every state a flow's run or a step run is found in or left in is a run
/// state of the protocol, or null for a step with no run.
#[test]
fn flow_recovery_cases_name_run_states() {
    let bundle = Bundle::load();
    let run_state = bundle.at(OPERATIONS, "/$defs/run_state");
    let manifest = Manifest::load("policy", "flow-recovery").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let expected = case.expected().ok_or("no expected")?;
        bundle.check(&run_state, &input["flow_state"])?;
        bundle.check(&run_state, &expected["flow_state"])?;
        let mut states = Vec::new();
        step_run_states(&input["steps"], &mut states);
        step_run_states(&expected["steps"], &mut states);
        for state in states.iter().filter(|state| !state.is_null()) {
            bundle.check(&run_state, state)?;
        }
        Ok(())
    })
    .unwrap();
}

/// A flow's prepared invocation, which no manifest holds: the flow's identity, inputs and pins,
/// with no working directory, environment, executable or profiles (`spec/policy/dispatch.md`).
#[test]
fn a_flows_prepared_invocation_has_the_schema_shape() {
    let bundle = Bundle::load();
    let schema = bundle.at(INVOCATION, "/$defs/prepared_invocation");
    let flow = json!({
        "basis": {"admission": 4, "policy": null, "profiles": [], "root": 1, "children": [2, 3]},
        "canonicalization": 1,
        "command": {
            "executable_digest": "f".repeat(64),
            "full_file_revision": "7".repeat(64),
            "id": "00000000-0000-4000-8000-0000000000f1",
            "path": "morning.md",
            "root": "Commands",
            "schema_digest": "e".repeat(64),
        },
        "generation": 1,
        "inputs": {"root": "/tmp/fixture-caches"},
        "policy": "allow_scoped",
        "runner": "flow",
        "children": [
            {
                "command_id": "00000000-0000-4000-8000-0000000000a1",
                "executable_digest": "a".repeat(64),
                "generation": 3,
            },
            {
                "command_id": "00000000-0000-4000-8000-0000000000c1",
                "executable_digest": "c".repeat(64),
                "generation": 1,
            },
        ],
        "timeout_seconds": 7200,
    });
    bundle.check(&schema, &flow).unwrap();
    let mut with_cwd = flow.clone();
    assign(&mut with_cwd, "/cwd", json!("/tmp")).unwrap();
    assert!(bundle.check(&schema, &with_cwd).is_err());
    let mut without_pins = flow;
    without_pins.as_object_mut().unwrap().remove("children");
    assert!(bundle.check(&schema, &without_pins).is_err());
}

/// The command files the results manifests store, and what a check reads of a flow and its
/// children through the format's own parser.
#[cfg(test)]
mod commands {
    use std::collections::{BTreeMap, BTreeSet};

    use overcoil_fixtures::Manifest;
    use overcoil_format::v2::{self, Kind, Person, Run, StepBody, ValueSchema};
    use overcoil_format::{Document, parse_document};
    use serde_json::Value;

    /// A version 2 command file a manifest gives in an input form, parsed with no error.
    pub fn parse(manifest: &Manifest, input: &Value) -> Result<v2::Command, String> {
        let bytes = manifest.input_bytes(input).map_err(|e| e.to_string())?;
        let parsed = parse_document(&bytes);
        if !parsed.is_valid() {
            return Err(format!("{input} has errors: {:?}", parsed.diagnostics));
        }
        match parsed.document {
            Some(Document::V2(command)) => Ok(*command),
            _ => Err(format!("{input} isn't a version 2 command")),
        }
    }

    /// Every command of the manifest's `catalogue`, by name.
    pub fn catalogue(manifest: &Manifest) -> Result<BTreeMap<String, v2::Command>, String> {
        let files = manifest.document["catalogue"]
            .as_array()
            .ok_or("no catalogue")?;
        let mut by_name = BTreeMap::new();
        for file in files {
            let command = parse(manifest, file)?;
            by_name.insert(command.frontmatter.name.clone(), command);
        }
        Ok(by_name)
    }

    /// The command a catalogue holds under `id`.
    pub fn by_id<'a>(
        catalogue: &'a BTreeMap<String, v2::Command>,
        id: &str,
    ) -> Result<&'a v2::Command, String> {
        catalogue
            .values()
            .find(|command| command.frontmatter.id == id)
            .ok_or_else(|| format!("the catalogue holds no {id}"))
    }

    /// How one step or service of a flow reads to a stub.
    pub struct Callable {
        /// The child's ID.
        pub child: String,
        pub person: Option<Person>,
        pub detached: bool,
    }

    /// The flow's call steps and services by name, and every name a flow result settles.
    pub fn flow_steps(
        command: &v2::Command,
    ) -> Result<(BTreeMap<String, Callable>, BTreeSet<String>), String> {
        let Run::Flow(block) = &command.run else {
            return Err(format!("{} isn't a flow", command.frontmatter.name));
        };
        let mut callables = BTreeMap::new();
        let mut names = BTreeSet::new();
        for step in &block.graph.steps {
            names.insert(step.id.name.clone());
            let inner = match &step.body {
                StepBody::Scope(scope) => {
                    for service in &scope.services {
                        names.insert(service.id.name.clone());
                        callables.insert(
                            service.id.name.clone(),
                            Callable {
                                child: service.command.id.clone(),
                                person: None,
                                detached: false,
                            },
                        );
                    }
                    scope.steps.iter().collect()
                }
                _ => vec![step],
            };
            for inner_step in inner {
                names.insert(inner_step.id.name.clone());
                let child = match &inner_step.body {
                    StepBody::Command(child) | StepBody::Flow(child) => child.id.clone(),
                    StepBody::Scope(_) => return Err("a scope inside a scope".to_owned()),
                };
                callables.insert(
                    inner_step.id.name.clone(),
                    Callable {
                        child,
                        person: inner_step.person,
                        detached: inner_step.detach.is_some(),
                    },
                );
            }
        }
        Ok((callables, names))
    }

    /// Whether a stub can name the step: a call step or service whose run the flow can request.
    pub fn takes_a_stub(callable: &Callable) -> bool {
        callable.person != Some(Person::Offer) && !callable.detached
    }

    /// The declared value schema of a json parameter, by name.
    pub fn json_schema<'a>(command: &'a v2::Command, name: &str) -> Option<&'a ValueSchema> {
        command
            .frontmatter
            .params
            .iter()
            .flatten()
            .find_map(|parameter| match parameter {
                v2::Parameter::Json {
                    name: n, schema, ..
                } if n == name => Some(schema),
                _ => None,
            })
    }

    /// The names of every parameter the command declares.
    pub fn parameter_names(command: &v2::Command) -> BTreeSet<String> {
        command
            .frontmatter
            .params
            .iter()
            .flatten()
            .map(|parameter| parameter.name().to_owned())
            .collect()
    }

    pub fn is_flow(command: &v2::Command) -> bool {
        command.kind == Kind::Flow
    }

    /// Every stub a step stub holds: itself, or each of its items.
    pub fn stubs(step_stub: &Value) -> Vec<&Value> {
        match step_stub.get("items").and_then(Value::as_array) {
            Some(items) => items.iter().collect(),
            None => vec![step_stub],
        }
    }
}

const RESULTS_DIAGNOSTIC: &str = "urn:overcoil:spec:results:diagnostic:2";
const FLOW_RESULT: &str = "urn:overcoil:spec:results:flow-result:1";
const EXAMPLE_1: &str = "urn:overcoil:spec:results:example:1";
const VERIFICATION: &str = "urn:overcoil:spec:results:verification:1";
const SCHEDULE: &str = "urn:overcoil:spec:scheduling:schedule:1";

/// The bundle a case file is checked with. The validator doesn't evaluate
/// `unevaluatedProperties`, which the assertion definition uses to refuse members no check takes,
/// so it is left out here and every assertion is read through the engine's `Assertion`, which
/// denies unknown members.
fn case_bundle(bundle: &Bundle) -> Bundle {
    bundle.without(EXAMPLE_1, "/$defs/assertion", "unevaluatedProperties")
}

/// A saved example case as its version's schema shapes it, its assertions read as the engine
/// reads them.
fn check_case(bundle: &Bundle, case: &Value) -> Result<(), String> {
    let version = case["overcoil_example"].as_u64().ok_or("no version")?;
    bundle.check(
        &bundle.at(&format!("urn:overcoil:spec:results:example:{version}"), ""),
        case,
    )?;
    for assertion in case["expect"].as_array().into_iter().flatten() {
        serde_json::from_value::<overcoil_engine::example::Assertion>(assertion.clone())
            .map_err(|e| format!("{assertion}: {e}"))?;
    }
    Ok(())
}

fn check_diagnostics(bundle: &Bundle, diagnostics: &Value) -> Result<(), String> {
    let shape = bundle.at(RESULTS_DIAGNOSTIC, "");
    for diagnostic in diagnostics.as_array().ok_or("no diagnostics")? {
        bundle.check(&shape, diagnostic)?;
    }
    Ok(())
}

/// The codes `diagnostics` lists, in order.
fn codes_of(diagnostics: &Value) -> Vec<&str> {
    diagnostics
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|diagnostic| diagnostic["code"].as_str())
        .collect()
}

/// `outputs.json`: every normalized result has its version's shape and every diagnostic a
/// registered code; accepted outputs are valid against the command's declaration and refused
/// ones are not, and a redacted string held a known value.
#[test]
fn outputs_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let manifest = Manifest::load("results", "outputs").unwrap();
    let mut declared = std::collections::BTreeMap::new();
    for (name, file) in manifest.document["commands"].as_object().unwrap() {
        let command = commands::parse(&manifest, file).unwrap();
        assert_eq!(&command.frontmatter.name, name);
        declared.insert(name.clone(), command.frontmatter.outputs.clone());
    }
    check_cases(&manifest, |case| {
        let schema = declared
            .get(
                case.member("command")
                    .and_then(Value::as_str)
                    .ok_or("no command")?,
            )
            .ok_or("an unknown command")?;
        let expected = case.expected().ok_or("no expected")?;
        let outcome =
            json!({"status": expected["task_status"], "result_file": expected["result_file"]});
        bundle.check(&bundle.at(OPERATIONS, "/$defs/task_outcome"), &outcome)?;
        check_diagnostics(&bundle, &expected["diagnostics"])?;
        let result = &expected["result"];
        if !result.is_null() {
            let version = result["overcoil_result"].as_u64().ok_or("no version")?;
            bundle.check(
                &bundle.at(
                    &format!("urn:overcoil:spec:results:result:{version}"),
                    "/$defs/normalized",
                ),
                result,
            )?;
            let outputs = result.get("outputs").unwrap_or(&Value::Null);
            if !outputs.is_null() && !schema.as_ref().is_some_and(|s| s.accepts(outputs)) {
                return Err("accepted outputs its declaration rejects".to_owned());
            }
        }
        let written: Value = match case.input().and_then(|input| input.get("text")) {
            Some(Value::String(text)) => serde_json::from_str(text).map_err(|e| e.to_string())?,
            _ => Value::Null,
        };
        let known: Vec<&str> = case
            .member("known")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for diagnostic in expected["diagnostics"].as_array().into_iter().flatten() {
            let field = diagnostic["field"].as_str().unwrap_or_default();
            match diagnostic["code"].as_str() {
                Some("outputs_invalid") => {
                    let outputs = &written["outputs"];
                    if schema.as_ref().is_none_or(|s| s.accepts(outputs)) {
                        return Err("refused outputs its declaration accepts".to_owned());
                    }
                }
                Some("outputs_redacted") => {
                    let found = written
                        .pointer(field)
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !known.iter().any(|value| found.contains(value)) {
                        return Err(format!("{field} holds no known value"));
                    }
                }
                Some("outputs_undeclared") if schema.is_some() => {
                    return Err("outputs_undeclared for a command that declares outputs".to_owned());
                }
                _ => {}
            }
        }
        Ok(())
    })
    .unwrap();
}

/// `bindings-2.json`: every binding is a version 2 binding or a `json` parameter's, and every
/// input file holds the value's string form as the format computes it.
#[test]
fn version_2_binding_cases_hold_the_string_form() {
    let manifest = Manifest::load("results", "bindings-2").unwrap();
    let version_2 = [
        "OC_INPUT_DIR",
        "OC_FLOW_DIR",
        "OC_READY",
        "OC_PARENT_RUN_ID",
    ];
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let expected = case.expected().ok_or("no expected")?;
        let bindings = expected["bindings"].as_object().ok_or("no bindings")?;
        let params = input["json_params"].as_object().ok_or("no json_params")?;
        for name in version_2 {
            if !bindings.contains_key(name) {
                return Err(format!("{name} isn't stated"));
            }
        }
        for (name, value) in bindings {
            let own = params
                .keys()
                .any(|param| *name == format!("OC_{}", param.to_ascii_uppercase()));
            if !version_2.contains(&name.as_str()) && !own {
                return Err(format!("{name} isn't a binding this case can have"));
            }
            if !value.is_null() && !value.as_str().is_some_and(|v| v.starts_with('<')) {
                return Err(format!("{name} is {value}"));
            }
        }
        let files = expected["files"].as_object().ok_or("no files")?;
        if files.len() != params.len() {
            return Err("one file per json parameter".to_owned());
        }
        for (param, value) in params {
            let text = files
                .get(&format!("inputs/{param}.json"))
                .and_then(Value::as_str)
                .ok_or_else(|| format!("no file for {param}"))?;
            let form = overcoil_format::json_string_form(value).ok_or("no string form")?;
            if text.as_bytes() != form.as_slice() {
                return Err(format!("{param}'s file isn't its string form"));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// `readiness.json`: every readiness value is valid against the service's `ready`, every
/// diagnostic is registered, and a value refused as invalid is one `ready` rejects.
#[test]
fn readiness_cases_read_against_the_service() {
    let bundle = Bundle::load();
    let manifest = Manifest::load("results", "readiness").unwrap();
    let service = commands::parse(&manifest, &manifest.document["service"]).unwrap();
    let ready = service.frontmatter.ready.clone().unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let checks = input["checks"].as_array().ok_or("no checks")?;
        let expected = case.expected().ok_or("no expected")?;
        check_diagnostics(&bundle, &expected["diagnostics"])?;
        match expected["at_check"].as_u64() {
            Some(at) => {
                let read: Value = checks
                    .get(usize::try_from(at).map_err(|e| e.to_string())?)
                    .and_then(Value::as_str)
                    .and_then(|text| serde_json::from_str(text).ok())
                    .ok_or("the check that made it ready holds no value")?;
                if read != expected["ready"] || !ready.accepts(&read) {
                    return Err(
                        "the readiness value isn't the valid value that check read".to_owned()
                    );
                }
            }
            None if !expected["ready"].is_null() => return Err("a value with no check".to_owned()),
            None => {
                let last = checks.last().and_then(Value::as_str);
                let parsed = last.and_then(|text| serde_json::from_str::<Value>(text).ok());
                let codes = codes_of(&expected["diagnostics"]);
                match (codes.as_slice(), &parsed) {
                    ([], _) if last.is_none() => {}
                    (["ready_invalid"], Some(value)) if ready.accepts(value) => {
                        return Err("ready_invalid for a value ready accepts".to_owned());
                    }
                    (["ready_invalid" | "ready_redacted"], _) => {}
                    _ => return Err(format!("{codes:?} after {last:?}")),
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

/// `flow-outcomes.json`: every state is a flow result's, and every stop a kind the manifest
/// defines.
#[test]
fn flow_outcome_cases_name_flow_states() {
    let bundle = Bundle::load();
    let state = bundle.at(FLOW_RESULT, "/properties/state");
    let manifest = Manifest::load("results", "flow-outcomes").unwrap();
    let stops = [
        "cancellation",
        "withdrawn_requester",
        "deadline",
        "unknown_outcome",
    ];
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        for stop in input["stops"].as_array().ok_or("no stops")? {
            if !stops.contains(&stop.as_str().unwrap_or_default()) {
                return Err(format!("{stop} isn't a stop"));
            }
        }
        for step in input["steps"].as_array().ok_or("no steps")? {
            bundle.check(
                &bundle.at("urn:overcoil:spec:format:flow:2", "/$defs/step_id"),
                &step["step"],
            )?;
            bundle.check(
                &bundle.at(
                    "urn:overcoil:spec:format:flow:2",
                    "/$defs/step_members/properties/on_failure",
                ),
                &step["on_failure"],
            )?;
        }
        let expected = case.expected().ok_or("no expected")?;
        bundle.check(&state, &expected["state"])?;
        expected["continued_past_failure"]
            .as_bool()
            .map(drop)
            .ok_or_else(|| "no flag".to_owned())
    })
    .unwrap();
}

/// `leases.json`: every integer taken lies in its range and is held by no other item.
#[test]
fn lease_cases_take_free_integers_in_range() {
    let manifest = Manifest::load("results", "leases").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let leases = input["leases"].as_object().ok_or("no leases")?;
        let taken = &case.expected().ok_or("no expected")?["taken"];
        let Some(taken) = taken.as_object() else {
            return Ok(());
        };
        if taken.len() != leases.len() {
            return Err("every name or none".to_owned());
        }
        for (name, range) in leases {
            let (low, high) = (range[0].as_u64(), range[1].as_u64());
            let value = taken.get(name).and_then(Value::as_u64);
            let held = input["held"][name]
                .as_array()
                .is_some_and(|held| held.iter().any(|h| h.as_u64() == value));
            match (low, high, value) {
                (Some(low), Some(high), Some(value)) if (low..=high).contains(&value) && !held => {}
                _ => return Err(format!("{name} took {value:?}")),
            }
        }
        Ok(())
    })
    .unwrap();
}

/// `keep.json`: every artifact kept is one a run admitted, or one a sub-flow kept.
#[test]
fn keep_cases_keep_admitted_artifacts() {
    let manifest = Manifest::load("results", "keep").unwrap();
    let kinds = [
        "step",
        "earlier_attempt",
        "sub_flow",
        "detached",
        "taken_offer",
    ];
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let mut admitted = Vec::new();
        for run in input["runs"].as_array().ok_or("no runs")? {
            if !kinds.contains(&run["kind"].as_str().unwrap_or_default()) {
                return Err(format!("{} isn't a kind of run", run["kind"]));
            }
            for path in run["artifacts"].as_array().into_iter().flatten() {
                admitted.push(json!({"run": run["run"], "path": path}));
            }
            for deliverable in run["deliverables"].as_array().into_iter().flatten() {
                if !run["artifacts"]
                    .as_array()
                    .is_some_and(|a| a.contains(deliverable))
                {
                    return Err(format!("{deliverable} isn't an artifact of its run"));
                }
            }
            admitted.extend(
                run["kept_by_sub_flow"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        for kept in case.expected().ok_or("no expected")?["kept"]
            .as_array()
            .ok_or("no kept")?
        {
            if !admitted.contains(kept) {
                return Err(format!("{kept} was never admitted"));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The stubs of a valid flow case, each checked against what its step's child declares.
fn check_stubs(
    catalogue: &std::collections::BTreeMap<String, overcoil_format::v2::Command>,
    flow: &overcoil_format::v2::Command,
    steps: &Value,
) -> Result<(), String> {
    let (callables, _) = commands::flow_steps(flow)?;
    for (name, step_stub) in steps.as_object().ok_or("no steps")? {
        let callable = callables
            .get(name)
            .filter(|callable| commands::takes_a_stub(callable))
            .ok_or_else(|| format!("{name} takes no stub"))?;
        let child = commands::by_id(catalogue, &callable.child)?;
        for stub in commands::stubs(step_stub) {
            let outputs = stub.get("outputs").unwrap_or(&Value::Null);
            let fits = match &child.frontmatter.outputs {
                Some(schema) => outputs.is_null() || schema.accepts(outputs),
                None => outputs.is_null(),
            };
            let ready = stub.get("ready").unwrap_or(&Value::Null);
            let ready_fits = match &child.frontmatter.ready {
                Some(schema) => ready.is_null() || schema.accepts(ready),
                None => ready.is_null(),
            };
            if !fits || !ready_fits {
                return Err(format!(
                    "{name}'s stub doesn't fit {}",
                    child.frontmatter.name
                ));
            }
        }
    }
    for (name, callable) in &callables {
        let waits = callable.person == Some(overcoil_format::v2::Person::Wait);
        if commands::takes_a_stub(callable) && !waits && steps.get(name).is_none() {
            return Err(format!("{name} has no stub"));
        }
    }
    Ok(())
}

/// `example-2.json`: every case names a catalogued command and every flow and child parses with
/// no error; a valid case and its normalized form have their version's shape, and their stubs
/// fit; each diagnostic is registered, and the facts each invalid case rests on hold in the files.
#[test]
fn version_2_example_cases_name_what_the_schemas_define() {
    let bundle = case_bundle(&Bundle::load());
    let manifest = Manifest::load("results", "example-2").unwrap();
    let catalogue = commands::catalogue(&manifest).unwrap();
    check_cases(&manifest, |case| {
        let name = case
            .member("command")
            .and_then(Value::as_str)
            .ok_or("no command")?;
        let command = catalogue.get(name).ok_or("an unknown command")?;
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let written: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let expected = case.expected().ok_or("no expected")?;
        check_diagnostics(&bundle, &expected["diagnostics"])?;
        if !expected["case"].is_null() {
            check_case(&bundle, &written)?;
            check_case(&bundle, &expected["case"])?;
            if commands::is_flow(command) {
                check_stubs(&catalogue, command, &expected["case"]["steps"])?;
            }
            return Ok(());
        }
        for diagnostic in expected["diagnostics"].as_array().into_iter().flatten() {
            let field = diagnostic["field"].as_str().unwrap_or_default();
            let step = field
                .strip_prefix("/steps/")
                .and_then(|rest| rest.split('/').next());
            let holds = match diagnostic["code"].as_str().unwrap_or_default() {
                "example_kind_mismatch" => {
                    let flow = commands::is_flow(command);
                    match field {
                        "" => flow && written["overcoil_example"] == 1,
                        "/steps" => !flow && written.get("steps").is_some(),
                        "/verifier" | "/repeat" => flow,
                        _ => flow && field.ends_with("/artifact"),
                    }
                }
                "example_stub_unknown" => {
                    let (callables, _) = commands::flow_steps(command)?;
                    step.and_then(|step| callables.get(step))
                        .is_none_or(|callable| !commands::takes_a_stub(callable))
                }
                "example_stub_missing" => {
                    step.is_some_and(|step| written["steps"].get(step).is_none())
                }
                "example_stub_invalid" => {
                    check_stubs(&catalogue, command, &written["steps"]).is_err()
                }
                "verification_has_effects" => {
                    let external =
                        command.frontmatter.effects == Some(overcoil_format::v2::Effects::External);
                    let declares = commands::parameter_names(command).contains("dry_run");
                    (field.is_empty() && external && !declares)
                        || (field == "/params/dry_run" && written["params"]["dry_run"] != true)
                }
                "example_param_invalid" => {
                    let param = field.trim_start_matches("/params/");
                    commands::json_schema(command, param)
                        .is_some_and(|schema| !schema.accepts(&written["params"][param]))
                }
                "example_value_not_allowed" => true,
                other => return Err(format!("{other} isn't a code this manifest proves")),
            };
            if !holds {
                return Err(format!("nothing in the files gives {diagnostic}"));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// `flow-verification.json`: every case is a valid flow case whose stubs fit; every flow result
/// has the schema's shape, settles every step, service and scope of its flow, and records each
/// child's every parameter; and every assertion outcome is what the engine's evaluation gives
/// over that flow result, so the verdict is too.
#[test]
fn flow_verification_cases_name_what_the_schemas_define() {
    let bundle = case_bundle(&Bundle::load());
    let manifest = Manifest::load("results", "flow-verification").unwrap();
    let catalogue = commands::catalogue(&manifest).unwrap();
    let outcome = bundle.at(VERIFICATION, "/$defs/assertion_outcome");
    check_cases(&manifest, |case| {
        let name = case
            .member("command")
            .and_then(Value::as_str)
            .ok_or("no command")?;
        let flow = catalogue.get(name).ok_or("an unknown flow")?;
        let example = json_input(case)?;
        check_case(&bundle, example)?;
        check_stubs(&catalogue, flow, &example["steps"])?;
        let expected = case.expected().ok_or("no expected")?;
        bundle.check(
            &bundle.at(OPERATIONS, "/$defs/run_state"),
            &expected["run_state"],
        )?;
        check_diagnostics(&bundle, &expected["diagnostics"])?;
        let result = &expected["flow_result"];
        if result.is_null() {
            return (expected["passed"].is_null() && expected["assertions"] == json!([]))
                .then_some(())
                .ok_or_else(|| "an unevaluated repetition has no verdict".to_owned());
        }
        bundle.check(&bundle.at(FLOW_RESULT, ""), result)?;
        if result["state"] != expected["run_state"] {
            return Err("the flow result's state isn't its run's".to_owned());
        }
        let (callables, names) = commands::flow_steps(flow)?;
        let settled: std::collections::BTreeSet<String> = result["steps"]
            .as_object()
            .ok_or("no steps")?
            .keys()
            .cloned()
            .collect();
        if settled != names {
            return Err(format!("settles {settled:?}, not {names:?}"));
        }
        for (step, callable) in &callables {
            let settlement = &result["steps"][step];
            let child = commands::by_id(&catalogue, &callable.child)?;
            let mut all = vec![settlement];
            all.extend(settlement["items"].as_array().into_iter().flatten());
            for each in all {
                if let Some(inputs) = each["inputs"].as_object() {
                    let bound: std::collections::BTreeSet<String> =
                        inputs.keys().cloned().collect();
                    if bound != commands::parameter_names(child) {
                        return Err(format!("{step} binds {bound:?}"));
                    }
                }
            }
        }
        let expect = example["expect"].as_array().ok_or("no expect")?;
        let outcomes = expected["assertions"].as_array().ok_or("no assertions")?;
        if expect.len() != outcomes.len() {
            return Err("one outcome per assertion".to_owned());
        }
        for (assertion, stated) in expect.iter().zip(outcomes) {
            bundle.check(&outcome, stated)?;
            let assertion: overcoil_engine::example::Assertion =
                serde_json::from_value(assertion.clone()).map_err(|e| e.to_string())?;
            let verdict = overcoil_engine::verify::evaluate(&assertion, Some(result));
            let reason = verdict.reason.map(|reason| reason.as_str());
            if stated["passed"] != verdict.passed || stated["reason"].as_str() != reason {
                return Err(format!("{} gives {verdict:?}", assertion.path));
            }
        }
        let all_passed = outcomes.iter().all(|stated| stated["passed"] == true);
        (expected["passed"] == all_passed)
            .then_some(())
            .ok_or_else(|| "the verdict isn't every assertion's".to_owned())
    })
    .unwrap();
}

/// `spec/environment/fixtures/stops.json`: every state is a run state, and every stop one the
/// manifest defines.
#[test]
fn service_stop_cases_name_run_states() {
    let bundle = Bundle::load();
    let run_state = bundle.at(OPERATIONS, "/$defs/run_state");
    let manifest = Manifest::load("environment", "stops").unwrap();
    let firsts = [
        "scope_end",
        "readiness_timeout",
        "timeout",
        "deadline",
        "cancellation",
        "exit",
    ];
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let first = input["first"].as_str().unwrap_or_default();
        if !firsts.contains(&first) || (first == "exit") == input["exit_code"].is_null() {
            return Err(format!("{first} with exit code {}", input["exit_code"]));
        }
        bundle.check(&run_state, &case.expected().ok_or("no expected")?["state"])
    })
    .unwrap();
}

/// `spec/scheduling/fixtures/flows.json`: every verdict is an `unattended_verdict`, every
/// forecast a `step_forecast` naming each step once in order, and every refusal a
/// `schedule_refused` reason.
#[test]
fn flow_schedule_cases_name_what_the_schemas_define() {
    let bundle = Bundle::load();
    let verdict = bundle.at(RECORD, "/$defs/unattended_verdict");
    let forecast = bundle.at(SCHEDULE, "/$defs/step_forecast");
    let errors = spec_json("scheduling/errors.json").unwrap();
    let reasons = errors["codes"][0]["details"]["properties"]["reason"]["enum"].clone();
    let manifest = Manifest::load("scheduling", "flows").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let world = input["world"].as_str().ok_or("no world")?;
        let mut flow = manifest.document["worlds"][world]["flow"].clone();
        for (member, value) in input["flow"].as_object().into_iter().flatten() {
            assign(&mut flow, &format!("/{member}"), value.clone())?;
        }
        bundle.check(&verdict, &flow["verdict"])?;
        let expected = case.expected().ok_or("no expected")?;
        if expected["accepted"].as_bool() != Some(expected["code"].is_null()) {
            return Err("a case is accepted exactly when it has no code".to_owned());
        }
        if !expected["code"].is_null()
            && (expected["code"] != "schedule_refused"
                || !reasons
                    .as_array()
                    .is_some_and(|r| r.contains(&expected["reason"])))
        {
            return Err(format!(
                "{} isn't a schedule_refused reason",
                expected["reason"]
            ));
        }
        let steps: Vec<&Value> = flow["steps"]
            .as_array()
            .ok_or("no steps")?
            .iter()
            .map(|step| &step["step"])
            .collect();
        let forecasts = expected["forecast"].as_array().ok_or("no forecast")?;
        let named: Vec<&Value> = forecasts.iter().map(|each| &each["step"]).collect();
        if named != steps {
            return Err("one forecast per step, in written order".to_owned());
        }
        for each in forecasts {
            bundle.check(&forecast, each)?;
            if (each["forecast"] == "blocked") == each["reason"].is_null() {
                return Err(format!("{each}: a reason exactly for blocked"));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The `reason` column of the enabling requirements' table in `schedules.md`, in its order.
#[expect(
    clippy::expect_used,
    reason = "a test helper: a missing document fails the test"
)]
fn enabling_requirements() -> Vec<String> {
    let text = overcoil_fixtures::spec_text("scheduling/schedules.md").expect("schedules.md");
    let section = text
        .split("### Turning on and resuming")
        .nth(1)
        .and_then(|rest| rest.split("\n#").next())
        .unwrap_or_default();
    section
        .lines()
        .filter(|line| {
            line.starts_with('|') && !line.starts_with("| Requirement") && !line.starts_with("|---")
        })
        .filter_map(|line| line.trim_end_matches('|').rsplit('|').next())
        .map(|cell| cell.trim().trim_matches('`').to_owned())
        .collect()
}

/// `spec/scheduling/fixtures/services.json`: a decision is refused with the reason of its first
/// enabling requirement that fails, in the order `schedules.md` lists them, and `enable_refusal`
/// forecasts the first one other than the schedule's state; a claim blocks its occurrence at its
/// first failing check, availability, then the service, then the inputs, and creates a run only
/// when all three pass. Every reason is one the registries define: a `schedule_refused` reason
/// that `schedule.show` can forecast, a reason `reasons.json` owns for a blocked occurrence with
/// no run, or a gate's code or an input code.
#[test]
fn service_schedule_cases_follow_the_order_of_their_checks() {
    let requirements = enabling_requirements();
    let errors = spec_json("scheduling/errors.json").unwrap();
    let refusals = errors["codes"][0]["details"]["properties"]["reason"]["enum"].clone();
    let forecastable = spec_json("protocol/operations.schema.json").unwrap()["$defs"]["operations"]
        ["schedule.show"]["result"]["properties"]["enable_refusal"]["oneOf"][0]["enum"]
        .clone();
    let reasons = spec_json("scheduling/reasons.json").unwrap();
    let gates = spec_json("policy/gates.json").unwrap();
    let manifest = Manifest::load("scheduling", "services").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let expected = case.expected().ok_or("no expected")?;
        let fact = |name: &str| input[name].as_bool().ok_or(format!("no {name}"));
        match input["kind"].as_str() {
            Some("decision") => {
                let failing = [
                    ("generation_not_current", !fact("generation_current")?),
                    ("service_only", fact("service")?),
                    ("policy_not_allow_scoped", input["policy"] != "allow_scoped"),
                    ("scope_does_not_cover", !fact("scope_covers")?),
                    ("state_mismatch", !fact("state_left")?),
                ];
                let order: Vec<&str> = failing.iter().map(|(reason, _)| *reason).collect();
                if requirements.get(..order.len())
                    != Some(&order.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>()[..])
                {
                    return Err(format!("schedules.md lists {requirements:?}"));
                }
                let first = failing
                    .iter()
                    .find(|(_, fails)| *fails)
                    .map(|(reason, _)| *reason);
                let forecast = failing
                    .iter()
                    .find(|(reason, fails)| *fails && *reason != "state_mismatch")
                    .map(|(reason, _)| *reason);
                for reason in [first, forecast].into_iter().flatten() {
                    if !refusals
                        .as_array()
                        .is_some_and(|all| all.contains(&json!(reason)))
                    {
                        return Err(format!("{reason} isn't a schedule_refused reason"));
                    }
                }
                if let Some(reason) = forecast
                    && !forecastable
                        .as_array()
                        .is_some_and(|all| all.contains(&json!(reason)))
                {
                    return Err(format!("schedule.show can't forecast {reason}"));
                }
                let got = json!({
                    "accepted": first.is_none(),
                    "reason": first,
                    "enable_refusal": forecast,
                });
                (got == *expected)
                    .then_some(())
                    .ok_or(format!("the checks give {got}"))
            }
            Some("claim") => {
                let blocked = if !fact("file_present")? {
                    Some("command_unavailable".to_owned())
                } else if fact("service")? {
                    Some("service_only".to_owned())
                } else {
                    input["input_code"].as_str().map(str::to_owned)
                };
                if let Some(reason) = &blocked {
                    let owned = reasons["reasons"]
                        .as_array()
                        .and_then(|all| all.iter().find(|entry| entry["reason"] == json!(reason)));
                    let known = match owned {
                        Some(entry) => {
                            entry["outcomes"]
                                .as_array()
                                .is_some_and(|o| o.contains(&json!("blocked")))
                                && entry["run_state"].is_null()
                        }
                        None => {
                            ["missing_input", "unknown_input", "invalid_input"]
                                .contains(&reason.as_str())
                                || gates["gates"].as_array().is_some_and(|all| {
                                    all.iter().any(|gate| {
                                        gate["codes"]
                                            .as_array()
                                            .is_some_and(|codes| codes.contains(&json!(reason)))
                                    })
                                })
                        }
                    };
                    if !known {
                        return Err(format!("{reason} isn't a reason a claim can block with"));
                    }
                }
                let got = json!({
                    "outcome": if blocked.is_some() { "blocked" } else { "queued" },
                    "reason": blocked,
                    "run": blocked.is_none(),
                });
                (got == *expected)
                    .then_some(())
                    .ok_or(format!("the checks give {got}"))
            }
            other => Err(format!("{other:?} isn't a case kind")),
        }
    })
    .unwrap();
}

/// `spec/scheduling/fixtures/overlaps.json`: every outcome, reason and run state is the
/// registry's, and quiet occurrences raise nothing.
#[test]
fn overlap_cases_name_what_the_registries_define() {
    let bundle = Bundle::load();
    let run_state = bundle.at(OPERATIONS, "/$defs/run_state");
    let registry = spec_json("scheduling/reasons.json").unwrap();
    let gates = spec_json("policy/gates.json").unwrap();
    let manifest = Manifest::load("scheduling", "overlaps").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        bundle.check(&bundle.at(SCHEDULE, "/$defs/overlap"), &input["overlap"])?;
        let expected = case.expected().ok_or("no expected")?;
        let outcome = &expected["outcome"];
        if !registry["outcomes"]
            .as_array()
            .is_some_and(|all| all.iter().any(|entry| entry["outcome"] == *outcome))
        {
            return Err(format!("{outcome} isn't an outcome"));
        }
        if !expected["run_state"].is_null() {
            bundle.check(&run_state, &expected["run_state"])?;
        }
        let reason = &expected["reason"];
        if reason.is_null() {
            return (outcome == "dispatched")
                .then_some(())
                .ok_or_else(|| "only a dispatched occurrence has no reason".to_owned());
        }
        let owned = registry["reasons"]
            .as_array()
            .and_then(|all| all.iter().find(|entry| entry["reason"] == *reason));
        match owned {
            Some(entry) => {
                let listed = entry["outcomes"]
                    .as_array()
                    .is_some_and(|o| o.contains(outcome));
                let state_fits =
                    expected["run_state"].is_null() || expected["run_state"] == entry["run_state"];
                if !listed || !state_fits {
                    return Err(format!(
                        "{reason} can't be {outcome} with {}",
                        expected["run_state"]
                    ));
                }
                if *reason == "overlap" && expected["attention"] != false {
                    return Err("a quiet overlap raises no attention".to_owned());
                }
            }
            None => {
                let refused = gates["boundary_checks"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|check| check["code"] == *reason));
                if !refused || expected["run_state"] != registry["rejection_run_state"] {
                    return Err(format!("{reason} isn't a refusal of a boundary check"));
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

const ENVELOPE: &str = "urn:overcoil:spec:protocol:envelope:1";
const FLOW_BLOCK: &str = "urn:overcoil:spec:format:flow:2";
const FRONTMATTER_2: &str = "urn:overcoil:spec:format:frontmatter:2";

/// The operations and the event flows add, each of which `flows.json` must cover.
const FLOW_OPERATIONS: [&str; 4] = [
    "run.steps",
    "offer.list",
    "command.graph",
    "command.dependents",
];

/// The bundle a protocol example is checked against, without the `unevaluatedProperties` the
/// validator doesn't evaluate: on `command.show`'s and `schedule.show`'s results, whose members
/// the protocol shapes tests compare, and on a flow block's steps and a value schema, whose members the format
/// crate's own tests hold to their schemas, as for a condition's assertion.
fn protocol_bundle(bundle: &Bundle) -> Bundle {
    bundle
        .without(
            OPERATIONS,
            "/$defs/operations/schedule.show/result",
            "unevaluatedProperties",
        )
        .without(
            OPERATIONS,
            "/$defs/operations/command.show/result",
            "unevaluatedProperties",
        )
        .without(FLOW_BLOCK, "/$defs/step", "unevaluatedProperties")
        .without(FLOW_BLOCK, "/$defs/inner_step", "unevaluatedProperties")
        .without(
            FRONTMATTER_2,
            "/$defs/value_schema",
            "unevaluatedProperties",
        )
        .without(EXAMPLE_1, "/$defs/assertion", "unevaluatedProperties")
}

/// Which `waiting.on` values each lane may carry (`spec/protocol/operations.md`, step rows).
fn waits_in(on: &str) -> Option<&'static str> {
    match on {
        "steps" | "readiness" | "max_parallel" | "lease" => Some("pending"),
        "person" | "next_attempt" => Some("parked"),
        "confirmation" | "run_ahead" | "running_limit" => Some("active"),
        _ => None,
    }
}

/// A step row's members agree as `spec/protocol/operations.md` states them: a settled row has
/// a settlement and nothing waits; a reason belongs to its settlement; and the offer, hand-off and
/// duplicate each belong to exactly the settlement that makes one, and an offer's state to its offer.
fn check_step_row(schema: &Value, row: &Value) -> Result<(), String> {
    let reasons = |name: &str| {
        schema["$defs"][name]["enum"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let settled = row["settled"].as_str();
    if (row["lane"] == "settled") != settled.is_some() {
        return Err(format!(
            "{}: a settled lane and a settlement go together",
            row["step"]
        ));
    }
    if (row["lane"] == "settled") != row["failed"].is_boolean() {
        return Err(format!("{}: failed is known once it settles", row["step"]));
    }
    if let Some(on) = row["waiting"]["on"].as_str()
        && waits_in(on) != row["lane"].as_str()
    {
        return Err(format!(
            "{}: {on} isn't a wait of the {} lane",
            row["step"], row["lane"]
        ));
    }
    let wanted = match settled {
        Some("skipped") => Some(reasons("skip_reason")),
        Some("offered") => Some(reasons("offer_reason")),
        Some("refused") => Some(reasons("refusal_reason")),
        _ => None,
    };
    match (wanted, &row["reason"]) {
        (None, Value::Null) => {}
        (Some(listed), reason) if listed.contains(reason) => {}
        (_, reason) => {
            return Err(format!(
                "{}: {reason} isn't a reason for {settled:?}",
                row["step"]
            ));
        }
    }
    for (member, holds) in [
        ("offer_id", settled == Some("offered")),
        ("handed_off_run_id", settled == Some("handed_off")),
        ("duplicate_of", row["reason"] == "deduplicated"),
    ] {
        if row[member].is_null() == holds {
            return Err(format!(
                "{}: {member} belongs to its settlement alone",
                row["step"]
            ));
        }
    }
    if row["offer_state"].is_null() != row["offer_id"].is_null() {
        return Err(format!("{}: offer_state goes with offer_id", row["step"]));
    }
    if row["run_id"]
        != row["attempts"]
            .as_array()
            .and_then(|a| a.last())
            .map_or(Value::Null, |a| a["run_id"].clone())
    {
        return Err(format!("{}: run_id is its latest attempt's", row["step"]));
    }
    Ok(())
}

/// Every payload another area owns in a result, checked against that area's schema.
fn check_owned_payloads(bundle: &Bundle, op: &str, result: &Value) -> Result<(), String> {
    if let Some(flow_result) = result.get("flow_result").filter(|value| !value.is_null()) {
        bundle.check(&bundle.at(FLOW_RESULT, ""), flow_result)?;
    }
    if op == "result.get"
        && let Some(version) = result["result"]["overcoil_result"].as_u64()
    {
        let normalized = format!("urn:overcoil:spec:results:result:{version}");
        bundle.check(
            &bundle.at(&normalized, "/$defs/normalized"),
            &result["result"],
        )?;
        // The wire carries a results diagnostic as the protocol's, with no span.
        for diagnostic in result["result_diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let mut own = diagnostic.clone();
            let spans = own.as_object_mut().and_then(|d| d.remove("spans"));
            if spans != Some(json!([])) {
                return Err("a results diagnostic has no span".to_owned());
            }
            check_diagnostics(bundle, &json!([own]))?;
        }
    }
    if op == "command.graph" {
        bundle.check(&bundle.at(FLOW_BLOCK, ""), &result["flow"])?;
    }
    for forecast in result["step_forecasts"].as_array().into_iter().flatten() {
        bundle.check(&bundle.at(SCHEDULE, "/$defs/step_forecast"), forecast)?;
    }
    for step in result["flow"]["steps"].as_array().into_iter().flatten() {
        let mut inputs: Vec<&Value> = step["inputs"]
            .as_object()
            .into_iter()
            .flat_map(|i| i.values())
            .collect();
        inputs.extend(step["for_each"].get("over"));
        for input in inputs
            .into_iter()
            .filter(|input| input["bound"] == "run_time")
        {
            bundle.check(
                &bundle.at(FRONTMATTER_2, "/$defs/value_schema"),
                &input["schema"],
            )?;
        }
    }
    Ok(())
}

/// `spec/protocol/fixtures/flows.json`: every request, response and event validates against the
/// envelope schema and its operation's or event's schema, every error is registered with valid
/// details, every payload another area owns validates against that area's schema, every step row
/// is consistent, and the manifest covers each operation and the event flows add.
#[test]
fn protocol_flow_examples_follow_the_schemas() {
    let bundle = protocol_bundle(&Bundle::load());
    let codes = Codes::load();
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let manifest = Manifest::load("protocol", "flows").unwrap();
    let mut covered: Vec<String> = Vec::new();
    check_cases(&manifest, |case| {
        let request = json_input(case)?;
        bundle.check(&bundle.at(ENVELOPE, "/$defs/request"), request)?;
        let op = request["op"].as_str().ok_or("no op")?;
        if op != case.covers {
            return Err(format!("the case covers {} but requests {op}", case.covers));
        }
        covered.push(op.to_owned());
        bundle.check(
            &bundle.at(OPERATIONS, &format!("/$defs/operations/{op}/params")),
            &request["params"],
        )?;
        let expected = case.expected().ok_or("no expected")?;
        let response = &expected["response"];
        bundle.check(&bundle.at(ENVELOPE, "/$defs/response"), response)?;
        if response["ok"] == true {
            let result = &response["result"];
            bundle.check(
                &bundle.at(OPERATIONS, &format!("/$defs/operations/{op}/result")),
                result,
            )?;
            check_owned_payloads(&bundle, op, result)?;
            let rows = result["items"].as_array().filter(|_| op == "run.steps");
            for row in rows.into_iter().flatten() {
                check_step_row(&operations, row)?;
            }
        } else {
            let error = &response["error"];
            codes.check(&bundle, &error["code"], &error["details"])?;
        }
        for event in expected["events"].as_array().into_iter().flatten() {
            bundle.check(&bundle.at(ENVELOPE, "/$defs/event"), event)?;
            let name = event["event"].as_str().ok_or("no event")?;
            covered.push(name.to_owned());
            bundle.check(
                &bundle.at(OPERATIONS, &format!("/$defs/events/{name}")),
                &event["data"],
            )?;
            if name == "run.step" {
                check_step_row(&operations, &event["data"]["row"])?;
            }
            if name == "run.ended" && event["data"]["process_outcome"].is_null() {
                bundle.check(
                    &bundle.at(OPERATIONS, "/$defs/task_outcome"),
                    &event["data"]["task_outcome"],
                )?;
            }
        }
        Ok(())
    })
    .unwrap();
    for name in FLOW_OPERATIONS.iter().chain(&["run.step"]) {
        assert!(
            covered.iter().any(|c| c == name),
            "flows.json covers no {name}"
        );
    }
}

/// `spec/protocol/fixtures/detached.json`: each hand-off's outcome is the one
/// `spec/protocol/operations.md` (detached runs) gives, read with a model of its rules: a key is
/// the value's string form, held for 7 days from a run's request or from an offer's taking and
/// while an offer is open, through the instant 24 hours after it was made (`spec/policy/flows.md`,
/// offers); deduplication comes first, then the live cap over runs
/// not yet ended, then the daily cap over runs requested since local midnight.
#[test]
fn detached_hand_offs_follow_the_rules() {
    use jiff::{Timestamp, tz::TimeZone};

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    struct Made {
        key: String,
        at: i64,
        run: bool,
        ended: bool,
        closed: Option<(i64, &'static str)>,
    }
    let manifest = Manifest::load("protocol", "detached").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let zone = TimeZone::get(input["time_zone"].as_str().ok_or("no zone")?)
            .map_err(|e| e.to_string())?;
        let max_live = input["step"]["max_live"].as_u64().ok_or("max_live")? as usize;
        let max_per_day = input["step"]["max_per_day"].as_u64().ok_or("max_per_day")? as usize;
        let mut made: Vec<Made> = Vec::new();
        let mut outcomes = Vec::new();
        for event in input["events"].as_array().ok_or("no events")? {
            let instant: Timestamp = event["at"]
                .as_str()
                .ok_or("at")?
                .parse()
                .map_err(|e| format!("{e}"))?;
            let at = instant.as_millisecond();
            if let Some(index) = event["run_ends"].as_u64() {
                made[index as usize].ended = true;
                continue;
            }
            if let Some(index) = event["of"].as_u64() {
                let what = match event["offer"].as_str() {
                    Some("taken") => "taken",
                    Some("dismissed") => "dismissed",
                    other => return Err(format!("{other:?} isn't what a person does to an offer")),
                };
                made[index as usize].closed = Some((at, what));
                continue;
            }
            let key = serde_json::to_string(&event["hand_off"]).map_err(|e| e.to_string())?;
            let holds = |m: &Made| {
                if m.key != key {
                    return false;
                }
                if m.run {
                    return at < m.at + 7 * DAY_MS;
                }
                match m.closed {
                    Some((taken, "taken")) => at < taken + 7 * DAY_MS,
                    Some(_) => false,
                    None => at <= m.at + DAY_MS,
                }
            };
            let day = instant.to_zoned(zone.clone()).date();
            let live = made.iter().filter(|m| m.run && !m.ended).count();
            let today = made
                .iter()
                .filter(|m| m.run)
                .filter(|m| {
                    Timestamp::from_millisecond(m.at)
                        .map(|t| t.to_zoned(zone.clone()).date() == day)
                        .unwrap_or(false)
                })
                .count();
            let outcome = if let Some(index) = made.iter().position(holds) {
                made.push(Made {
                    key,
                    at,
                    run: false,
                    ended: false,
                    closed: Some((at, "deduplicated")),
                });
                json!({"outcome": "skipped", "reason": "deduplicated", "held_by": index})
            } else if live >= max_live || today >= max_per_day {
                let reason = if live >= max_live {
                    "live_cap"
                } else {
                    "daily_cap"
                };
                made.push(Made {
                    key,
                    at,
                    run: false,
                    ended: false,
                    closed: None,
                });
                json!({"outcome": "offered", "reason": reason, "held_by": null})
            } else {
                made.push(Made {
                    key,
                    at,
                    run: true,
                    ended: false,
                    closed: None,
                });
                json!({"outcome": "handed_off", "reason": null, "held_by": null})
            };
            outcomes.push(outcome);
        }
        let expected = &case.expected().ok_or("no expected")?["hand_offs"];
        (json!(outcomes) == *expected)
            .then_some(())
            .ok_or(format!("got {}", json!(outcomes)))
    })
    .unwrap();
}

/// `spec/protocol/fixtures/flow-observation.json`: a run a flow relates to is read and stopped
/// as `observation.json` reads its origin with the same capabilities, `run.steps` as
/// `run.status`; and `history.list` lists each kind of run its origin lists, except a step run
/// that isn't detached.
#[test]
fn flow_runs_are_read_as_their_origin() {
    let observation = Manifest::load("protocol", "observation").unwrap();
    fn origin(run: &str) -> &str {
        match run {
            "own_flow_step" | "own_flow_detached" => "own",
            "scheduled_flow_step" | "scheduled_flow_detached" => "scheduled",
            "other_flow_step" | "taken_offer" => "other",
            other => other,
        }
    }
    let manifest = Manifest::load("protocol", "flow-observation").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let expected = case.expected().ok_or("no expected")?;
        if input["operation"] == "history.list" {
            let listed_for = observation
                .cases
                .iter()
                .filter_map(|c| c.input().map(|i| (&i["json"], c.expected())))
                .find(|(i, _)| {
                    i["operation"] == "history.list" && i["capabilities"] == input["capabilities"]
                })
                .and_then(|(_, e)| e.map(|e| e["listed"].clone()))
                .ok_or("observation.json lists history for no such capabilities")?;
            let mut listed: Vec<Value> = input["runs"]
                .as_array()
                .ok_or("no runs")?
                .iter()
                .filter(|run| {
                    let name = run.as_str().unwrap_or_default();
                    !name.ends_with("_flow_step")
                        && listed_for
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|l| l == origin(name))
                })
                .cloned()
                .collect();
            if input["occurrences"] == true
                && listed_for
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|l| l == "schedule_occurrence")
            {
                listed.push(json!("schedule_occurrence"));
            }
            return (json!(listed) == expected["listed"])
                .then_some(())
                .ok_or(format!("lists {listed:?}"));
        }
        let run = input["run"].as_str().ok_or("no run")?;
        let operation = match input["operation"].as_str() {
            Some("run.steps") => "run.status",
            Some(other) => other,
            None => return Err("no operation".to_owned()),
        };
        let counterpart = observation
            .cases
            .iter()
            .filter_map(|c| c.input().map(|i| (&i["json"], c.expected())))
            .find(|(i, _)| {
                i["capabilities"] == input["capabilities"]
                    && i["run"] == origin(run)
                    && i["operation"] == operation
                    && i.get("include_output") == input.get("include_output")
            })
            .ok_or(format!(
                "observation.json has no {operation} of a {} run with these capabilities",
                origin(run)
            ))?;
        (counterpart.1 == Some(expected))
            .then_some(())
            .ok_or(format!("its origin reads {:?}", counterpart.1))
    })
    .unwrap();
}
