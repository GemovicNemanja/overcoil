//! The command-line tool against a runtime that shares no protocol version with it
//! (`spec/protocol/transport.md`, version negotiation), as an update leaves an older or newer
//! tool beside the running app: the runtime's `incompatible_runtime` refusal reaches the person
//! with its exit code and its next step, in JSON and in text, before any credential is read.
//! The runtime is a fake endpoint on a real socket in a disposable support directory.

use crate::support;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::thread::JoinHandle;

use overcoil_cli::{Environment, Host};
use overcoil_protocol::frame;
use overcoil_runtime::support::Paths;
use serde_json::{Value, json};
use support::{Temp, cli};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A runtime that answers the hello with `incompatible_runtime` and the next step, then
    /// closes, as `transport.md` says; it returns the hello's parameters.
    pub fn refusing_runtime(socket: &Path, next_step: &'static str) -> JoinHandle<Value> {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let request: Value = loop {
                if let Ok(Some(decoded)) = frame::decode(&buffer) {
                    break serde_json::from_slice(decoded.payload).unwrap();
                }
                let read = stream.read(&mut chunk).unwrap();
                assert_ne!(read, 0, "the client closed before its hello");
                buffer.extend_from_slice(&chunk[..read]);
            };
            assert_eq!(request["op"], "session.hello");
            let params = request["params"].clone();
            let offered = params["versions"].clone();
            let (text, runtime_versions) = match next_step {
                "update_runtime" => ("Update Overcoil.app.", json!([1])),
                _ => (
                    "Use the command-line tool installed with the running app.",
                    json!([2]),
                ),
            };
            let answer = json!({
                "protocol": 1, "type": "response", "id": request["id"], "ok": false,
                "error": {
                    "code": "incompatible_runtime",
                    "message": "The client and the runtime share no protocol version.",
                    "field": null, "spans": [], "diagnostics": [], "retryable": false,
                    "next_step": {"action": next_step, "text": text, "command": null},
                    "details": {
                        "client_versions": offered, "runtime_versions": runtime_versions,
                        "runtime_version": "9.9.9"
                    }
                }
            });
            stream
                .write_all(&frame::encode(answer.to_string().as_bytes()).unwrap())
                .unwrap();
            params
        })
    }

    /// A support directory whose run directory holds only the fake runtime's socket, and no
    /// credential at all.
    pub fn support_dir(temp: &Temp) -> (Host, Paths) {
        let support = temp.path("s");
        fs::DirBuilder::new().mode(0o700).create(&support).unwrap();
        let paths = Paths::under(&support);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&paths.run_dir)
            .unwrap();
        (
            Host {
                support: Ok(support),
                stdin_terminal: false,
            },
            paths,
        )
    }

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }
}

use helpers::*;

#[test]
fn an_older_runtime_asks_for_the_app_to_be_updated() {
    let temp = Temp::new();
    let (host, paths) = support_dir(&temp);
    let runtime = refusing_runtime(&paths.protocol_socket, "update_runtime");
    let captured = cli(&["list", "--json"], b"", &local(), &host);
    let hello = runtime.join().unwrap();
    assert_eq!(
        hello["versions"],
        json!([1]),
        "the tool offers what it speaks"
    );
    // The product version it shows is the workspace's, the one every executable carries, so
    // an update can tell the releases apart; it is never a placeholder.
    assert_eq!(hello["client"]["version"], overcoil_cli::CLI_VERSION);
    assert_eq!(overcoil_cli::CLI_VERSION, env!("CARGO_PKG_VERSION"));
    assert_ne!(overcoil_cli::CLI_VERSION, "0.0.0");
    let document = captured.document();
    let error = document.error.expect("a refusal");
    assert_eq!(error.code, "incompatible_runtime");
    assert_eq!(
        error.next_step.expect("a next step").action,
        "update_runtime"
    );
    assert_eq!(error.details["runtime_version"], "9.9.9");
    assert_eq!(
        captured.code, 8,
        "the registry's exit for incompatible_runtime"
    );
}

#[test]
fn a_newer_runtime_asks_for_the_tool_installed_with_it() {
    let temp = Temp::new();
    let (host, paths) = support_dir(&temp);
    let runtime = refusing_runtime(&paths.protocol_socket, "update_client");
    let captured = cli(&["list"], b"", &local(), &host);
    runtime.join().unwrap();
    assert_eq!(captured.code, 8);
    let text = captured.stderr_text();
    assert!(
        text.contains("Use the command-line tool installed with the running app."),
        "{text}"
    );
    assert!(captured.stdout.is_empty(), "{}", captured.stdout_text());
}
