//! The MCP server: JSON-RPC 2.0 messages in, JSON-RPC messages out, one line each, over a
//! [`Backend`] that holds the protocol session (`spec/mcp/tools.md`, `errors.md`).
//!
//! The server never reads or writes a stream itself, so the `overcoil mcp` process and the tests
//! drive the same code. It handles one message at a time: a tool call is one protocol request,
//! answered before the next message is read.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use overcoil_protocol::envelope::{ProtocolError, Response};

use super::errors::{self, Unreachable};
use super::guidance::{self, Selection, Standing};
use super::schemas::{DeriveError, schemas};
use super::surface::{SchemaKind, Tool, surface};
use super::validate::validate;

/// The MCP revisions the server speaks, newest first (`spec/mcp/clients.md`).
pub const MCP_REVISIONS: &[&str] = &["2025-11-25", "2025-06-18"];

/// JSON-RPC error codes the server answers with (`spec/mcp/errors.md`).
pub mod codes {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
}

/// Why a protocol call produced no response.
#[derive(Debug, Clone, PartialEq)]
pub enum CallFailure {
    /// The runtime can't be reached, or the connection ended mid-call: `runtime_unavailable`.
    Unreachable(Unreachable),
    /// The runtime ended or refused the session, and this is its error. It answers every call
    /// from now on, except `runtime_starting`, after which the next call connects again.
    Closed(Box<ProtocolError>),
    /// A defect in the adapter: `internal_error`, named by the incident.
    Internal { incident: String, message: String },
}

/// The protocol side of the adapter: one principal's session with the runtime.
pub trait Backend {
    /// Opens the session once the MCP client introduced itself, with its `clientInfo` as the
    /// claims. A failure is kept and reported by the next [`Backend::connect`] or call.
    fn open(&mut self, client_info: &Map<String, Value>);

    /// Opens a session when there is none, as the first call after an unreachable runtime does.
    fn connect(&mut self) -> Result<(), CallFailure>;

    /// The session's standing, or none while no session is open.
    fn standing(&self) -> Option<Standing>;

    /// Sends one request and waits for its response. The backend fills the members the
    /// registry says it supplies.
    fn call(
        &mut self,
        op: &str,
        params: Map<String, Value>,
        request_id: Option<&str>,
    ) -> Result<Response, CallFailure>;

    /// `command_validate`: `overcoil check` and `overcoil format` on content the agent holds,
    /// offline, as a whole command file or as creation content (`spec/mcp/tools.md`). The
    /// result is a `format_result`.
    fn validate(
        &mut self,
        content: &str,
        source: &str,
        mode: ValidateMode,
    ) -> Result<Map<String, Value>, Box<ProtocolError>>;
}

/// What `command_validate` judges content as: its `mode` argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidateMode {
    /// A whole command file, as `overcoil check` reads one.
    File,
    /// Creation content: a command file without its `id`, as `proposal_create` takes it.
    Create,
}

impl ValidateMode {
    /// The mode an argument names; the input schema admits only these, and `file` when absent.
    pub fn from_argument(argument: Option<&str>) -> Self {
        match argument {
            Some("create") => Self::Create,
            _ => Self::File,
        }
    }
}

/// A tool's definition as `tools/list` returns it.
#[derive(Debug, Clone)]
struct Definition {
    tool: &'static Tool,
    input: Value,
    output: Value,
    /// Whether the operation is deduplicated, so its `request_id` argument is the envelope's
    /// rather than a member of its params (`spec/mcp/tools.md`, rule 3).
    deduplicated: bool,
}

/// The MCP server over one backend.
pub struct Server<B> {
    backend: B,
    version: String,
    definitions: BTreeMap<String, Definition>,
    initialized: bool,
    /// The operations of the last session the backend held, which the server keeps offering
    /// after the runtime closed it.
    operations: Vec<String>,
    /// The tool names the client was last told about.
    advertised: Vec<String>,
}

impl<B: Backend> Server<B> {
    /// A server reporting `version` in its `serverInfo`. A tool whose schemas can't be derived
    /// is left out, which the surface tests rule out for every registered tool.
    pub fn new(backend: B, version: &str) -> Self {
        let mut definitions = BTreeMap::new();
        for tool in &surface().tools {
            if let Ok(definition) = define(tool) {
                definitions.insert(tool.tool.clone(), definition);
            }
        }
        Self {
            backend,
            version: version.to_owned(),
            definitions,
            initialized: false,
            operations: Vec::new(),
            advertised: Vec::new(),
        }
    }

    /// The backend, for a test to inspect.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// The backend, for a test to change.
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Handles one line from the client and returns the messages to write, each one line.
    pub fn handle_line(&mut self, line: &str) -> Vec<Value> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        match serde_json::from_str::<Value>(line) {
            Ok(message) => self.handle(message),
            Err(_) => vec![error_response(
                Value::Null,
                codes::PARSE_ERROR,
                "The message is not JSON.",
                None,
            )],
        }
    }

    /// Handles one message.
    pub fn handle(&mut self, message: Value) -> Vec<Value> {
        let Value::Object(message) = message else {
            return vec![error_response(
                Value::Null,
                codes::INVALID_REQUEST,
                "A message is one JSON-RPC object.",
                None,
            )];
        };
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response to a request the server never sends, or no message at all.
            return match id {
                Some(id) if !message.contains_key("result") && !message.contains_key("error") => {
                    vec![error_response(
                        id,
                        codes::INVALID_REQUEST,
                        "A request names a method.",
                        None,
                    )]
                }
                _ => Vec::new(),
            };
        };
        let params = message
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let Some(id) = id else {
            // Notifications ask for no answer, and none changes what the server does.
            return Vec::new();
        };
        let mut out = Vec::new();
        let answer = match method {
            "initialize" => self.initialize(&params),
            "ping" => Ok(json!({})),
            _ if !self.initialized => Err((
                codes::INVALID_REQUEST,
                "Initialize the session first.".to_owned(),
                None,
            )),
            "tools/list" => Ok(self.tools_list()),
            "tools/call" => self.tools_call(&params),
            _ => Err((
                codes::METHOD_NOT_FOUND,
                format!("{method} is not a method this server implements."),
                None,
            )),
        };
        out.push(match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message, data)) => error_response(id, code, &message, data),
        });
        if self.initialized && method != "initialize" && method != "tools/list" {
            let offered = self.offered_names();
            if offered != self.advertised {
                self.advertised = offered;
                out.push(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
            }
        }
        out
    }

    fn initialize(&mut self, params: &Map<String, Value>) -> Answer {
        if self.initialized {
            return Err((
                codes::INVALID_REQUEST,
                "The session is already initialized.".to_owned(),
                None,
            ));
        }
        let asked = params.get("protocolVersion").and_then(Value::as_str);
        let revision = asked
            .filter(|asked| MCP_REVISIONS.contains(asked))
            .unwrap_or(MCP_REVISIONS[0]);
        let client_info = params
            .get("clientInfo")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        self.backend.open(&client_info);
        self.initialized = true;
        self.advertised = self.offered_names();
        Ok(json!({
            "protocolVersion": revision,
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "overcoil", "title": "Overcoil", "version": self.version},
            "instructions": guidance::orientation(),
        }))
    }

    /// The operations the session offers tools for: the current session's, else the last one's.
    fn operations(&mut self) -> Vec<String> {
        if let Some(standing) = self.backend.standing() {
            self.operations = standing.operations;
        }
        self.operations.clone()
    }

    fn offered(&mut self) -> Vec<&'static Tool> {
        let operations = self.operations();
        surface()
            .offered(&operations)
            .into_iter()
            .filter(|tool| self.definitions.contains_key(&tool.tool))
            .collect()
    }

    fn offered_names(&mut self) -> Vec<String> {
        self.offered()
            .into_iter()
            .map(|tool| tool.tool.clone())
            .collect()
    }

    fn tools_list(&mut self) -> Value {
        let tools: Vec<Value> = self
            .offered()
            .into_iter()
            .filter_map(|tool| self.definitions.get(&tool.tool))
            .map(|definition| {
                json!({
                    "name": definition.tool.tool,
                    "title": definition.tool.title,
                    "description": definition.tool.description,
                    "inputSchema": definition.input,
                    "outputSchema": definition.output,
                })
            })
            .collect();
        self.advertised = self.offered_names();
        json!({"tools": tools})
    }

    fn tools_call(&mut self, params: &Map<String, Value>) -> Answer {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err((
                codes::INVALID_PARAMS,
                "tools/call names a tool.".to_owned(),
                None,
            ));
        };
        let unknown = || {
            Err((
                codes::INVALID_PARAMS,
                format!("{name} is not a tool this server offers."),
                None,
            ))
        };
        let Some(definition) = self.definitions.get(name).cloned() else {
            return unknown();
        };
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(arguments) => arguments.clone(),
        };
        if let Err(failure) = validate(&definition.input, &arguments) {
            return Err((
                codes::INVALID_PARAMS,
                format!(
                    "The arguments don't match {name}'s input schema at {:?}: {}.",
                    failure.pointer, failure.reason
                ),
                Some(json!({"pointer": failure.pointer})),
            ));
        }
        let Value::Object(mut arguments) = arguments else {
            return unknown();
        };
        let tool = definition.tool;
        if tool.schema == SchemaKind::Adapter {
            return Ok(self.adapter_tool(tool, &arguments));
        }
        let is_offered = |server: &mut Self| {
            server
                .offered()
                .iter()
                .any(|offered| offered.tool == tool.tool)
        };
        if !is_offered(self) {
            if self.backend.standing().is_some() {
                return unknown();
            }
            if let Err(failure) = self.backend.connect() {
                return Ok(call_result(failure_body(failure)));
            }
            if !is_offered(self) {
                return unknown();
            }
        }
        // Only a deduplicated operation's `request_id` is the envelope's; any other operation's,
        // such as `request.status`'s, names something in its params and stays there.
        let request_id = if definition.deduplicated {
            match arguments.remove("request_id") {
                Some(Value::String(request_id)) => Some(request_id),
                _ => None,
            }
        } else {
            None
        };
        let body = match self
            .backend
            .call(&tool.op, arguments, request_id.as_deref())
        {
            Ok(response) => response_body(response),
            Err(failure) => failure_body(failure),
        };
        Ok(call_result(body))
    }

    fn adapter_tool(&mut self, tool: &Tool, arguments: &Map<String, Value>) -> Value {
        let body = match tool.op.as_str() {
            "guidance.get" => {
                let selection = Selection::from_argument(arguments.get("sections"));
                let unknown = guidance::unknown_sections(&selection);
                if unknown.is_empty() {
                    let standing = self.backend.standing().unwrap_or_default();
                    let tools = self.offered_names();
                    ok_body(guidance::document(&standing, &tools, &selection))
                } else {
                    error_body(errors::unknown_sections(&unknown), None, None)
                }
            }
            "command.validate" => {
                let content = arguments
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let source = arguments
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("request");
                let mode =
                    ValidateMode::from_argument(arguments.get("mode").and_then(Value::as_str));
                match self.backend.validate(content, source, mode) {
                    Ok(result) => ok_body(result),
                    Err(error) => error_body(*error, None, None),
                }
            }
            other => error_body(
                errors::internal_error(
                    "adapter_operation",
                    &format!("{other} has no implementation in this adapter."),
                ),
                None,
                None,
            ),
        };
        call_result(body)
    }
}

type Answer = Result<Value, (i64, String, Option<Value>)>;

fn define(tool: &'static Tool) -> Result<Definition, DeriveError> {
    let schemas = schemas()?;
    Ok(Definition {
        tool,
        input: schemas.input_schema(tool)?,
        output: schemas.output_schema(tool)?,
        deduplicated: schemas.deduplicated(&tool.op)?,
    })
}

fn error_response(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({"code": code, "message": message});
    if let (Some(data), Some(object)) = (data, error.as_object_mut()) {
        object.insert("data".to_owned(), data);
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn ok_body(result: Map<String, Value>) -> Value {
    json!({
        "ok": true,
        "result": result,
        "error": null,
        "request_id": null,
        "deduplicated": null,
    })
}

fn error_body(
    error: ProtocolError,
    request_id: Option<String>,
    deduplicated: Option<bool>,
) -> Value {
    json!({
        "ok": false,
        "result": null,
        "error": error,
        "request_id": request_id,
        "deduplicated": if request_id.is_some() { deduplicated.or(Some(false)) } else { None },
    })
}

/// The tool result body for what the runtime answered, carried unchanged.
fn response_body(response: Response) -> Value {
    let request_id = response.request_id;
    let deduplicated = request_id
        .as_ref()
        .map(|_| response.deduplicated.unwrap_or(false));
    if response.ok {
        json!({
            "ok": true,
            "result": response.result.unwrap_or_default(),
            "error": null,
            "request_id": request_id,
            "deduplicated": deduplicated,
        })
    } else {
        let error = response.error.unwrap_or_else(|| {
            errors::internal_error("protocol", "The runtime refused without an error.")
        });
        error_body(error, request_id, deduplicated)
    }
}

fn failure_body(failure: CallFailure) -> Value {
    let error = match failure {
        CallFailure::Unreachable(reason) => errors::runtime_unavailable(reason),
        CallFailure::Closed(error) => *error,
        CallFailure::Internal { incident, message } => errors::internal_error(&incident, &message),
    };
    error_body(error, None, None)
}

/// A `tools/call` result: the body as `structuredContent`, mirrored as one text block holding
/// exactly its JSON, with `isError` when it reports an error.
fn call_result(body: Value) -> Value {
    let is_error = body.get("ok") != Some(&Value::Bool(true));
    let text = serde_json::to_string(&body).unwrap_or_default();
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": body,
        "isError": is_error,
    })
}
