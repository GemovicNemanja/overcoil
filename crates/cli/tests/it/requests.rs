//! `profile save`, `profile delete`, `request create`, `request status` and `state` against a
//! runtime in this process, as the built-in `local` principal: each sends its one operation and
//! writes the result unchanged; a request waiting for the person exits 7, and one that ended
//! exits 0; and the request family has no subcommand that answers a request.

#![cfg(debug_assertions)]

use crate::support;

use std::ffi::OsString;
use std::time::{Duration, Instant};

use overcoil_cli::{Environment, Host, args};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::json;
use support::runtime::Fixture;
use support::{Captured, cli, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const KEEPER: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0071";

    pub fn run(args: &[&str], stdin: &[u8], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, stdin, &local, host)
    }

    /// Runs `keeper` and waits until it is terminal.
    pub fn keep_state(host: &Host) {
        let document = run(&["--json", "run", "keeper"], b"", host).document();
        assert!(document.ok, "{document:?}");
        let run_id = document.run_id.unwrap();
        let started = Instant::now();
        loop {
            let document = run(&["--json", "run", "status", &run_id], b"", host).document();
            if document.state.as_deref() == Some("succeeded") {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "{document:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

use helpers::*;

#[test]
fn profiles_requests_and_state_from_the_command_line() {
    let mut fixture = Fixture::new();
    fixture.command(
        "keeper",
        &variant(
            "0071",
            "keeper",
            r#"["/bin/sh", "-c", "printf 'seen' > \"$OC_STATE_DIR/seen\""]"#,
        ),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();

    let profile = json!({"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {"A": "1"}});
    let saved = run(
        &[
            "--json",
            "profile",
            "save",
            "tools",
            "--file",
            "-",
            "--expect-revision",
            "none",
        ],
        profile.to_string().as_bytes(),
        &host,
    );
    let document = saved.document();
    assert_eq!(saved.code, 0, "{document:?}");
    assert_eq!(document.command, "profile save");
    assert_eq!(document.deduplicated, Some(false));
    assert_eq!(document.result.unwrap()["revision"], 1);
    let deleted = run(
        &[
            "--json",
            "profile",
            "delete",
            "tools",
            "--expect-revision",
            "1",
        ],
        b"",
        &host,
    );
    assert_eq!(deleted.code, 0, "{:?}", deleted.document());

    keep_state(&host);
    let listed = run(&["--json", "state", "keeper"], b"", &host);
    let document = listed.document();
    assert_eq!(listed.code, 0, "{document:?}");
    assert_eq!(
        document.result.unwrap()["items"],
        json!([{"path": "seen", "size": 4}])
    );
    let read = run(&["state", "keeper", "seen", "--output", "-"], b"", &host);
    assert_eq!(read.code, 0, "{}", read.stderr_text());
    assert_eq!(read.stdout_text(), "seen");

    let decision = json!({"command_id": KEEPER}).to_string();
    let asked = run(
        &[
            "--json",
            "request",
            "create",
            "state_reset",
            "--decision-json",
            "-",
            "--request-id",
            "ask-1",
        ],
        decision.as_bytes(),
        &host,
    );
    let document = asked.document();
    assert_eq!(asked.code, 7, "{document:?}");
    assert_eq!(document.state.as_deref(), Some("pending"));
    assert_eq!(document.request_id.as_deref(), Some("ask-1"));
    let request_id = document.result.unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(request_id.starts_with("req_"));
    let status = run(&["--json", "request", "status", &request_id], b"", &host);
    let document = status.document();
    assert_eq!(status.code, 7, "{document:?}");
    assert_eq!(document.next_step.unwrap().action, "wait_for_person");
    // Asking reset nothing.
    let still = run(&["--json", "state", "keeper"], b"", &host).document();
    assert_eq!(still.result.unwrap()["items"][0]["path"], "seen");

    let unknown = run(
        &[
            "--json",
            "request",
            "status",
            "req_0000000000000000000000000z",
        ],
        b"",
        &host,
    );
    assert_eq!(unknown.document().error.unwrap().code, "not_found");
}

#[test]
fn no_request_subcommand_answers_a_request() {
    for word in ["approve", "decide", "decline", "pending", "grant", "answer"] {
        let argv: Vec<OsString> = ["request", word, "x"].iter().map(OsString::from).collect();
        let refused = args::parse(&argv).expect_err(word);
        assert_eq!(refused.argument.as_deref(), Some(word), "{word}");
        assert!(!args::HELP.contains(&format!("request {word} ")), "{word}");
    }
}
