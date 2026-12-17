//! A scripted MCP client for `overcoil mcp`, running the adapter on another thread over a pipe,
//! and the two hosts it can play (`spec/mcp/clients.md`): the supported client and the
//! compatibility client, each sending what that document records it sending. A behavior the
//! document leaves unverified is played the way that asks least of the server, so a test passes
//! only when the server needs nothing the host was not seen to do.

use std::ffi::OsString;
use std::io::{PipeWriter, Write};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use overcoil_app::approval::ApprovalClient;
use overcoil_cli::{Environment, Host, Streams, run_cli};
use overcoil_protocol::decisions::{DecisionChallengeParams, EnrollmentDecision};
use overcoil_protocol::ops::Capability;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceMethod};

use super::base_command;
use super::runtime::{Fixture, ROOT_ID};

/// An MCP host as a scripted client plays it.
#[derive(Debug, Clone, Copy)]
pub struct McpHost {
    /// The credential `overcoil mcp` is started with, through `--client`.
    pub credential: &'static str,
    /// The revision it offers in `initialize`.
    pub revision: &'static str,
    /// Its `clientInfo`, as JSON.
    pub client_info: &'static str,
    /// Whether it asks for the next page of `tools/list` when a page carries `nextCursor`.
    pub follows_cursors: bool,
    /// Whether it lists the tools again after `notifications/tools/list_changed`.
    pub relists_on_change: bool,
}

/// Claude Code 2.1.273, the supported client: `2025-11-25`, its `clientInfo`, and cursors
/// followed, as observed. Whether it lists again after `list_changed` is not recorded; it is
/// played as listing again, the way the adapter's own guidance expects.
pub const CLAUDE_CODE: McpHost = McpHost {
    credential: "claude-code",
    revision: "2025-11-25",
    client_info: r#"{"name": "claude-code", "title": "Claude Code", "version": "2.1.273"}"#,
    follows_cursors: true,
    relists_on_change: true,
};

/// Codex CLI 0.154.0, the compatibility client: `2025-06-18`, its `clientInfo`, and cursors not
/// followed, as observed. Whether it lists again after `list_changed` was never seen, so it is
/// played as never listing again.
pub const CODEX: McpHost = McpHost {
    credential: "codex",
    revision: "2025-06-18",
    client_info: r#"{"name": "codex-mcp-client", "title": "Codex", "version": "0.154.0"}"#,
    follows_cursors: false,
    relists_on_change: false,
};

pub const HOSTS: [McpHost; 2] = [CLAUDE_CODE, CODEX];

impl McpHost {
    pub fn client_info(&self) -> Value {
        serde_json::from_str(self.client_info).unwrap()
    }

    pub fn display_name(&self) -> String {
        self.client_info()["title"].as_str().unwrap().to_owned()
    }
}

/// A stream the adapter writes and the test reads while it runs.
#[derive(Clone, Default)]
pub struct Shared(pub Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Shared {
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// An MCP client talking to `overcoil mcp` running on another thread.
pub struct Mcp {
    stdin: Option<PipeWriter>,
    pub stdout: Shared,
    pub stderr: Shared,
    thread: Option<JoinHandle<i32>>,
    next_id: u64,
    /// The host this client plays.
    pub host: McpHost,
}

impl Mcp {
    /// Starts `overcoil mcp` as the default client, played as the supported host.
    pub fn start(host: Host) -> Self {
        Self::spawn(host, &[OsString::from("mcp")], CLAUDE_CODE)
    }

    /// Starts `overcoil mcp --client <credential>`, played as `mcp_host`.
    pub fn start_as(host: Host, mcp_host: McpHost) -> Self {
        Self::spawn(
            host,
            &[
                OsString::from("mcp"),
                OsString::from("--client"),
                OsString::from(mcp_host.credential),
            ],
            mcp_host,
        )
    }

    fn spawn(host: Host, arguments: &[OsString], mcp_host: McpHost) -> Self {
        let (reader, writer) = std::io::pipe().unwrap();
        let stdout = Shared::default();
        let stderr = Shared::default();
        let (out, err) = (stdout.clone(), stderr.clone());
        let arguments = arguments.to_vec();
        let thread = std::thread::spawn(move || {
            let mut reader = reader;
            let (mut out, mut err) = (out, err);
            run_cli(
                &arguments,
                &Environment::default(),
                &host,
                &mut Streams {
                    stdin: &mut reader,
                    stdout: &mut out,
                    stderr: &mut err,
                },
            )
        });
        Self {
            stdin: Some(writer),
            stdout,
            stderr,
            thread: Some(thread),
            next_id: 1,
            host: mcp_host,
        }
    }

    /// Every message the adapter wrote so far; each line must be one JSON-RPC message.
    pub fn messages(&self) -> Vec<Value> {
        let text = self.stdout.text();
        let complete = &text[..text.rfind('\n').map_or(0, |end| end + 1)];
        complete
            .lines()
            .map(|line| {
                let message: Value = serde_json::from_str(line).expect("one JSON message");
                assert_eq!(message["jsonrpc"], "2.0", "{line}");
                message
            })
            .collect()
    }

    /// Writes one line to the adapter as it is.
    pub fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
    }

    pub fn send(&mut self, message: &Value) {
        self.send_line(&message.to_string());
    }

    /// Waits for the message answering `id`.
    pub fn answer_to(&self, id: &Value, what: &str) -> Value {
        let started = Instant::now();
        loop {
            if let Some(found) = self
                .messages()
                .into_iter()
                .find(|message| message.get("id") == Some(id) && message.get("method").is_none())
            {
                return found;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "no answer to {what}: {}",
                self.stderr.text()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Sends a request and waits for the response with its ID.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = json!(self.next_id);
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.answer_to(&id, method)
    }

    /// `initialize` as the host sends it, then `notifications/initialized`.
    pub fn initialize(&mut self) -> Value {
        self.initialize_with(json!({}))
    }

    /// [`Mcp::initialize`], declaring `capabilities` as the client's.
    pub fn initialize_with(&mut self, capabilities: Value) -> Value {
        let answer = self.request(
            "initialize",
            json!({
                "protocolVersion": self.host.revision,
                "capabilities": capabilities,
                "clientInfo": self.host.client_info(),
            }),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        answer
    }

    /// The tools as the host reads them: every page when it follows cursors, the first page
    /// otherwise. Every definition is checked for what both revisions require of a tool.
    pub fn listed(&mut self) -> Vec<Value> {
        let mut tools = Vec::new();
        let mut cursor: Option<Value> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let answer = self.request("tools/list", params);
            let result = &answer["result"];
            tools.extend(result["tools"].as_array().unwrap().iter().cloned());
            match result.get("nextCursor") {
                Some(next) if self.host.follows_cursors && !next.is_null() => {
                    cursor = Some(next.clone());
                }
                _ => break,
            }
        }
        for tool in &tools {
            assert!(tool["name"].is_string(), "{tool}");
            assert!(tool["description"].is_string(), "{tool}");
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
            assert_eq!(tool["outputSchema"]["type"], "object", "{tool}");
        }
        tools
    }

    /// The names of the tools as the host reads them.
    pub fn tool_names(&mut self) -> Vec<String> {
        self.listed()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The tools on one `tools/list`, asserting that it carries no cursor.
    pub fn tools(&mut self) -> Vec<String> {
        let answer = self.request("tools/list", json!({}));
        assert!(answer["result"].get("nextCursor").is_none());
        answer["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// How many `notifications/tools/list_changed` the adapter sent so far.
    pub fn list_changes(&self) -> usize {
        self.messages()
            .iter()
            .filter(|message| message["method"] == "notifications/tools/list_changed")
            .count()
    }

    /// A tool call's result, checking that its text block mirrors its structured content.
    pub fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.call_with(json!({"name": name, "arguments": arguments}))
    }

    /// A `tools/call` with these params as they are, checked as [`Mcp::call`] checks.
    pub fn call_with(&mut self, params: Value) -> Value {
        let answer = self.request("tools/call", params);
        if let Some(result) = answer.get("result") {
            let content = result["content"].as_array().unwrap();
            assert_eq!(content.len(), 1, "{answer}");
            assert_eq!(content[0]["type"], "text");
            let text = content[0]["text"].as_str().unwrap();
            let mirrored: Value = serde_json::from_str(text).unwrap();
            assert_eq!(mirrored, result["structuredContent"]);
            assert!(result["isError"].is_boolean(), "{answer}");
        }
        answer
    }

    /// Closes stdin and returns the exit code.
    pub fn finish(mut self) -> i32 {
        drop(self.stdin.take());
        self.thread.take().unwrap().join().unwrap()
    }
}

pub fn app(fixture: &Fixture) -> ApprovalClient {
    let socket = fixture.running.as_ref().unwrap().approval_socket();
    ApprovalClient::connect(&socket, overcoil_runtime::platform::current_uid(), "test").unwrap()
}

/// Waits until the app sees a request under the name, and returns its enrollment ID and pairing
/// code.
pub fn pending(fixture: &Fixture, name: &str) -> (String, String) {
    let started = Instant::now();
    loop {
        let found = app(fixture)
            .pending_enrollments()
            .unwrap()
            .enrollments
            .into_iter()
            .find(|request| request.name == name);
        if let Some(request) = found {
            return (request.enrollment_id, request.pairing_code);
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no request");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The person approves the request with the MCP kind's capabilities and the fixture root
/// writable, as the app does: a challenge, the person's assertion, the decision.
pub fn approve(fixture: &Fixture, enrollment_id: &str) -> String {
    approve_with(fixture, enrollment_id, &[])
}

/// [`approve`], with more capabilities besides.
pub fn approve_with(fixture: &Fixture, enrollment_id: &str, more: &[Capability]) -> String {
    approve_named(fixture, enrollment_id, "mcp", more)
}

/// [`approve_with`], naming the client as the person names it in the app.
pub fn approve_named(
    fixture: &Fixture,
    enrollment_id: &str,
    name: &str,
    more: &[Capability],
) -> String {
    let mut app = app(fixture);
    let mut capabilities = vec![
        Capability::CatalogueRead,
        Capability::ProposalsWrite,
        Capability::RunsRequest,
        Capability::RunsObserveOwn,
        Capability::RunsCancelOwn,
        Capability::DiagnosticsRead,
    ];
    capabilities.extend_from_slice(more);
    let decision = EnrollmentDecision {
        enrollment_id: enrollment_id.to_owned(),
        name: name.to_owned(),
        capabilities,
        writable_roots: vec![ROOT_ID.to_owned()],
        grants: Vec::new(),
    };
    let issued = app
        .challenge_for(&DecisionChallengeParams::enroll_client(decision.clone()))
        .unwrap();
    let assertion = PresenceAssertion {
        presence_assertion: PRESENCE_ASSERTION_VERSION,
        challenge: issued.challenge.challenge,
        decision_fingerprint: issued.challenge.decision_fingerprint,
        method: PresenceMethod::Biometry,
        authenticated_at: issued.challenge.issued_at,
    };
    app.enroll_client(&decision, Some(assertion))
        .unwrap()
        .principal
        .principal_id
}

/// The base command without its ID and with another name: what an agent proposes.
pub fn without_id(name: &str) -> String {
    String::from_utf8(base_command())
        .unwrap()
        .replace("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "")
        .replace("name: base-command", &format!("name: {name}"))
}

pub fn body(answer: &Value) -> &Value {
    &answer["result"]["structuredContent"]
}
