//! `command.show`'s static advisories over the real socket (`spec/format/advisories.md`): the
//! engine's advisories located in the command's source, a credential-looking literal by its
//! place and kind with its value nowhere in the response, and none for an invalid file; and the
//! findings `check` adds (`spec/environment/checks.md`) among its diagnostics, after the format's.

#![cfg(debug_assertions)]

use crate::support;

use serde_json::{Value, json};
use support::{Client, Temp, start_runtime};

#[cfg(test)]
const FAKE_TOKEN: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";

#[cfg(test)]
fn noisy() -> Vec<u8> {
    format!(
        "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: noisy\ntitle: Noisy\n\
         risk: confirm\ncwd: /tmp\n---\n\n# Noisy\n\nSyncs and cleans up.\n\n## Run\n\n```bash\n\
         GITHUB_TOKEN={FAKE_TOKEN} curl -fsS https://api.example.com/items > items.json\n\
         rm -f items.json\n```\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn command_show_carries_the_advisories_located_and_never_a_credential() {
    let temp = Temp::new();
    temp.write_command("noisy", &noisy());
    temp.write_command("broken", b"not a command\n");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let response = client
        .call("command.show", json!({"command": "noisy"}), None)
        .await;
    assert!(response.ok, "{:?}", response.error);
    let shown = response.result.unwrap();
    let found: Vec<(String, String, Value, u64)> = shown["advisories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|advisory| {
            assert_eq!(advisory["span"]["source"], "fixtures/noisy.md");
            (
                advisory["kind"].as_str().unwrap().to_owned(),
                advisory["detail"].as_str().unwrap().to_owned(),
                advisory["subject"].clone(),
                advisory["span"]["start"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "credential_literal".to_owned(),
                "github_token".to_owned(),
                Value::Null,
                17
            ),
            (
                "remote_host".to_owned(),
                "url".to_owned(),
                json!("api.example.com"),
                17
            ),
            (
                "file_delete".to_owned(),
                "rm".to_owned(),
                json!("items.json"),
                18
            ),
        ]
    );
    // The literal is in the file, so command.source serves it; command.show never repeats it.
    let text = serde_json::to_string(&shown).unwrap();
    assert!(!text.contains(FAKE_TOKEN));

    let broken = client
        .call(
            "command.show",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(broken["advisories"], json!([]));
    running.stop().await;
}

#[cfg(test)]
fn writer() -> Vec<u8> {
    b"---\novercoil: 1\nid: \"5d4e3f2a-1b0c-4f7a-8b6c-3f2a1b0c9d8e\"\nname: writer\ntitle: Writer\n\
      risk: confirm\ncwd: /tmp\nprofiles: [claude-code]\n---\n\n# Writer\n\nEdits notes.\n\n## Run\n\n```bash\n\
      claude --print --output-format json --permission-prompts none \\\n\
        --permission-mode acceptEdits --strict-mcp-config > \"$OC_ARTIFACT_DIR/agent.json\" <<'PROMPT'\n\
      Tidy the notes.\nPROMPT\n```\n\n## Notes\n\n> ## Run\n"
        .to_vec()
}

#[tokio::test]
async fn command_show_carries_the_findings_check_adds_after_the_format_diagnostics() {
    let temp = Temp::new();
    temp.write_command("writer", &writer());
    temp.write_command("broken", b"not a command\n");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let shown = client
        .call("command.show", json!({"command": "writer"}), None)
        .await
        .result
        .unwrap();
    let broken = client
        .call(
            "command.show",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    running.stop().await;

    let found: Vec<(String, String, Value, u64)> = shown["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["code"].as_str().unwrap().to_owned(),
                diagnostic["severity"].as_str().unwrap().to_owned(),
                diagnostic["spans"][0]["source"].clone(),
                diagnostic["spans"][0]["start"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    // The look-alike heading after the block is the format's warning, and it comes first though
    // the findings sit earlier in the file: the format's diagnostics, then check's findings, the
    // note after the warnings at its place. Without --setting-sources '' the CLI reads the
    // project's CLAUDE.md files, so the note is there.
    assert_eq!(
        found,
        [
            (
                "run_heading_ignored".to_owned(),
                "warning".to_owned(),
                json!("fixtures/writer.md"),
                26
            ),
            (
                "agent_write_mode".to_owned(),
                "warning".to_owned(),
                json!("fixtures/writer.md"),
                18
            ),
            (
                "reads_external_file".to_owned(),
                "warning".to_owned(),
                json!("fixtures/writer.md"),
                18
            ),
            (
                "agent_instruction_files".to_owned(),
                "note".to_owned(),
                json!("fixtures/writer.md"),
                18
            )
        ]
    );

    // An invalid file has only its format diagnostics: the scan needs a valid file.
    let checks = overcoil_engine::recipes::checks().unwrap();
    let codes: Vec<&str> = broken["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["code"].as_str().unwrap())
        .collect();
    assert!(!codes.is_empty());
    assert!(
        codes.iter().all(|code| checks.finding(code).is_none()),
        "{codes:?}"
    );
}
