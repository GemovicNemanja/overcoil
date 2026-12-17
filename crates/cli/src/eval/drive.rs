//! Driving the MCP server and recording what crosses it. A recording session is `overcoil mcp`'s
//! server over the same backend, with every message kept as a transcript entry: the live
//! harness's `serve` reads the agent's lines from stdin, and a scripted agent's calls are sent
//! from code (`spec/testing/authoring-eval.md`, Transcripts).

use std::io::Write;

use serde::Deserialize;
use serde_json::{Value, json};

use overcoil_integrations::mcp::server::{Backend, MCP_REVISIONS, Server};

use super::transcript::{Entry, Side, Transcript};
use crate::CLI_VERSION;

/// One tool call of a scripted agent.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptedCall {
    pub tool: String,
    #[serde(default = "empty_object")]
    pub arguments: Value,
}

fn empty_object() -> Value {
    json!({})
}

/// The MCP server with a recorder around it.
pub struct Session<B: Backend> {
    server: Server<B>,
    messages: Vec<Entry>,
    /// Where each entry is also written as one JSON line the moment it is recorded.
    sink: Option<Box<dyn Write>>,
    next_id: u64,
}

impl<B: Backend> Session<B> {
    pub fn new(backend: B) -> Self {
        Self {
            server: Server::new(backend, CLI_VERSION),
            messages: Vec::new(),
            sink: None,
            next_id: 1,
        }
    }

    /// Also writes every entry to `sink` as it is recorded, so a server that is stopped
    /// leaves what it saw.
    pub fn with_sink(mut self, sink: Box<dyn Write>) -> Self {
        self.sink = Some(sink);
        self
    }

    pub fn backend_mut(&mut self) -> &mut B {
        self.server.backend_mut()
    }

    fn record(&mut self, from: Side, message: Value) {
        let entry = Entry { from, message };
        if let Some(sink) = self.sink.as_mut() {
            // A transcript that can't be written loses entries, never the agent's answers.
            let _ = serde_json::to_writer(&mut *sink, &entry)
                .map_err(std::io::Error::other)
                .and_then(|()| sink.write_all(b"\n"))
                .and_then(|()| sink.flush());
        }
        self.messages.push(entry);
    }

    /// Hands one line from the agent to the server and returns what it answered. A line that is
    /// a JSON object is recorded as the agent's; the server's answers always are.
    pub fn exchange(&mut self, line: &str) -> Vec<Value> {
        if let Ok(message @ Value::Object(_)) = serde_json::from_str::<Value>(line.trim_end()) {
            self.record(Side::Agent, message);
        }
        let answers = self.server.handle_line(line);
        for answer in &answers {
            self.record(Side::Server, answer.clone());
        }
        answers
    }

    /// Sends a request and returns the response with its ID, or null when none came.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.exchange(&line.to_string())
            .into_iter()
            .find(|answer| answer.get("id") == Some(&json!(id)))
            .unwrap_or(Value::Null)
    }

    pub fn notify(&mut self, method: &str) {
        let line = json!({"jsonrpc": "2.0", "method": method});
        self.exchange(&line.to_string());
    }

    /// `initialize` with this `clientInfo`, then the `initialized` notification.
    pub fn initialize(&mut self, client_info: Value) -> Value {
        let revision = MCP_REVISIONS.first().copied().unwrap_or_default();
        let answer = self.request(
            "initialize",
            json!({"protocolVersion": revision, "capabilities": {}, "clientInfo": client_info}),
        );
        self.notify("notifications/initialized");
        answer
    }

    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
    }

    pub fn into_transcript(self, task: &str, trial: Option<u32>) -> Transcript {
        let mut transcript = Transcript::new(task, trial);
        transcript.messages = self.messages;
        transcript
    }
}

/// Plays a scripted agent: `initialize` with the client info, `tools/list`, then each call in
/// order, and returns the transcript of the whole exchange.
pub fn run_script<B: Backend>(
    backend: B,
    client_info: Value,
    task: &str,
    trial: Option<u32>,
    calls: &[ScriptedCall],
) -> Transcript {
    let mut session = Session::new(backend);
    session.initialize(client_info);
    session.request("tools/list", json!({}));
    for call in calls {
        session.call(&call.tool, call.arguments.clone());
    }
    session.into_transcript(task, trial)
}
