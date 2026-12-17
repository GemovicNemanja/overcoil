//! Captured output over the real sockets (`ARCHITECTURE.md` sections 5.7 and 8.5,
//! `spec/protocol/envelopes.md` Output data): a flood on both streams stays within the capture
//! limit with its first and last halves and one gap each, binary output is carried as base64, a
//! small write reaches `run.output` while the command still runs, and a sensitive input is
//! redacted before anything is stored or sent.
//!
//! The `ARCHITECTURE.md` section 10.2 invariant that known sensitive values are masked across output
//! chunks is the redaction test: the value is written whole, in two parts either side of a
//! pause, and to both streams; no chunk holds it or either part, and afterwards no file the
//! runtime wrote holds it.

#![cfg(debug_assertions)]

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use overcoil_runtime::base64;
use overcoil_runtime::serve::Running;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A fake sensitive value, long enough that its halves are distinctive too.
    pub const FAKE: &str = "fake-sensitive-9d41c7";

    /// A command that runs `script` with `/bin/sh`, declaring a sensitive text input `token`
    /// that the script reads as `$0`.
    pub fn command(suffix: &str, name: &str, script: &str) -> Vec<u8> {
        let argv =
            serde_json::to_string(&json!(["/bin/sh", "-c", script, {"param": "token"}])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}\"\nname: {name}\n\
             title: {name}\nrisk: low\ncwd: /tmp\ntimeout_seconds: 30\nparams:\n  - name: token\n    \
             type: text\n    sensitive: true\n---\n\n# {name}\n\nWrites output.\n\n## Run\n\n\
             ```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A world with one command admitted to run without a confirmation, the runtime started, and
    /// the built-in `local` principal connected.
    pub async fn started(script: &str) -> (Temp, Running, Client) {
        let temp = Temp::new();
        let bytes = command("7800", "writer", script);
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("writer", &bytes);
        temp.admit(
            &mut store,
            "writer.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        drop(store);
        let running = support::start_runtime(&temp).await;
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (temp, running, local)
    }

    pub async fn request(client: &mut Client) -> String {
        let response = client
            .call(
                "run.request",
                json!({"command": "writer", "inputs": {"token": FAKE}, "expected_schema_digest": null}),
                Some("writer-1"),
            )
            .await;
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Every stored chunk, read page by page with `run.output`.
    pub async fn chunks(client: &mut Client, run_id: &str) -> Vec<Map<String, Value>> {
        let mut chunks = Vec::new();
        let mut after = 0;
        loop {
            let response = client
                .call(
                    "run.output",
                    json!({"run_id": run_id, "after_seq": after, "limit": 1000}),
                    None,
                )
                .await;
            assert!(response.ok, "{:?}", response.error);
            let result = response.result.unwrap();
            for chunk in result["chunks"].as_array().unwrap() {
                chunks.push(chunk.as_object().unwrap().clone());
            }
            after = result["next_seq"].as_u64().unwrap();
            if result["complete"] == true {
                return chunks;
            }
        }
    }

    /// A data chunk's bytes, decoded from its encoding.
    pub fn bytes_of(chunk: &Map<String, Value>) -> Vec<u8> {
        let data = chunk["data"].as_str().unwrap();
        match chunk["encoding"].as_str().unwrap() {
            "utf8" => data.as_bytes().to_vec(),
            // The standard alphabet with padding, read through the URL-safe decoder.
            "base64" => base64::decode_url(
                &data
                    .trim_end_matches('=')
                    .replace('+', "-")
                    .replace('/', "_"),
            )
            .unwrap(),
            other => panic!("encoding {other}"),
        }
    }

    pub fn of_stream<'a>(
        chunks: &'a [Map<String, Value>],
        stream: &str,
    ) -> Vec<&'a Map<String, Value>> {
        chunks
            .iter()
            .filter(|chunk| chunk["stream"] == stream)
            .collect()
    }

    pub fn holds(haystack: &[u8], needle: &str) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    /// Each stored chunk's text, in sequence order.
    pub async fn chunks_of_run(client: &mut Client, run_id: &str) -> Vec<String> {
        chunks(client, run_id)
            .await
            .iter()
            .map(|chunk| String::from_utf8(bytes_of(chunk)).unwrap())
            .collect()
    }

    pub fn files_under(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(files_under(&path));
            } else {
                found.push(path);
            }
        }
        found
    }
}

use helpers::*;

/// `ARCHITECTURE.md` section 5.7 and the section 10.2 invariant on output floods: 3 MiB on standard
/// output and 2 MiB on standard error keep 1 MiB each, the first and last halves with one gap
/// between them, numbered across both streams from 1 with no gap in the sequence, every offset
/// counting what came before, and the process outcome saying how much was written.
#[tokio::test]
async fn a_flood_on_both_streams_keeps_the_first_and_last_halves_of_each() {
    let (_temp, running, mut client) =
        started("yes 0123456789abcdef | head -c 3145728; yes zyxwvut | head -c 2097152 >&2").await;
    let run_id = request(&mut client).await;
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    let outcome = &run["process_outcome"];
    assert_eq!(
        outcome["stdout"],
        json!({"captured_bytes": 1_048_576, "total_bytes": 3_145_728, "truncated": true})
    );
    assert_eq!(
        outcome["stderr"],
        json!({"captured_bytes": 1_048_576, "total_bytes": 2_097_152, "truncated": true})
    );
    let chunks = chunks(&mut client, &run_id).await;
    let seqs: Vec<u64> = chunks
        .iter()
        .map(|chunk| chunk["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, (1..=chunks.len() as u64).collect::<Vec<_>>());
    for (stream, total, pattern) in [
        ("stdout", 3_145_728u64, "0123456789abcdef\n"),
        ("stderr", 2_097_152, "zyxwvut\n"),
    ] {
        let mine = of_stream(&chunks, stream);
        let gaps: Vec<_> = mine.iter().filter(|chunk| chunk["kind"] == "gap").collect();
        assert_eq!(gaps.len(), 1, "{stream}: one gap");
        assert_eq!(gaps[0]["offset"], 524_288);
        assert_eq!(gaps[0]["length"], total - 1_048_576);
        let mut offset = 0;
        let mut kept = Vec::new();
        for chunk in &mine {
            assert_eq!(
                chunk["offset"], offset,
                "{stream}: offsets count every byte"
            );
            offset += chunk["length"].as_u64().unwrap();
            if chunk["kind"] == "data" {
                let bytes = bytes_of(chunk);
                assert_eq!(bytes.len() as u64, chunk["length"].as_u64().unwrap());
                assert!(bytes.len() <= 65_536);
                assert_eq!(chunk["encoding"], "utf8");
                assert_eq!(chunk["redacted"], false);
                kept.extend(bytes);
            }
        }
        assert_eq!(offset, total);
        let whole: Vec<u8> = pattern.bytes().cycle().take(total as usize).collect();
        assert_eq!(
            kept[..524_288],
            whole[..524_288],
            "{stream}: the first half"
        );
        assert_eq!(
            kept[524_288..],
            whole[(total - 524_288) as usize..],
            "{stream}: the last half"
        );
    }
    running.stop().await;
}

/// Bytes that are not UTF-8 are carried as base64 and decode to exactly what was written.
#[tokio::test]
async fn binary_output_is_carried_as_base64() {
    let (_temp, running, mut client) = started("printf 'ok\\377\\376\\000end'").await;
    let run_id = request(&mut client).await;
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    let chunks = chunks(&mut client, &run_id).await;
    let bytes: Vec<u8> = chunks.iter().flat_map(bytes_of).collect();
    assert_eq!(bytes, b"ok\xff\xfe\x00end");
    assert!(chunks.iter().any(|chunk| chunk["encoding"] == "base64"));
    running.stop().await;
}

/// A small write reaches `run.output` while the command still runs, well before its next write
/// (`spec/protocol/envelopes.md`, live delivery). The command pauses for 2 seconds, forty flush
/// delays, a generous bound for a loaded machine.
#[tokio::test]
async fn a_small_write_is_readable_while_the_command_runs() {
    let (_temp, running, mut client) = started("printf one; sleep 2; printf two").await;
    let run_id = request(&mut client).await;
    let mut seen = None;
    for _ in 0..150 {
        let response = client
            .call("run.output", json!({"run_id": run_id}), None)
            .await;
        let result = response.result.unwrap();
        let chunks = result["chunks"].as_array().unwrap().clone();
        if !chunks.is_empty() {
            seen = Some((chunks, result["complete"].clone()));
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (chunks, complete) = seen.expect("output while the run is running");
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0]["data"], "one");
    assert_eq!(complete, false);
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    let all = chunks_of_run(&mut client, &run_id).await;
    assert_eq!(all, ["one", "two"]);
    running.stop().await;
}

/// `ARCHITECTURE.md` sections 8.5 and 10.2: a sensitive input written whole, in two parts across a
/// pause longer than the flush delay, twice in a row and to standard error is replaced by the
/// marker in every chunk, no chunk holds the value or either part, each chunk holding a marker
/// says so, and once the runtime has stopped no file under its support directory, the store and
/// its write-ahead log included, holds the value. What the endpoint reports about the run
/// doesn't carry it either.
#[tokio::test]
async fn a_sensitive_input_is_redacted_before_anything_is_stored_or_sent() {
    let (head, tail) = FAKE.split_at(FAKE.len() / 2);
    let script = format!(
        "printf 'before %s after\\n' \"$0\"; printf '%s' '{head}'; sleep 0.3; \
         printf '%s\\n' '{tail}'; printf '%s%s|' \"$0\" \"$0\"; printf 'err %s' \"$0\" >&2"
    );
    // The script names the parts, not the value, so the command file holds only the parts; the
    // store keeps the file's bytes, so the parts are searched for in output alone.
    let (temp, running, mut client) = started(&script).await;
    let run_id = request(&mut client).await;
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert!(!serde_json::to_string(&run).unwrap().contains(FAKE));
    let chunks = chunks(&mut client, &run_id).await;
    let stdout: Vec<u8> = of_stream(&chunks, "stdout")
        .into_iter()
        .flat_map(bytes_of)
        .collect();
    let stderr: Vec<u8> = of_stream(&chunks, "stderr")
        .into_iter()
        .flat_map(bytes_of)
        .collect();
    assert_eq!(
        String::from_utf8(stdout).unwrap(),
        "before [redacted] after\n[redacted]\n[redacted]|"
    );
    assert_eq!(String::from_utf8(stderr).unwrap(), "err [redacted]");
    for chunk in &chunks {
        let bytes = bytes_of(chunk);
        for part in [FAKE, head, tail] {
            assert!(!holds(&bytes, part), "a chunk holds {part}");
        }
        assert_eq!(
            chunk["redacted"],
            holds(&bytes, "[redacted]"),
            "the flag follows the marker"
        );
    }
    let outcome = &run["process_outcome"];
    assert_eq!(
        outcome["stderr"],
        json!({"captured_bytes": 14, "total_bytes": 14, "truncated": false}),
        "byte counts count the redacted stream"
    );
    running.stop().await;

    for file in files_under(&temp.support) {
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(!holds(&bytes, FAKE), "{} holds the value", file.display());
    }
}
