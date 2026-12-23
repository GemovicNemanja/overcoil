//! Connecting an agent's host: Overcoil's server added to Claude Code's and Codex's own
//! configuration files as `mcp --client <host>`, everything else in the file kept as it was, a
//! file that already names the server or can't be edited safely left alone, and a changed file
//! copied first and replaced whole with its permissions kept.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::core::{AgentConfiguration, AgentHost};
use overcoil_app::hosts::{
    BACKUP_SUFFIX, Edit, backup_path, client_name, config_path, configure, edit_claude, edit_codex,
    server_args,
};
use serde_json::{Value, json};

use crate::host_cleanup::Files;

const CLI: &str = "/Applications/Overcoil.app/Contents/Helpers/overcoil";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A short-lived login home with a stand-in for the command-line tool in it.
    pub struct Home(pub PathBuf);

    impl Home {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "och{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("overcoil"), "").unwrap();
            Self(path)
        }

        pub fn cli(&self) -> PathBuf {
            self.0.join("overcoil")
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn added(edit: Edit) -> String {
        match edit {
            Edit::Added(text) => text,
            Edit::AlreadyPresent => panic!("the server was reported present"),
        }
    }

    pub fn entry(cli: &str) -> Value {
        json!({
            "type": "stdio",
            "command": cli,
            "args": ["mcp", "--client", "claude-code"],
            "env": {},
        })
    }

    pub fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }
}

use helpers::*;

#[test]
fn each_host_runs_the_tool_under_its_own_client_name() {
    assert_eq!(client_name(AgentHost::ClaudeCode), "claude-code");
    assert_eq!(client_name(AgentHost::Codex), "codex");
    assert_eq!(server_args(AgentHost::Codex), ["mcp", "--client", "codex"]);
    let home = Path::new("/Users/someone");
    assert_eq!(
        config_path(home, AgentHost::ClaudeCode),
        Path::new("/Users/someone/.claude.json")
    );
    assert_eq!(
        config_path(home, AgentHost::Codex),
        Path::new("/Users/someone/.codex/config.toml")
    );
    assert_eq!(
        backup_path(Path::new("/Users/someone/.claude.json")),
        Path::new(&format!("/Users/someone/.claude.json{BACKUP_SUFFIX}"))
    );
}

#[test]
fn claude_code_gains_the_server_and_keeps_everything_else() {
    // No file, or an empty one, becomes a file with only the server.
    for text in [None, Some(""), Some("  \n")] {
        let edited: Value = serde_json::from_str(&added(edit_claude(text, CLI).unwrap())).unwrap();
        assert_eq!(edited, json!({"mcpServers": {"overcoil": entry(CLI)}}));
    }

    // Other members and servers stay, in their order and spacing.
    let original = "{\n  \"numStartups\": 3,\n  \"mcpServers\": {\n    \"other\": {\"command\": \"x\"}\n  },\n  \"projects\": {\"/a\": {\"mcpServers\": {}}}\n}\n";
    let text = added(edit_claude(Some(original), CLI).unwrap());
    assert!(text.starts_with("{\n  \"numStartups\": 3,\n  \"mcpServers\": {"));
    assert!(text.contains("    \"other\": {\"command\": \"x\"}\n  },\n  \"projects\""));
    let edited: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(edited["mcpServers"]["overcoil"], entry(CLI));
    assert_eq!(edited["mcpServers"]["other"], json!({"command": "x"}));
    assert_eq!(edited["numStartups"], 3);
    // A project's own servers are not the user-scope ones.
    assert_eq!(edited["projects"]["/a"]["mcpServers"], json!({}));

    // An empty server table, and a file without one, gain the server.
    let text = added(edit_claude(Some("{\"mcpServers\": {}}"), CLI).unwrap());
    let edited: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(edited, json!({"mcpServers": {"overcoil": entry(CLI)}}));
    for original in ["{}", "{\"theme\": \"dark\"}"] {
        let text = added(edit_claude(Some(original), CLI).unwrap());
        let mut edited: Value = serde_json::from_str(&text).unwrap();
        let servers = edited
            .as_object_mut()
            .unwrap()
            .remove("mcpServers")
            .unwrap();
        assert_eq!(servers, json!({"overcoil": entry(CLI)}));
        assert_eq!(edited, serde_json::from_str::<Value>(original).unwrap());
    }

    // A path with quotes and backslashes stays one string.
    let odd = "/Volumes/My \"Apps\"\\Overcoil.app/Contents/Helpers/overcoil";
    let text = added(edit_claude(Some("{}"), odd).unwrap());
    let edited: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(edited["mcpServers"]["overcoil"]["command"], odd);
}

#[test]
fn claude_code_is_left_alone_when_it_names_the_server_or_cant_be_edited() {
    let present = "{\"mcpServers\": {\"overcoil\": {\"command\": \"elsewhere\"}}}";
    assert_eq!(edit_claude(Some(present), CLI), Ok(Edit::AlreadyPresent));
    for refused in [
        "{\"mcpServers\": []}",
        "[1, 2]",
        "{\"mcpServers\": ",
        "not json",
    ] {
        assert!(edit_claude(Some(refused), CLI).is_err(), "{refused}");
    }
}

#[test]
fn codex_gains_a_table_at_the_end() {
    assert_eq!(
        added(edit_codex(None, CLI).unwrap()),
        format!(
            "[mcp_servers.overcoil]\ncommand = \"{CLI}\"\nargs = [\"mcp\", \"--client\", \"codex\"]\n"
        )
    );
    let original = "model = \"o3\"\n# a comment\n[mcp_servers.other]\ncommand = \"x\"";
    let text = added(edit_codex(Some(original), CLI).unwrap());
    assert!(text.starts_with(&format!("{original}\n\n[mcp_servers.overcoil]\n")));

    // A path with quotes and backslashes is escaped as a TOML basic string.
    let text = added(edit_codex(None, "/a \"b\"\\c").unwrap());
    assert!(text.contains("command = \"/a \\\"b\\\"\\\\c\"\n"));
}

#[test]
fn codex_is_left_alone_when_it_names_the_server_or_cant_be_edited() {
    for present in [
        "[mcp_servers.overcoil]\ncommand = \"x\"\n",
        "[ mcp_servers . \"overcoil\" ]\ncommand = \"x\"\n",
        "[mcp_servers.overcoil.env]\nA = \"1\"\n",
        "mcp_servers.overcoil.command = \"x\"\n",
        "[mcp_servers]\novercoil = { command = \"x\" }\n",
        "[mcp_servers]\n\"overcoil\".command = \"x\"\n",
    ] {
        assert_eq!(
            edit_codex(Some(present), CLI),
            Ok(Edit::AlreadyPresent),
            "{present}"
        );
    }
    // A commented-out definition, or a key of that name in another table, doesn't count.
    for absent in [
        "# [mcp_servers.overcoil]\n",
        "[profiles]\novercoil = \"x\"\n",
        "[mcp_servers.other]\novercoil = \"x\"\n",
    ] {
        assert!(
            matches!(edit_codex(Some(absent), CLI), Ok(Edit::Added(_))),
            "{absent}"
        );
    }
    // An inline table can't be extended by a table.
    assert!(edit_codex(Some("mcp_servers = { other = { command = \"x\" } }\n"), CLI).is_err());
}

#[test]
fn configuring_copies_the_file_first_and_keeps_its_permissions() {
    let home = Home::new();
    let file = home.0.join(".claude.json");
    fs::write(&file, "{\"theme\": \"dark\"}").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();

    let outcome = configure(
        &Files::default(),
        &home.0,
        AgentHost::ClaudeCode,
        &home.cli(),
    );
    let path = file.to_string_lossy().into_owned();
    assert_eq!(outcome, AgentConfiguration::Added { file: path.clone() });
    let edited: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        edited["mcpServers"]["overcoil"]["command"],
        home.cli().to_string_lossy().as_ref()
    );
    assert_eq!(edited["theme"], "dark");
    assert_eq!(mode(&file), 0o644);
    assert_eq!(
        fs::read_to_string(backup_path(&file)).unwrap(),
        "{\"theme\": \"dark\"}"
    );
    // Nothing is left beside it but the file and its copy.
    let mut names: Vec<String> = fs::read_dir(&home.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ".claude.json".to_owned(),
            format!(".claude.json{BACKUP_SUFFIX}"),
            "overcoil".to_owned()
        ]
    );

    // A second time, the server is there and nothing changes.
    let before = fs::read_to_string(&file).unwrap();
    assert_eq!(
        configure(
            &Files::default(),
            &home.0,
            AgentHost::ClaudeCode,
            &home.cli()
        ),
        AgentConfiguration::AlreadyPresent { file: path }
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
}

#[test]
fn configuring_makes_a_private_file_where_none_was() {
    let home = Home::new();
    let outcome = configure(&Files::default(), &home.0, AgentHost::Codex, &home.cli());
    let file = home.0.join(".codex").join("config.toml");
    assert_eq!(
        outcome,
        AgentConfiguration::Added {
            file: file.to_string_lossy().into_owned()
        }
    );
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains("args = [\"mcp\", \"--client\", \"codex\"]")
    );
    assert_eq!(mode(&file), 0o600);
    assert!(!backup_path(&file).exists());
}

#[test]
fn configuring_changes_nothing_when_it_fails() {
    let home = Home::new();
    let file = home.0.join(".claude.json");
    fs::write(&file, "not json").unwrap();
    let outcome = configure(
        &Files::default(),
        &home.0,
        AgentHost::ClaudeCode,
        &home.cli(),
    );
    assert!(
        matches!(outcome, AgentConfiguration::Failed { .. }),
        "{outcome:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
    assert!(!backup_path(&file).exists());

    // Without the command-line tool, no file is touched.
    let outcome = configure(
        &Files::default(),
        &home.0,
        AgentHost::Codex,
        &home.0.join("missing"),
    );
    let AgentConfiguration::Failed { message, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(message.contains("command-line tool"), "{message}");
    assert!(!home.0.join(".codex").exists());
}
