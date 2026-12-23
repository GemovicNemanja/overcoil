//! Connecting a coding agent (`spec/design/core-screens.md`, onboarding): an `overcoil` MCP
//! server added to the agent host's own configuration file and nothing else changed. The server
//! runs Overcoil's command-line tool as `mcp --client <host>`, so each host enrolls and acts as
//! its own principal (`spec/protocol/cli.md`, `overcoil mcp`); two hosts started without it
//! would share the `mcp` credential.
//!
//! The edits are made on the file's text, so its order, spacing and comments stay as they were,
//! and each is checked before it is written: the edited text must read back as the original with
//! exactly the new server added. A file the edit can't be made to safely is left alone and the
//! outcome says why. The file is copied beside itself before it changes, and [`files`] replaces
//! it without losing a version another program saved meanwhile.
//!
//! [`removal`] takes the server out again (`spec/storage/host-cleanup.md`).
//!
//! Detection reads whether each host is on this Mac, its configuration file or its executable in
//! the places it is usually installed, through [`HostFiles`], without starting anything.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::core::{AgentConfiguration, AgentHost};

mod files;
pub mod removal;

pub use files::Exchange;
#[cfg(target_os = "macos")]
pub use files::MacExchange;
use files::Unsaved;

/// The server's name in every host's configuration.
pub const SERVER_NAME: &str = "overcoil";

/// The suffix of the copy a file is saved under before its first change.
pub const BACKUP_SUFFIX: &str = ".before-overcoil";

/// The suffix of the copy a file is saved under before each removal of the server.
pub const REMOVAL_BACKUP_SUFFIX: &str = ".before-overcoil-removal";

/// How often Connect starts again from a version another program just saved.
const ATTEMPTS: usize = 5;

/// The credential and principal name the host's server runs under.
pub fn client_name(host: AgentHost) -> &'static str {
    match host {
        AgentHost::ClaudeCode => "claude-code",
        AgentHost::Codex => "codex",
    }
}

/// The arguments the host starts the command-line tool with.
pub fn server_args(host: AgentHost) -> [&'static str; 3] {
    ["mcp", "--client", client_name(host)]
}

/// The host's own configuration file under the login home: Claude Code's user-scope servers in
/// `~/.claude.json`, and Codex's in `~/.codex/config.toml`.
pub fn config_path(home: &Path, host: AgentHost) -> PathBuf {
    match host {
        AgentHost::ClaudeCode => home.join(".claude.json"),
        AgentHost::Codex => home.join(".codex").join("config.toml"),
    }
}

/// What an edit of a file's text gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// The server is added; the new text.
    Added(String),
    /// A server of that name is already there; nothing changes.
    AlreadyPresent,
}

/// The server Connect writes in Claude Code's configuration.
fn claude_entry(cli: &str) -> Value {
    json!({
        "type": "stdio",
        "command": cli,
        "args": server_args(AgentHost::ClaudeCode),
        "env": {},
    })
}

/// Adds the server to Claude Code's `~/.claude.json`, whose text is `text` or absent.
pub fn edit_claude(text: Option<&str>, cli: &str) -> Result<Edit, String> {
    let entry = claude_entry(cli);
    let entry_text =
        serde_json::to_string(&entry).map_err(|error| format!("the entry: {error}"))?;
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return Ok(Edit::Added(format!(
            "{{\n  \"mcpServers\": {{\n    \"{SERVER_NAME}\": {entry_text}\n  }}\n}}\n"
        )));
    };
    let original: Value = serde_json::from_str(text)
        .map_err(|error| format!("the file is not valid JSON: {error}"))?;
    let Value::Object(top) = &original else {
        return Err("the file is not a JSON object".to_owned());
    };
    let servers = top.get("mcpServers");
    match servers {
        Some(Value::Object(servers)) if servers.contains_key(SERVER_NAME) => {
            return Ok(Edit::AlreadyPresent);
        }
        Some(Value::Object(_)) | None => {}
        Some(_) => return Err("its mcpServers member is not an object".to_owned()),
    }
    let keys = top_level_values(text)?;
    let edited = match keys.iter().find(|(key, _)| key == "mcpServers") {
        Some((_, start)) => {
            let empty = next_significant(text, start + 1) == Some('}');
            let comma = if empty { "" } else { "," };
            format!(
                "{}\n    \"{SERVER_NAME}\": {entry_text}{comma}{}",
                &text[..=*start],
                &text[start + 1..]
            )
        }
        None => {
            let open = text
                .find('{')
                .ok_or_else(|| "the file holds no object".to_owned())?;
            let comma = if top.is_empty() { "" } else { "," };
            format!(
                "{}\n  \"mcpServers\": {{\n    \"{SERVER_NAME}\": {entry_text}\n  }}{comma}{}",
                &text[..=open],
                &text[open + 1..]
            )
        }
    };
    // The edit reads back as the original with exactly the new server added.
    let mut read: Value = serde_json::from_str(&edited)
        .map_err(|error| format!("the edit would not be valid JSON: {error}"))?;
    let added = read
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(SERVER_NAME));
    if servers.is_none()
        && let Some(object) = read.as_object_mut()
        && object
            .get("mcpServers")
            .is_some_and(|servers| servers.as_object().is_some_and(Map::is_empty))
    {
        object.remove("mcpServers");
    }
    if added.as_ref() != Some(&entry) || read != original {
        return Err("the file could not be edited without changing something else".to_owned());
    }
    Ok(Edit::Added(edited))
}

/// Each top-level member of the object `text` holds, by key, with the byte offset of its
/// value's first character.
fn top_level_values(text: &str) -> Result<Vec<(String, usize)>, String> {
    let bytes = text.as_bytes();
    let mut members = Vec::new();
    let mut depth = 0usize;
    let mut index = 0usize;
    let mut last_string: Option<String> = None;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                let start = index + 1;
                index += 1;
                while index < bytes.len() && bytes[index] != b'"' {
                    if bytes[index] == b'\\' {
                        index += 1;
                    }
                    index += 1;
                }
                let raw = text.get(start..index).unwrap_or_default();
                last_string = if depth == 1 {
                    Some(
                        serde_json::from_str::<String>(&format!("\"{raw}\""))
                            .map_err(|error| format!("a key could not be read: {error}"))?,
                    )
                } else {
                    None
                };
            }
            b':' if depth == 1 => {
                if let Some(key) = last_string.take() {
                    let value = (index + 1..bytes.len())
                        .find(|at| !bytes[*at].is_ascii_whitespace())
                        .ok_or_else(|| "a member has no value".to_owned())?;
                    members.push((key, value));
                }
            }
            b'{' | b'[' => {
                depth += 1;
                last_string = None;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                last_string = None;
            }
            b',' => last_string = None,
            _ => {}
        }
        index += 1;
    }
    Ok(members)
}

fn next_significant(text: &str, from: usize) -> Option<char> {
    text.get(from..)?.chars().find(|c| !c.is_whitespace())
}

/// Adds the server to Codex's `~/.codex/config.toml`, whose text is `text` or absent, as a
/// `[mcp_servers.overcoil]` table at the end. A file that defines the server in any form is
/// left as it is, and one whose `mcp_servers` is an inline table, which no table may extend, is
/// refused.
pub fn edit_codex(text: Option<&str>, cli: &str) -> Result<Edit, String> {
    let text = text.unwrap_or_default();
    // The table the line is in, spaces and the name's quotes taken out; top level is empty.
    let mut table = String::new();
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with('#') {
            continue;
        }
        let compact: String = line
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .replace("\"overcoil\"", "overcoil");
        if let Some(header) = compact.strip_prefix('[') {
            table = header
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or_default()
                .to_owned();
            if table == "mcp_servers.overcoil" || table.starts_with("mcp_servers.overcoil.") {
                return Ok(Edit::AlreadyPresent);
            }
            continue;
        }
        let key = |name: &str| {
            compact.starts_with(&format!("{name}=")) || compact.starts_with(&format!("{name}."))
        };
        let defines = match table.as_str() {
            "" => key("mcp_servers.overcoil"),
            "mcp_servers" => key("overcoil"),
            _ => false,
        };
        if defines {
            return Ok(Edit::AlreadyPresent);
        }
        if table.is_empty() && compact.starts_with("mcp_servers=") {
            return Err(
                "its mcp_servers is an inline table, which only a hand edit can extend".to_owned(),
            );
        }
    }
    let args = server_args(AgentHost::Codex)
        .iter()
        .map(|arg| toml_string(arg))
        .collect::<Vec<_>>()
        .join(", ");
    let mut edited = text.to_owned();
    if !edited.is_empty() {
        if !edited.ends_with('\n') {
            edited.push('\n');
        }
        edited.push('\n');
    }
    edited.push_str(&format!(
        "[mcp_servers.{SERVER_NAME}]\ncommand = {}\nargs = [{args}]\n",
        toml_string(cli)
    ));
    Ok(Edit::Added(edited))
}

/// A TOML basic string.
fn toml_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Adds the server for `host` to its configuration under `home`, running `cli`, and says what
/// happened. The file is copied to its [`BACKUP_SUFFIX`] name before its first change, and the
/// new text replaces it whole, keeping its permissions. A configuration that is a link stays
/// one, and the file it leads to gains the server; only where that file can't be replaced does a
/// file with its content and the server take the link's place.
pub fn configure(
    platform: &dyn Exchange,
    home: &Path,
    host: AgentHost,
    cli: &Path,
) -> AgentConfiguration {
    let path = config_path(home, host);
    let file = path.to_string_lossy().into_owned();
    match configure_at(platform, &path, host, cli) {
        Ok(true) => AgentConfiguration::Added { file },
        Ok(false) => AgentConfiguration::AlreadyPresent { file },
        Err(message) => AgentConfiguration::Failed { file, message },
    }
}

fn configure_at(
    platform: &dyn Exchange,
    path: &Path,
    host: AgentHost,
    cli: &Path,
) -> Result<bool, String> {
    let cli = cli
        .to_str()
        .ok_or_else(|| "the command-line tool\u{2019}s path is not UTF-8".to_owned())?;
    if !Path::new(cli).is_file() {
        return Err(format!("the command-line tool is not at {cli}"));
    }
    for _ in 0..ATTEMPTS {
        let document =
            files::read(path).map_err(|error| format!("the file could not be read: {error}"))?;
        let existing = document
            .as_ref()
            .map(|document| std::str::from_utf8(&document.bytes))
            .transpose()
            .map_err(|_| "the file could not be read: it is not UTF-8".to_owned())?;
        let edit = match host {
            AgentHost::ClaudeCode => edit_claude(existing, cli)?,
            AgentHost::Codex => edit_codex(existing, cli)?,
        };
        let Edit::Added(text) = edit else {
            return Ok(false);
        };
        let written = match &document {
            None => {
                let parent = path
                    .parent()
                    .ok_or_else(|| "the file has no folder".to_owned())?;
                fs::create_dir_all(parent)
                    .map_err(|error| format!("its folder could not be made: {error}"))?;
                files::create(path, text.as_bytes())
            }
            Some(document) => {
                let backup = backup_path(path);
                if !backup.exists() {
                    fs::copy(path, &backup)
                        .map_err(|error| format!("the file could not be copied first: {error}"))?;
                }
                match files::replace(platform, document, text.as_bytes()) {
                    // What the platform can't exchange is renamed over instead: a volume without
                    // the call, or a link whose own file is out of reach.
                    Err(Unsaved::Failed(_)) => {
                        files::overwrite(path, text.as_bytes(), document.mode)
                    }
                    written => written,
                }
            }
        };
        match written {
            Ok(()) => return Ok(true),
            Err(Unsaved::Overtaken) => {}
            Err(Unsaved::Failed(error)) => {
                return Err(format!("the file could not be written: {error}"));
            }
        }
    }
    Err("another program kept saving the file".to_owned())
}

/// Where a file is copied before its first change.
pub fn backup_path(path: &Path) -> PathBuf {
    beside(path, BACKUP_SUFFIX)
}

/// Where a file is copied before the server is removed from it.
pub fn removal_backup_path(path: &Path) -> PathBuf {
    beside(path, REMOVAL_BACKUP_SUFFIX)
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// What detection reads of the disk, behind an interface tests fake: whether a path is a regular
/// file, whether it is one anybody may run, a small file's text and a folder's entries. Nothing
/// here starts a process or changes a file.
pub trait HostFiles {
    /// Whether `path`, its links followed, is a regular file.
    fn is_file(&self, path: &Path) -> bool;
    /// Whether `path`, its links followed, is a regular file with an execute bit.
    fn is_executable(&self, path: &Path) -> bool;
    /// The text of the file at `path`, or none when it can't be read.
    fn read(&self, path: &Path) -> Option<String>;
    /// The entries of the folder at `path`, or none when it can't be read.
    fn entries(&self, path: &Path) -> Vec<PathBuf>;
}

/// The disk itself.
pub struct DiskFiles;

impl HostFiles for DiskFiles {
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn is_executable(&self, path: &Path) -> bool {
        fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    fn read(&self, path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    fn entries(&self, path: &Path) -> Vec<PathBuf> {
        fs::read_dir(path)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default()
    }
}

/// The host's executable's file name.
pub fn executable_name(host: AgentHost) -> &'static str {
    match host {
        AgentHost::ClaudeCode => "claude",
        AgentHost::Codex => "codex",
    }
}

/// Where the host's executable lands when installed the usual ways, for a process with no shell
/// `PATH` to search (`spec/storage/settings.json`, `agents.host_detection_paths`): the vendor's
/// own installer's folder (`~/.local/bin` for both; Claude Code's older local install in
/// `~/.claude/local`), Homebrew's on Apple silicon and on Intel, npm's global folder as
/// `~/.npmrc` names it, each Node version nvm and fnm keep, and the folders Volta, mise, asdf,
/// Bun and pnpm put their global commands in, all read without running any of them.
pub fn executable_candidates(files: &dyn HostFiles, home: &Path, host: AgentHost) -> Vec<PathBuf> {
    let name = executable_name(host);
    let mut candidates = vec![home.join(".local").join("bin").join(name)];
    if host == AgentHost::ClaudeCode {
        candidates.push(home.join(".claude").join("local").join(name));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
    candidates.push(PathBuf::from("/usr/local/bin").join(name));
    if let Some(prefix) = files
        .read(&home.join(".npmrc"))
        .and_then(|text| npm_prefix(&text, home))
    {
        candidates.push(prefix.join("bin").join(name));
    }
    let mut versions = files.entries(&home.join(".nvm").join("versions").join("node"));
    versions.sort();
    candidates.extend(
        versions
            .into_iter()
            .map(|version| version.join("bin").join(name)),
    );
    for folder in [
        home.join(".volta").join("bin"),
        home.join(".local").join("share").join("mise").join("shims"),
        home.join(".asdf").join("shims"),
        home.join(".bun").join("bin"),
        home.join("Library").join("pnpm"),
    ] {
        candidates.push(folder.join(name));
    }
    // fnm keeps its versions under its base folder: the XDG one, or Application Support on a
    // Mac when the XDG one isn't there.
    for base in [
        home.join(".local").join("share").join("fnm"),
        home.join("Library").join("Application Support").join("fnm"),
    ] {
        let mut versions = files.entries(&base.join("node-versions"));
        versions.sort();
        candidates.extend(
            versions
                .into_iter()
                .map(|version| version.join("installation").join("bin").join(name)),
        );
    }
    candidates
}

/// The `prefix` an `.npmrc` sets, with a leading `~` or `$HOME` read as the login home; none when
/// it sets none or sets it relative.
fn npm_prefix(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().rev().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "prefix").then(|| value.trim().trim_matches('"').trim_matches('\''))
    })?;
    let expanded = if let Some(rest) = value.strip_prefix("~/") {
        home.join(rest)
    } else if let Some(rest) = value
        .strip_prefix("${HOME}/")
        .or_else(|| value.strip_prefix("$HOME/"))
    {
        home.join(rest)
    } else {
        PathBuf::from(value)
    };
    expanded.is_absolute().then_some(expanded)
}

/// Whether the host is on this Mac, read without starting anything: its own configuration file
/// is there, or its executable is in one of [`executable_candidates`].
pub fn detect(files: &dyn HostFiles, home: &Path, host: AgentHost) -> bool {
    files.is_file(&config_path(home, host))
        || executable_candidates(files, home, host)
            .iter()
            .any(|candidate| files.is_executable(candidate))
}

/// The hosts on this Mac, in `AgentHost::ALL`'s order.
pub fn detect_all(files: &dyn HostFiles, home: &Path) -> Vec<AgentHost> {
    AgentHost::ALL
        .into_iter()
        .filter(|host| detect(files, home, *host))
        .collect()
}
