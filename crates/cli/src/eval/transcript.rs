//! Transcripts: the JSON-RPC messages between one agent and `overcoil mcp`, in the order they
//! crossed the server's standard input and output (`spec/testing/authoring-eval.md`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The transcript format version.
pub const TRANSCRIPT_VERSION: u32 = 1;

/// Which side wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Agent,
    Server,
}

/// `$defs/transcript_entry`: one message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub from: Side,
    pub message: Value,
}

/// `$defs/transcript`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    pub authoring_eval_transcript: u32,
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<u32>,
    pub messages: Vec<Entry>,
}

/// `$defs/client_info`: what the agent's MCP client said about itself in `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientInfo {
    pub name: String,
    pub version: Option<String>,
}

/// What the server answered to a request.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// A JSON-RPC result.
    Result(Value),
    /// A JSON-RPC error.
    Fault(Value),
    /// Nothing: the exchange ended before the server answered.
    None,
}

impl Answer {
    /// A tool result whose `isError` is false.
    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::Result(result) if result.get("isError") == Some(&Value::Bool(false)))
    }

    /// A tool result's `structuredContent`, when there is one.
    pub fn structured(&self) -> Option<&Value> {
        match self {
            Self::Result(result) => result.get("structuredContent"),
            _ => None,
        }
    }
}

/// One `tools/call` the agent made, with the server's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub tool: String,
    pub arguments: Value,
    pub answer: Answer,
}

impl Transcript {
    /// An empty transcript for a task.
    pub fn new(task: &str, trial: Option<u32>) -> Self {
        Self {
            authoring_eval_transcript: TRANSCRIPT_VERSION,
            task: task.to_owned(),
            trial,
            messages: Vec::new(),
        }
    }

    /// Wraps the JSON Lines a recording server wrote. A last line without its newline was cut
    /// short when the server stopped, and is left out; any other line that isn't an entry is an
    /// error.
    pub fn from_lines(task: &str, trial: Option<u32>, text: &str) -> Result<Self, String> {
        let complete = &text[..text.rfind('\n').map_or(0, |end| end + 1)];
        let mut transcript = Self::new(task, trial);
        for (number, line) in complete.lines().enumerate() {
            if line.is_empty() {
                continue;
            }
            let entry: Entry = serde_json::from_str(line)
                .map_err(|error| format!("line {}: {error}", number + 1))?;
            transcript.messages.push(entry);
        }
        Ok(transcript)
    }

    /// The server's answer to the agent's request with this ID: the first response after it.
    fn answer(&self, after: usize, id: &Value) -> Answer {
        self.messages[after + 1..]
            .iter()
            .filter(|entry| entry.from == Side::Server)
            .find(|entry| {
                entry.message.get("id") == Some(id) && entry.message.get("method").is_none()
            })
            .map_or(Answer::None, |entry| {
                if let Some(error) = entry.message.get("error") {
                    Answer::Fault(error.clone())
                } else {
                    Answer::Result(entry.message.get("result").cloned().unwrap_or(Value::Null))
                }
            })
    }

    /// Every request the agent sent, with its method and answer.
    fn requests(&self) -> impl Iterator<Item = (&str, &Value, Answer)> + '_ {
        self.messages
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.from == Side::Agent)
            .filter_map(move |(index, entry)| {
                let method = entry.message.get("method")?.as_str()?;
                let id = entry.message.get("id")?;
                Some((method, &entry.message, self.answer(index, id)))
            })
    }

    /// Every `tools/call` the agent made, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.requests()
            .filter(|(method, _, _)| *method == "tools/call")
            .map(|(_, message, answer)| Call {
                tool: message
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                arguments: message
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or(Value::Null),
                answer,
            })
            .collect()
    }

    /// How many of the agent's requests the server answered with a JSON-RPC error.
    pub fn faults(&self) -> usize {
        self.requests()
            .filter(|(_, _, answer)| matches!(answer, Answer::Fault(_)))
            .count()
    }

    /// The `clientInfo` of the agent's first `initialize`, when it sent a name.
    pub fn client_info(&self) -> Option<ClientInfo> {
        let (_, message, _) = self
            .requests()
            .find(|(method, _, _)| *method == "initialize")?;
        let info = message.pointer("/params/clientInfo")?;
        Some(ClientInfo {
            name: info.get("name")?.as_str()?.to_owned(),
            version: info
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry(from: Side, message: Value) -> Entry {
        Entry { from, message }
    }

    #[test]
    fn calls_pair_with_their_answers_by_id() {
        let mut transcript = Transcript::new("t", None);
        transcript.messages = vec![
            entry(
                Side::Agent,
                json!({"jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": {"name": "one", "arguments": {}}}),
            ),
            entry(
                Side::Agent,
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "two", "arguments": {"x": 1}}}),
            ),
            entry(
                Side::Server,
                json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}),
            ),
            entry(
                Side::Server,
                json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32602}}),
            ),
            entry(
                Side::Server,
                json!({"jsonrpc": "2.0", "id": "a", "result": {"isError": false}}),
            ),
            entry(
                Side::Agent,
                json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "three"}}),
            ),
        ];
        let calls = transcript.calls();
        assert_eq!(calls.len(), 3);
        assert!(calls[0].answer.is_accepted());
        assert_eq!(calls[1].answer, Answer::Fault(json!({"code": -32602})));
        assert_eq!(calls[1].arguments, json!({"x": 1}));
        assert_eq!(calls[2].answer, Answer::None);
        assert_eq!(transcript.faults(), 1);
        assert_eq!(transcript.client_info(), None);
    }

    #[test]
    fn recorded_lines_drop_only_a_cut_last_line() {
        let line = json!({"from": "agent", "message": {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"clientInfo": {"name": "agent"}}}});
        let text = format!("{line}\n\n{{\"from\": \"ser");
        let transcript = Transcript::from_lines("t", Some(2), &text).unwrap();
        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(transcript.trial, Some(2));
        assert_eq!(
            transcript.client_info(),
            Some(ClientInfo {
                name: "agent".to_owned(),
                version: None
            })
        );
        assert!(Transcript::from_lines("t", None, "{\"from\": \"nobody\"}\n").is_err());
    }
}
