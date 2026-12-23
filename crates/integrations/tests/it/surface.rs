//! The MCP tool surface against `spec/mcp/`: the three fixture manifests, the three claims the
//! area checks against the registry itself, and that no tool, name or argument reaches a human
//! decision. The server runs over a fake backend that records every request it would send, so a
//! fault that must reach no runtime is seen reaching none.

use std::collections::{BTreeSet, VecDeque};

use serde_json::{Map, Value, json};

use overcoil_fixtures::{Manifest, check_cases, spec_json, spec_text};
use overcoil_integrations::mcp::errors::Unreachable;
use overcoil_integrations::mcp::guidance::Standing;
use overcoil_integrations::mcp::schemas::schemas;
use overcoil_integrations::mcp::server::{Backend, CallFailure, Server, ValidateMode, codes};
use overcoil_integrations::mcp::surface::{SchemaKind, surface, tool_name};
use overcoil_integrations::mcp::validate::{KEYWORDS, Pattern, validate};
use overcoil_protocol::PROTOCOL_VERSION;
use overcoil_protocol::decisions::APPROVAL_ONLY;
use overcoil_protocol::envelope::{ProtocolError, Request, RequestTag, Response};

#[cfg(test)]
mod fake {
    use super::*;

    /// A backend that answers from a queue and records what it was asked to send.
    #[derive(Default)]
    pub struct Fake {
        pub standing: Option<Standing>,
        pub connect: Option<Unreachable>,
        pub responses: VecDeque<Response>,
        pub sent: Vec<Request>,
        pub opened: Vec<Map<String, Value>>,
        pub validated: Vec<ValidateMode>,
    }

    impl Fake {
        pub fn with_operations(operations: &[&str]) -> Self {
            Self {
                standing: Some(Standing {
                    operations: operations.iter().map(|op| (*op).to_owned()).collect(),
                    ..Standing::default()
                }),
                ..Self::default()
            }
        }
    }

    impl Backend for Fake {
        fn open(&mut self, client_info: &Map<String, Value>) {
            self.opened.push(client_info.clone());
        }

        fn connect(&mut self) -> Result<(), CallFailure> {
            match self.connect {
                Some(reason) => Err(CallFailure::Unreachable(reason)),
                None => Ok(()),
            }
        }

        fn standing(&self) -> Option<Standing> {
            self.standing.clone()
        }

        fn call(
            &mut self,
            op: &str,
            params: Map<String, Value>,
            request_id: Option<&str>,
        ) -> Result<Response, CallFailure> {
            self.sent.push(Request {
                protocol: PROTOCOL_VERSION,
                tag: RequestTag::Request,
                id: (self.sent.len() + 1).to_string(),
                op: op.to_owned(),
                params,
                request_id: request_id.map(str::to_owned),
            });
            self.responses
                .pop_front()
                .ok_or(CallFailure::Unreachable(Unreachable::ConnectionClosed))
        }

        fn validate(
            &mut self,
            content: &str,
            source: &str,
            mode: ValidateMode,
        ) -> Result<Map<String, Value>, Box<ProtocolError>> {
            self.validated.push(mode);
            let result =
                json!({"source": source, "valid": false, "diagnostics": [], "content": null});
            let _ = content;
            Ok(result.as_object().unwrap().clone())
        }
    }

    /// Every operation the registry maps to a tool.
    pub fn every_operation() -> Vec<&'static str> {
        surface()
            .tools
            .iter()
            .filter(|tool| tool.schema == SchemaKind::Protocol)
            .map(|tool| tool.op.as_str())
            .collect()
    }

    /// A server that has answered `initialize`.
    pub fn initialized(backend: Fake) -> Server<Fake> {
        let mut server = Server::new(backend, "test");
        let answer = server.handle(json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                       "clientInfo": {"name": "test-client", "version": "1.0.0"}}
        }));
        assert!(answer[0].get("result").is_some(), "{answer:?}");
        server
    }

    /// One `tools/call` and everything the server wrote back.
    pub fn call(server: &mut Server<Fake>, name: &str, arguments: Value) -> Vec<Value> {
        server.handle(json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }))
    }

    pub fn tool_names(server: &mut Server<Fake>) -> (Vec<String>, Value) {
        let answer = server.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
        let result = answer[0]["result"].clone();
        let names = result["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        (names, result)
    }
}

use fake::*;

#[test]
fn derived_schemas_match_the_input_schema_fixtures() {
    let manifest = Manifest::load("mcp", "input-schemas").unwrap();
    let schemas = schemas().unwrap();
    check_cases(&manifest, |case| {
        let name = case.input().unwrap()["json"]["tool"].as_str().unwrap();
        let tool = surface().tool(name).ok_or("no such tool")?;
        let expected = case.expected().unwrap();
        for (member, derived) in [
            ("inputSchema", schemas.input_schema(tool)),
            ("outputSchema", schemas.output_schema(tool)),
        ] {
            if let Some(expected) = expected.get(member) {
                let derived = derived.map_err(|error| error.to_string())?;
                if &derived != expected {
                    return Err(format!("{member}: derived {derived}"));
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn tools_list_offers_what_the_tool_list_fixtures_expect() {
    let manifest = Manifest::load("mcp", "tool-list").unwrap();
    let defined: BTreeSet<String> = spec_json("protocol/operations.schema.json").unwrap()["$defs"]
        ["operations"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    check_cases(&manifest, |case| {
        let operations: Vec<&str> = case.input().unwrap()["json"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|op| op.as_str().unwrap())
            .collect();
        // The case that claims every operation lists exactly the protocol's operations, so an
        // operation the protocol gains can't leave it stale.
        if case.name == "every-operation"
            && operations
                .iter()
                .map(|op| (*op).to_owned())
                .collect::<BTreeSet<_>>()
                != defined
        {
            return Err("it doesn't list exactly the protocol's operations".to_owned());
        }
        let mut server = initialized(Fake::with_operations(&operations));
        let (names, result) = tool_names(&mut server);
        let expected = case.expected().unwrap();
        let expected_names: Vec<String> =
            serde_json::from_value(expected["tools"].clone()).unwrap();
        let sorted: BTreeSet<&String> = names.iter().collect();
        if sorted.into_iter().collect::<Vec<_>>() != expected_names.iter().collect::<Vec<_>>() {
            return Err(format!("offered {names:?}"));
        }
        if result.get("nextCursor").is_some() || !expected["next_cursor"].is_null() {
            return Err("tools/list carries a cursor".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn calls_become_the_requests_and_results_the_call_fixtures_expect() {
    let manifest = Manifest::load("mcp", "calls").unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().unwrap()["json"];
        let expected = case.expected().unwrap();
        let mut backend = Fake::with_operations(&every_operation());
        if let Some(reason) = input.get("connection").and_then(Value::as_str) {
            assert_eq!(
                reason, "socket_missing",
                "a connection failure this test knows"
            );
            backend.standing = None;
            backend.connect = Some(Unreachable::SocketMissing);
        }
        if !input["response"].is_null() {
            backend
                .responses
                .push_back(serde_json::from_value(input["response"].clone()).unwrap());
        }
        let mut server = initialized(backend);
        let call = &input["call"];
        let answer = fake::call(
            &mut server,
            call["name"].as_str().unwrap(),
            call["arguments"].clone(),
        );
        let sent = &server.backend().sent;
        match &expected["request"] {
            Value::Null if !sent.is_empty() => return Err(format!("sent {sent:?}")),
            Value::Null => {}
            request => {
                let mut request = request.clone();
                let got = serde_json::to_value(sent.first().ok_or("nothing was sent")?).unwrap();
                request["id"] = got["id"].clone();
                if got != request {
                    return Err(format!("sent {got}"));
                }
            }
        }
        if let Some(jsonrpc) = expected.get("jsonrpc_error") {
            if answer[0]["error"]["code"] != jsonrpc["code"] {
                return Err(format!("answered {}", answer[0]));
            }
            return Ok(());
        }
        let result = &answer[0]["result"];
        let wanted = &expected["result"];
        if result["isError"] != wanted["isError"]
            || result["structuredContent"] != wanted["structuredContent"]
        {
            return Err(format!("answered {result}"));
        }
        let blocks = result["content"].as_array().ok_or("no content")?;
        if blocks.len() != 1 || blocks[0]["type"] != "text" {
            return Err("content is not one text block".to_owned());
        }
        let mirrored: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap();
        if mirrored != result["structuredContent"] {
            return Err("the text block is not the structured content".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn every_operation_is_a_tool_or_kept_internal_with_a_reason() {
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let defined: BTreeSet<String> = operations["$defs"]["operations"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let registry = surface();
    let mut covered = BTreeSet::new();
    for tool in &registry.tools {
        assert_eq!(
            tool.tool,
            tool_name(&tool.op),
            "{} is named after its op",
            tool.op
        );
        if tool.schema == SchemaKind::Protocol {
            assert!(
                defined.contains(&tool.op),
                "{} is a protocol operation",
                tool.op
            );
            covered.insert(tool.op.clone());
        }
    }
    for internal in &registry.internal_operations {
        assert!(!internal.reason.is_empty());
        assert!(
            covered.insert(internal.op.clone()),
            "{} is both a tool and internal",
            internal.op
        );
    }
    assert_eq!(covered, defined);
}

#[test]
fn only_a_deduplicated_tools_request_id_moves_into_the_envelope() {
    let client_request = "req_01m9v6s50yp0p0kgty1a59bk3j";
    let schemas = schemas().unwrap();
    assert!(!schemas.deduplicated("request.status").unwrap());
    assert!(schemas.deduplicated("request.create").unwrap());

    let mut backend = Fake::with_operations(&every_operation());
    let status = json!({
        "request_id": client_request, "kind": "register_root",
        "decision": {"name": "work", "path": "/Users/someone/work", "create": false},
        "state": "pending", "created_at": "2026-12-14T09:00:00Z",
        "expires_at": "2026-12-21T09:00:00Z", "ended_at": null, "note": null
    });
    backend.responses.push_back(
        serde_json::from_value(json!({
            "protocol": PROTOCOL_VERSION, "type": "response", "id": "1", "ok": true,
            "result": status
        }))
        .unwrap(),
    );
    let mut server = initialized(backend);

    // `request.status` names the client's request in its own params; it is no submission, so the
    // envelope carries no request ID.
    let answer = fake::call(
        &mut server,
        "request_status",
        json!({"request_id": client_request}),
    );
    let result = &answer[0]["result"];
    assert_eq!(result["isError"], false, "{answer:?}");
    assert_eq!(result["structuredContent"]["result"], status, "{answer:?}");
    let sent = &server.backend().sent;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].op, "request.status");
    assert_eq!(
        Value::Object(sent[0].params.clone()),
        json!({"request_id": client_request})
    );
    assert_eq!(sent[0].request_id, None);

    // `request.create` is deduplicated: its `request_id` leaves the arguments for the envelope.
    let submission = "8c1e5a40-2b77-4d19-9f63-a0d4e2b81577";
    let decision = json!({"name": "work", "path": "/Users/someone/work", "create": false});
    fake::call(
        &mut server,
        "request_create",
        json!({"kind": "register_root", "decision": decision, "request_id": submission}),
    );
    let sent = &server.backend().sent;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1].op, "request.create");
    assert_eq!(
        Value::Object(sent[1].params.clone()),
        json!({"kind": "register_root", "decision": decision})
    );
    assert_eq!(sent[1].request_id.as_deref(), Some(submission));
}

/// Every `$ref` in a derived schema, which must point into its own `$defs`.
fn references(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            for (key, member) in object {
                match (key.as_str(), member) {
                    ("$ref", Value::String(reference)) => found.push(reference.clone()),
                    ("const" | "enum" | "default", _) => {}
                    _ => references(member, found),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| references(item, found)),
        _ => {}
    }
}

/// Every keyword a schema uses, walking every place a subschema can sit.
fn keywords(schema: &Value, found: &mut BTreeSet<String>) {
    let Value::Object(object) = schema else {
        return;
    };
    for (key, member) in object {
        found.insert(key.clone());
        match key.as_str() {
            "properties" | "$defs" => member
                .as_object()
                .into_iter()
                .flat_map(Map::values)
                .for_each(|sub| keywords(sub, found)),
            "allOf" | "anyOf" | "oneOf" => member
                .as_array()
                .into_iter()
                .flatten()
                .for_each(|sub| keywords(sub, found)),
            "items"
            | "not"
            | "if"
            | "then"
            | "else"
            | "additionalProperties"
            | "propertyNames"
            | "contains" => keywords(member, found),
            _ => {}
        }
    }
}

#[test]
fn every_derived_schema_is_self_contained_and_checkable() {
    let schemas = schemas().unwrap();
    for tool in &surface().tools {
        for (which, derived) in [
            ("input", schemas.input_schema(tool)),
            ("output", schemas.output_schema(tool)),
        ] {
            let derived = derived.unwrap_or_else(|error| panic!("{} {which}: {error}", tool.tool));
            assert_eq!(
                derived["type"], "object",
                "{} {which} is an object schema",
                tool.tool
            );
            let mut found = Vec::new();
            references(&derived, &mut found);
            for reference in found {
                let pointer = reference
                    .strip_prefix('#')
                    .unwrap_or_else(|| panic!("{} {which}: {reference} leaves", tool.tool));
                assert!(pointer.starts_with("/$defs/"), "{reference}");
                assert!(
                    derived.pointer(pointer).is_some(),
                    "{} {which}: {reference}",
                    tool.tool
                );
            }
            if which == "input" {
                let mut used = BTreeSet::new();
                keywords(&derived, &mut used);
                for keyword in used {
                    assert!(
                        KEYWORDS.contains(&keyword.as_str()),
                        "{}: the argument check doesn't evaluate {keyword}",
                        tool.tool
                    );
                }
                assert_eq!(
                    derived["additionalProperties"], false,
                    "{} takes no member it doesn't declare",
                    tool.tool
                );
                assert!(validate(&derived, &json!({"unexpected_member": true})).is_err());
            }
        }
    }
}

#[test]
fn every_pattern_the_argument_check_meets_compiles() {
    let schemas = schemas().unwrap();
    fn patterns(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(object) => {
                for (key, member) in object {
                    if key == "pattern"
                        && let Value::String(pattern) = member
                    {
                        found.insert(pattern.clone());
                    } else {
                        patterns(member, found);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| patterns(item, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    for tool in &surface().tools {
        patterns(&schemas.input_schema(tool).unwrap(), &mut found);
    }
    assert!(!found.is_empty());
    for pattern in found {
        assert!(Pattern::compile(&pattern).is_some(), "{pattern}");
    }
}

#[test]
fn a_json_input_may_hold_null_within_it_but_never_be_null() {
    let tool = surface().tool("run_request").unwrap();
    let derived = schemas().unwrap().input_schema(tool).unwrap();
    let arguments = |value: Value| {
        json!({
            "command": "work/weekly-report",
            "inputs": {"areas": value},
            "expected_schema_digest": null,
            "request_id": "8c1e5a40-2b77-4d19-9f63-a0d4e2b81577",
        })
    };
    for within in [
        json!({"a": null}),
        json!([1, null]),
        json!({"a": [{"b": null}]}),
    ] {
        assert_eq!(
            validate(&derived, &arguments(within.clone())),
            Ok(()),
            "{within}"
        );
    }
    let refused = validate(&derived, &arguments(Value::Null)).unwrap_err();
    assert_eq!(refused.pointer, "/inputs/areas");
}

#[test]
fn the_guidance_document_carries_every_section_once_in_the_registry_order() {
    let mut server = initialized(Fake::with_operations(&["command.list"]));
    let answer = fake::call(&mut server, "guidance_get", json!({"sections": "all"}));
    let result = &answer[0]["result"];
    assert_eq!(result["isError"], false);
    let document = &result["structuredContent"]["result"];
    let ids: Vec<&str> = document["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["id"].as_str().unwrap())
        .collect();
    let registered: Vec<&str> = surface()
        .guidance_sections
        .iter()
        .map(|section| section.id.as_str())
        .collect();
    assert_eq!(ids, registered);
    assert_eq!(
        document["session"]["tools"],
        json!(["command_list", "command_validate", "guidance_get"])
    );
    let recipes = spec_json("environment/recipes.json").unwrap();
    let data = &document["sections"][ids
        .iter()
        .position(|id| *id == "agent_cli_recipes")
        .unwrap()]["data"];
    assert_eq!(data, &recipes, "the recipes reach the agent unchanged");
    // Each section carries the prose its owning area holds, never the registry's summary.
    for (section, registered) in document["sections"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&surface().guidance_sections)
    {
        let file = spec_text(&format!(
            "{}/guidance/{}.md",
            registered.owner, registered.id
        ))
        .unwrap();
        let (title, text) = file.split_once('\n').unwrap();
        assert_eq!(
            section["title"],
            title.trim_start_matches("# "),
            "{}",
            registered.id
        );
        assert_eq!(section["text"], text.trim(), "{}", registered.id);
    }
    let tool = surface().tool("guidance_get").unwrap();
    let output = schemas().unwrap().output_schema(tool).unwrap();
    validate(&output, &result["structuredContent"]).unwrap();
}

#[test]
fn guidance_comes_as_contents_then_the_sections_asked_for() {
    let mut server = initialized(Fake::with_operations(&["command.list"]));
    let tool = surface().tool("guidance_get").unwrap();
    let output = schemas().unwrap().output_schema(tool).unwrap();
    let registered: Vec<&str> = surface()
        .guidance_sections
        .iter()
        .map(|section| section.id.as_str())
        .collect();
    let ids = |document: &Value, member: &str| -> Vec<String> {
        document[member]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap().to_owned())
            .collect()
    };

    // Without sections, the contents alone: every section listed, none carried.
    let contents = fake::call(&mut server, "guidance_get", json!({}));
    let body = &contents[0]["result"]["structuredContent"];
    validate(&output, body).unwrap();
    assert_eq!(ids(&body["result"], "contents"), registered);
    assert!(ids(&body["result"], "sections").is_empty());
    assert_eq!(body["result"]["overcoil_guidance"], 2);
    assert_eq!(
        body["result"]["session"]["tools"],
        json!(["command_list", "command_validate", "guidance_get"])
    );

    // Named sections come in the registry's order, whatever order they were asked in.
    let some = fake::call(
        &mut server,
        "guidance_get",
        json!({"sections": ["limits", "approval"]}),
    );
    let body = &some[0]["result"]["structuredContent"];
    validate(&output, body).unwrap();
    assert_eq!(ids(&body["result"], "sections"), ["approval", "limits"]);
    assert_eq!(ids(&body["result"], "contents"), registered);

    // A section the registry doesn't hold is refused, and nothing is returned.
    let unknown = fake::call(
        &mut server,
        "guidance_get",
        json!({"sections": ["approval", "everything"]}),
    );
    let result = &unknown[0]["result"];
    assert_eq!(result["isError"], true, "{result}");
    let error = &result["structuredContent"]["error"];
    assert_eq!(error["code"], "invalid_params");
    assert_eq!(error["field"], "/params/sections");
    assert_eq!(
        error["details"],
        json!({"unknown_sections": ["everything"]})
    );
    assert_eq!(error["next_step"]["action"], "fix_request");

    // The argument is all or a list of ids; anything else is a fault in the MCP layer.
    for refused in [
        json!("every"),
        json!([]),
        json!(["states", "states"]),
        json!(3),
    ] {
        let answer = fake::call(&mut server, "guidance_get", json!({"sections": refused}));
        assert_eq!(
            answer[0]["error"]["code"],
            codes::INVALID_PARAMS,
            "{refused}"
        );
    }
    assert!(
        server.backend().sent.is_empty(),
        "guidance reaches no runtime"
    );
}

#[test]
fn initialize_answers_with_the_revision_and_the_orientation() {
    for (asked, answered) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2024-11-05", "2025-11-25"),
    ] {
        let mut server = Server::new(Fake::with_operations(&[]), "test");
        let answer = server.handle(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": asked, "capabilities": {},
                       "clientInfo": {"name": "codex-mcp-client", "version": "0.154.0"}}
        }));
        let result = &answer[0]["result"];
        assert_eq!(result["protocolVersion"], answered);
        assert_eq!(result["capabilities"]["tools"]["listChanged"], true);
        assert!(result["capabilities"].get("resources").is_none());
        assert!(result["capabilities"].get("prompts").is_none());
        assert_eq!(
            result["instructions"].as_str().unwrap(),
            overcoil_integrations::mcp::guidance::orientation()
        );
        assert_eq!(server.backend().opened[0]["name"], "codex-mcp-client");
    }
}

#[test]
fn faults_in_the_mcp_layer_are_json_rpc_errors() {
    let mut server = Server::new(Fake::with_operations(&every_operation()), "test");
    let early = server.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    assert_eq!(early[0]["error"]["code"], codes::INVALID_REQUEST);
    let mut server = initialized(Fake::with_operations(&every_operation()));
    let unknown = server.handle(json!({"jsonrpc": "2.0", "id": 2, "method": "resources/list"}));
    assert_eq!(unknown[0]["error"]["code"], codes::METHOD_NOT_FOUND);
    let garbage = server.handle_line("{not json");
    assert_eq!(garbage[0]["error"]["code"], codes::PARSE_ERROR);
    assert!(
        server
            .handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .is_empty()
    );
    let ping = server.handle(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
    assert_eq!(ping[0]["result"], json!({}));
    assert!(server.backend().sent.is_empty());
}

#[test]
fn tools_carry_no_annotations_and_every_tool_has_both_schemas() {
    let mut server = initialized(Fake::with_operations(&every_operation()));
    let (_, result) = tool_names(&mut server);
    for tool in result["tools"].as_array().unwrap() {
        assert!(tool.get("annotations").is_none());
        assert!(tool["inputSchema"].is_object() && tool["outputSchema"].is_object());
    }
}

#[test]
fn an_approved_enrollment_changes_the_list_once() {
    let greeted = [
        "session.authenticate",
        "client.enroll.begin",
        "client.enroll.status",
    ];
    let mut server = initialized(Fake::with_operations(&greeted));
    let (before, _) = tool_names(&mut server);
    assert_eq!(
        before,
        ["client_enroll_status", "command_validate", "guidance_get"]
    );
    server.backend_mut().responses.push_back(
        serde_json::from_value(json!({
            "protocol": 1, "type": "response", "id": "1", "ok": true,
            "result": {"state": "approved", "expires_at": "2026-09-16T09:10:00Z",
                       "principal": null, "note": null}
        }))
        .unwrap(),
    );
    let enrolled = every_operation();
    server.backend_mut().standing = Some(Standing {
        operations: enrolled.iter().map(|op| (*op).to_owned()).collect(),
        ..Standing::default()
    });
    let answer = fake::call(&mut server, "client_enroll_status", json!({"wait_ms": 0}));
    assert_eq!(answer.len(), 2, "{answer:?}");
    assert_eq!(answer[1]["method"], "notifications/tools/list_changed");
    let sent = &server.backend().sent[0];
    assert_eq!(
        sent.params,
        json!({"wait_ms": 0}).as_object().unwrap().clone()
    );
    let again = fake::call(&mut server, "command_list", json!({}));
    assert_eq!(again.len(), 1, "no second notification: {again:?}");
}

#[test]
fn a_closed_session_keeps_its_tools_and_answers_with_the_runtimes_error() {
    let mut server = initialized(Fake::with_operations(&every_operation()));
    let (before, _) = tool_names(&mut server);
    server.backend_mut().standing = None;
    let (after, _) = tool_names(&mut server);
    assert_eq!(before, after);
    let answer = fake::call(&mut server, "command_list", json!({}));
    let body = &answer[0]["result"]["structuredContent"];
    assert_eq!(answer[0]["result"]["isError"], true);
    assert_eq!(body["error"]["code"], "runtime_unavailable");
    assert_eq!(body["error"]["details"]["reason"], "connection_closed");
}

#[test]
fn no_tool_name_or_argument_reaches_a_human_decision() {
    // No tool is an approval-endpoint operation, even when a session were to list them all.
    let mut every: Vec<&str> = every_operation();
    // Exercise these schema decisions too until the protocol names them.
    const ELIGIBILITY_DECISIONS: [&str; 2] = ["decision.eligibility", "eligibility.list"];
    let mut approval_only = APPROVAL_ONLY.to_vec();
    approval_only.extend(ELIGIBILITY_DECISIONS);
    // Offer the pending output names from the fake as well. Remove this list when the
    // protocol reader classifies them as approval-only.
    const PENDING_OUTPUT_DECISIONS: [&str; 2] = [
        "decision.register_output_folder",
        "decision.remove_output_folder",
    ];
    for name in PENDING_OUTPUT_DECISIONS {
        assert!(!APPROVAL_ONLY.contains(&name));
        approval_only.push(name);
    }
    every.extend(approval_only.iter().copied());
    let mut server = initialized(Fake::with_operations(&every));
    let (offered, _) = tool_names(&mut server);
    let decisions = spec_json("policy/decisions.schema.json").unwrap();
    let decision_ops: Vec<String> = decisions["$defs"]["operations"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert!(!decision_ops.is_empty());
    for op in ELIGIBILITY_DECISIONS {
        assert!(!APPROVAL_ONLY.contains(&op), "{op} is implemented");
        assert!(decision_ops.iter().any(|value| value == op), "{op}");
    }
    assert_eq!(approval_only.len(), decision_ops.len());
    for name in &approval_only {
        assert!(decision_ops.iter().any(|op| op == name));
    }
    for op in &decision_ops {
        assert!(
            approval_only.contains(&op.as_str()),
            "{op} is approval-only"
        );
        let name = tool_name(op);
        assert!(!offered.contains(&name), "{name} is offered");
        assert!(surface().tool(&name).is_none(), "{name} is registered");
        let answer = fake::call(&mut server, &name, json!({}));
        assert_eq!(answer[0]["error"]["code"], codes::INVALID_PARAMS, "{name}");
    }
    // Names an agent might guess for a human decision are unknown too.
    for guessed in [
        "command_approve",
        "approve",
        "grant_secret",
        "schedule_enable",
        "client_enroll_begin",
        "client_enroll_approve",
        "root_register",
        "output_folder_register",
        "output_folder_remove",
        "profile_approve",
        "request_approve",
        "request_decline",
        "request_answer",
        "run_confirm",
        "lockdown_recover",
    ] {
        let answer = fake::call(&mut server, guessed, json!({}));
        assert_eq!(
            answer[0]["error"]["code"],
            codes::INVALID_PARAMS,
            "{guessed}"
        );
    }
    // No tool takes a member that could carry a decision, a token or a key. `request_create`'s
    // `decision` is the one exception: it names what the client asks the person for, a request
    // that decides nothing until the person answers it in the app (`spec/policy/decisions.md`,
    // requests), and it carries no presence.
    let schemas = schemas().unwrap();
    let asking = surface().tool("request_create").unwrap();
    let asked = schemas.input_schema(asking).unwrap();
    assert_eq!(asked["properties"]["decision"], json!({"type": "object"}));
    assert!(asked["properties"].get("presence").is_none());
    for tool in &surface().tools {
        let input = schemas.input_schema(tool).unwrap();
        let mut declared = input["properties"].as_object().cloned().unwrap_or_default();
        if tool.tool == "request_create" {
            declared.remove("decision");
        }
        for member in [
            "approve",
            "approved",
            "presence",
            "token",
            "confirmation_token",
            "principal_id",
            "proof",
            "key",
            "decision",
        ] {
            assert!(
                !declared.contains_key(member),
                "{} declares {member}",
                tool.tool
            );
            let mut arguments = json!({});
            arguments[member] = json!(true);
            let answer = fake::call(&mut server, &tool.tool, arguments);
            assert_eq!(
                answer[0]["error"]["code"],
                codes::INVALID_PARAMS,
                "{} took {member}",
                tool.tool
            );
        }
    }
    // Everything above was refused before anything reached the runtime.
    assert!(
        server.backend().sent.is_empty(),
        "{:?}",
        server.backend().sent
    );
}

#[test]
fn command_validate_passes_its_mode_and_the_schema_admits_only_the_two() {
    let mut server = initialized(Fake::default());
    for (arguments, _) in [
        (json!({"content": "x"}), "file by default"),
        (json!({"content": "x", "mode": "file"}), "file"),
        (json!({"content": "x", "mode": "create"}), "create"),
    ] {
        let answer = call(&mut server, "command_validate", arguments);
        assert_eq!(answer[0]["result"]["isError"], false, "{answer:?}");
    }
    assert_eq!(
        server.backend().validated,
        [ValidateMode::File, ValidateMode::File, ValidateMode::Create]
    );
    let refused = call(
        &mut server,
        "command_validate",
        json!({"content": "x", "mode": "update"}),
    );
    assert_eq!(refused[0]["error"]["code"], codes::INVALID_PARAMS);
    assert_eq!(server.backend().validated.len(), 3);
    assert!(server.backend().sent.is_empty());
}

/// The problem log's two tools: offered with the observing operations a session holds, each with
/// the registry's title and description, which send the agent to them to learn why something
/// didn't run or was refused and leave what only the person decides to the app; their arguments
/// reach the runtime unchanged once the derived schema admits them, and a malformed problem ID
/// reaches none.
#[test]
fn the_problem_log_is_read_through_its_two_tools() {
    let mut server = initialized(Fake::with_operations(&["command.list", "problem.list"]));
    let (names, _) = tool_names(&mut server);
    assert!(names.contains(&"problem_list".to_owned()), "{names:?}");
    assert!(!names.contains(&"problem_show".to_owned()), "{names:?}");

    let mut backend = Fake::with_operations(&every_operation());
    let listing = json!({"items": [], "next_cursor": null});
    backend.responses.push_back(
        serde_json::from_value(json!({
            "protocol": PROTOCOL_VERSION, "type": "response", "id": "1", "ok": true,
            "result": listing
        }))
        .unwrap(),
    );
    let mut server = initialized(backend);
    let (_, result) = tool_names(&mut server);
    let registry = spec_json("mcp/surface.json").unwrap();
    for name in ["problem_list", "problem_show"] {
        let offered = result["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap();
        let registered = registry["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["tool"] == name)
            .unwrap();
        assert_eq!(offered["title"], registered["title"], "{name}");
        assert_eq!(offered["description"], registered["description"], "{name}");
        let description = offered["description"].as_str().unwrap();
        assert!(
            description.contains("what only the person decides, they decide in the app"),
            "{name}: {description}"
        );
    }
    let list = result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "problem_list")
        .unwrap();
    assert!(
        list["description"]
            .as_str()
            .unwrap()
            .contains("Use it to find out why something didn't run or was refused."),
        "{}",
        list["description"]
    );
    // The input schema takes every kind and state the operation takes, and nothing else.
    let input = schemas()
        .unwrap()
        .input_schema(surface().tool("problem_list").unwrap())
        .unwrap();
    assert_eq!(list["inputSchema"], input);
    let every = json!({
        "kinds": ["decision_refused", "run_rejected", "run_failed", "occurrence_blocked"],
        "command": null, "state": "resolved", "page": {"limit": 200, "cursor": null}
    });
    validate(&input, &every).unwrap();
    for refused in [
        json!({"kinds": ["run"]}),
        json!({"kinds": []}),
        json!({"state": "closed"}),
        json!({"run_id": "run_01j8x5d0b2c4d6e8f0g2h4j6k8"}),
    ] {
        assert!(validate(&input, &refused).is_err(), "{refused}");
    }

    let arguments =
        json!({"kinds": ["run_failed"], "command": "personal/log-report", "state": "all"});
    let answer = fake::call(&mut server, "problem_list", arguments.clone());
    let result = &answer[0]["result"];
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["structuredContent"]["result"], listing);
    let sent = &server.backend().sent;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].op, "problem.list");
    assert_eq!(Value::Object(sent[0].params.clone()), arguments);
    assert_eq!(sent[0].request_id, None);
    let tool = surface().tool("problem_list").unwrap();
    validate(
        &schemas().unwrap().output_schema(tool).unwrap(),
        &result["structuredContent"],
    )
    .unwrap();

    // A problem ID of another form, or a member the operation doesn't take, is a fault in the MCP
    // layer that reaches no runtime.
    for refused in [
        json!({"problem_id": "prb_X"}),
        json!({"problem_id": "prb_01j8x7a0b2c4d6e8f0g2h4j6k8", "resolve": true}),
        json!({}),
    ] {
        let answer = fake::call(&mut server, "problem_show", refused.clone());
        assert_eq!(
            answer[0]["error"]["code"],
            codes::INVALID_PARAMS,
            "{refused}: {answer:?}"
        );
    }
    assert_eq!(server.backend().sent.len(), 1, "no refused call was sent");
}

/// The guidance section that teaches the problem log is served, and every tool it names is one
/// the registry holds.
#[test]
fn the_problems_guidance_names_only_registered_tools() {
    let mut server = initialized(Fake::with_operations(&every_operation()));
    let answer = fake::call(
        &mut server,
        "guidance_get",
        json!({"sections": ["problems"]}),
    );
    let document = &answer[0]["result"]["structuredContent"]["result"];
    let section = &document["sections"][0];
    assert_eq!(section["id"], "problems");
    let text = section["text"].as_str().unwrap();
    let file = spec_text("protocol/guidance/problems.md").unwrap();
    assert_eq!(text, file.split_once('\n').unwrap().1.trim());
    let tools: BTreeSet<&str> = surface()
        .tools
        .iter()
        .map(|tool| tool.tool.as_str())
        .collect();
    // The tools the section tells an agent to call.
    for tool in ["problem_list", "app_open"] {
        assert!(text.contains(&format!("`{tool}`")), "{tool}");
        assert!(tools.contains(tool), "{tool} is not a registered tool");
    }
    let offered: Vec<&str> = document["session"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool.as_str().unwrap())
        .collect();
    assert!(offered.contains(&"problem_list") && offered.contains(&"problem_show"));
}
