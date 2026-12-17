//! The Raycast export against `spec/export/fixtures/`: the argument mapping, each shim byte for
//! byte with its revisions, a manifest row's state, and an export's plan carried out in a
//! disposable directory. A shim runs only against a stand-in for the tool, and nothing touches
//! Raycast.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use overcoil_fixtures::{Case, Manifest, check_cases};
use overcoil_format::v2::Parameter;
use overcoil_format::{parse, parse_document};
use overcoil_integrations::export::{
    Change, Declaration, Entry, Plan, Row, Shim, apply, look, mapping, plan, sha256_hex, shim,
    state,
};
use serde_json::Value;

#[cfg(test)]
mod helpers {
    use super::*;

    /// A disposable export directory, removed when dropped.
    pub struct Dir(pub PathBuf);

    impl Dir {
        pub fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("overcoil-export-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(fs::canonicalize(dir).unwrap())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The commands of a states or exports manifest, by name, each with the shim it gives with
    /// `cli`.
    pub struct World {
        pub commands: BTreeMap<String, Vec<u8>>,
        pub cli: String,
    }

    impl World {
        pub fn of(manifest: &Manifest) -> Self {
            let commands = manifest.document["commands"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, file)| (name.clone(), manifest.file(file.as_str().unwrap()).unwrap()))
                .collect();
            let cli = manifest.document["cli"].as_str().unwrap().to_owned();
            Self { commands, cli }
        }

        pub fn shim_with(&self, name: &str, cli: &str) -> Shim {
            let command = parse(&self.commands[name]).command.unwrap();
            shim(&command, cli).unwrap()
        }

        pub fn shim(&self, name: &str) -> Shim {
            self.shim_with(name, &self.cli)
        }

        /// A row as the fixture writes it, and the bytes it records.
        pub fn row(&self, dir: &Path, value: &Value) -> (Row, Vec<u8>) {
            let name = value["command"].as_str().unwrap();
            let recorded = match value.get("cli").and_then(Value::as_str) {
                Some(cli) => self.shim_with(name, cli),
                None => self.shim(name),
            };
            let mut row = Row {
                path: dir.join(&self.shim(name).file_name),
                command_id: recorded.command_id.clone(),
                schema_digest: recorded.schema_revision.clone(),
                metadata_revision: recorded.metadata_revision.clone(),
                generated_hash: recorded.generated_hash.clone(),
            };
            if let Some(digest) = value.get("schema_digest").and_then(Value::as_str) {
                row.schema_digest = digest.to_owned();
            }
            if let Some(revision) = value.get("metadata_revision").and_then(Value::as_str) {
                row.metadata_revision = revision.to_owned();
            }
            (row, recorded.bytes)
        }
    }

    /// Puts `content` at `path`, the row's recorded bytes standing for `recorded`.
    pub fn place(path: &Path, content: &Value, recorded: Option<&[u8]>) {
        match content {
            Value::String(kind) if kind == "absent" => {}
            Value::String(kind) if kind == "link" => {
                symlink(path.with_extension("nowhere"), path).unwrap();
            }
            Value::String(kind) if kind == "recorded" => {
                fs::write(path, recorded.unwrap()).unwrap();
            }
            Value::String(kind) if kind == "edited" => {
                let mut bytes = recorded.unwrap().to_vec();
                bytes.extend_from_slice(b"# edited\n");
                fs::write(path, bytes).unwrap();
            }
            other => fs::write(path, other["text"].as_str().unwrap()).unwrap(),
        }
    }

    pub fn names(value: Option<&Value>) -> Vec<String> {
        value
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_owned())
            .collect()
    }

    pub fn member<'a>(case: &'a Case, key: &str) -> &'a Value {
        case.member(key).unwrap_or(&Value::Null)
    }
}

use helpers::*;

/// Maps one case's declarations, read as `P`, and compares the result with the case.
fn judge_mapping<P: Declaration>(params: &[P], case: &Case) -> Result<(), String> {
    use overcoil_integrations::export::NotExportable;
    let refused = |reason: &str, names: &[String], expected: &Value| {
        let found = serde_json::json!({"reason": reason, "parameters": names});
        (found == *expected)
            .then_some(())
            .ok_or(format!("refused as {found}, expected {expected}"))
    };
    match (mapping(params), case.member("raycast_refusal")) {
        (Err(NotExportable::Inputs { names }), Some(expected)) => {
            refused("inputs", &names, expected)
        }
        (Err(NotExportable::Sensitive { names }), Some(expected)) => {
            refused("sensitive", &names, expected)
        }
        (Ok(found), None) => {
            let arguments: Vec<Value> = found
                .arguments
                .iter()
                .map(|a| serde_json::json!({"parameter": a.parameter, "json": a.json}))
                .collect();
            if Value::Array(arguments.clone()) != *member(case, "arguments") {
                return Err(format!("arguments {arguments:?}"));
            }
            // Every argument's JSON is JSON.
            for argument in &found.arguments {
                serde_json::from_str::<Value>(&argument.json).map_err(|e| e.to_string())?;
            }
            (found.unmapped == helpers::names(case.member("unmapped")))
                .then_some(())
                .ok_or(format!("unmapped {:?}", found.unmapped))
        }
        (found, _) => Err(format!("{found:?}")),
    }
}

/// Every case maps as version 2 declares its parameters, and as version 1 does too unless it
/// declares a `json` parameter, which version 1 doesn't read.
#[test]
fn parameters_map_to_arguments_as_the_fixtures_say() {
    let manifest = Manifest::load("export", "mapping").unwrap();
    check_cases(&manifest, |case| {
        let declared = case.input().ok_or("no input")?["json"].clone();
        let params: Vec<Parameter> =
            serde_json::from_value(declared.clone()).map_err(|e| e.to_string())?;
        judge_mapping(&params, case)?;
        let has_json = params
            .iter()
            .any(|param| matches!(param, Parameter::Json { .. }));
        match serde_json::from_value::<Vec<overcoil_format::Parameter>>(declared) {
            Ok(params) if !has_json => judge_mapping(&params, case),
            Ok(_) => Err("version 1 read a json parameter".to_owned()),
            Err(_) if has_json => Ok(()),
            Err(error) => Err(format!("version 1 refused the declarations: {error}")),
        }
    })
    .unwrap();
}

#[test]
fn each_command_becomes_the_shim_the_fixtures_hold() {
    let manifest = Manifest::load("export", "shims").unwrap();
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let document = parse_document(&bytes)
            .document
            .ok_or("the command is invalid")?;
        let cli = member(case, "cli").as_str().ok_or("no cli")?;
        let found = shim(&document, cli).map_err(|e| e.to_string())?;
        let text = String::from_utf8(found.bytes.clone()).map_err(|e| e.to_string())?;
        if text != member(case, "shim").as_str().unwrap_or_default() {
            return Err(format!("the shim differs:\n{text}"));
        }
        for (key, value) in [
            ("file_name", &found.file_name),
            ("schema_revision", &found.schema_revision),
            ("metadata_revision", &found.metadata_revision),
            ("generated_hash", &found.generated_hash),
        ] {
            if member(case, key).as_str() != Some(value.as_str()) {
                return Err(format!("{key} is {value}"));
            }
        }
        if found.generated_hash != sha256_hex(&found.bytes) {
            return Err("the hash isn't the bytes' hash".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_row_has_the_state_the_fixtures_say() {
    let manifest = Manifest::load("export", "states").unwrap();
    let world = World::of(&manifest);
    check_cases(&manifest, |case| {
        let dir = Dir::new(&case.name);
        let (row, recorded) = world.row(&dir.0, member(case, "row"));
        place(&row.path, member(case, "disk"), Some(&recorded));
        let name = member(case, "row")["command"].as_str().unwrap_or_default();
        let now = member(case, "now")
            .as_bool()
            .unwrap_or_default()
            .then(|| world.shim(name));
        let found = state(&row, &look(&row.path), now.as_ref());
        let expected = member(case, "state").as_str().unwrap_or_default();
        (found.as_str() == expected)
            .then_some(())
            .ok_or(format!("{found:?}, expected {expected}"))
    })
    .unwrap();
}

#[test]
fn an_export_plans_and_makes_the_changes_the_fixtures_say() {
    let manifest = Manifest::load("export", "exports").unwrap();
    let world = World::of(&manifest);
    check_cases(&manifest, |case| {
        let dir = Dir::new(&case.name);
        let path_of = |name: &str| dir.0.join(&world.shim(name).file_name);
        let command_of = |path: &Path| {
            world
                .commands
                .keys()
                .find(|name| path_of(name) == path)
                .cloned()
                .unwrap_or_default()
        };
        let mut rows = Vec::new();
        let mut recorded = BTreeMap::new();
        for value in member(case, "rows").as_array().unwrap_or(&Vec::new()) {
            let (row, bytes) = world.row(&dir.0, value);
            recorded.insert(row.path.clone(), bytes);
            rows.push(row);
        }
        for entry in member(case, "disk").as_array().unwrap_or(&Vec::new()) {
            let path = match entry.get("command").and_then(Value::as_str) {
                Some(name) => path_of(name),
                None => dir.0.join(entry["file"].as_str().unwrap_or_default()),
            };
            place(
                &path,
                &entry["content"],
                recorded.get(&path).map(Vec::as_slice),
            );
        }
        // A row elsewhere is never read, written or removed.
        let elsewhere = Dir::new(&format!("{}-elsewhere", case.name));
        let (mut foreign, _) = world.row(&elsewhere.0, &serde_json::json!({"command": "hello"}));
        foreign.path = elsewhere.0.join(world.shim("hello").file_name);
        rows.push(foreign);

        let wanted: Vec<Shim> = helpers::names(case.member("wanted"))
            .iter()
            .map(|name| world.shim(name))
            .collect();
        let before: BTreeMap<PathBuf, Entry> = fs::read_dir(&dir.0)
            .map_err(|e| e.to_string())?
            .map(|entry| {
                let path = entry.unwrap().path();
                let found = look(&path);
                (path, found)
            })
            .collect();
        let planned: Plan = plan(&dir.0, &rows, &wanted, look);

        let writes: Vec<Value> = planned
            .writes
            .iter()
            .map(|w| {
                serde_json::json!({
                    "command": command_of(&w.path),
                    "change": match w.change { Change::Added => "added", Change::Changed => "changed" },
                })
            })
            .collect();
        let conflicts: Vec<Value> = planned
            .conflicts
            .iter()
            .map(|c| serde_json::json!({"command": command_of(&c.path), "reason": c.reason.as_str()}))
            .collect();
        let unchanged: Vec<String> = planned.unchanged.iter().map(|p| command_of(p)).collect();
        let removals: Vec<String> = planned
            .removals
            .iter()
            .map(|r| command_of(&r.path))
            .collect();
        let rows_after: Vec<String> = planned.rows.iter().map(|r| command_of(&r.path)).collect();
        for (key, found) in [
            ("writes", Value::Array(writes)),
            ("conflicts", Value::Array(conflicts)),
            ("unchanged", serde_json::json!(unchanged)),
            ("removals", serde_json::json!(removals)),
            ("rows_after", serde_json::json!(rows_after)),
        ] {
            if found != *member(case, key) {
                return Err(format!("{key} is {found}"));
            }
        }

        let moved = apply(&planned).map_err(|e| e.to_string())?;
        if !moved.is_empty() {
            return Err(format!("nothing changed in between, yet {moved:?}"));
        }
        for write in &planned.writes {
            if look(&write.path) != Entry::File(write.bytes.clone()) {
                return Err(format!("{} doesn't hold its shim", write.path.display()));
            }
            let mode = fs::metadata(&write.path)
                .map_err(|e| e.to_string())?
                .permissions()
                .mode();
            if mode & 0o777 != 0o755 {
                return Err(format!("mode {mode:o}"));
            }
        }
        for removal in &planned.removals {
            if look(&removal.path) != Entry::Absent {
                return Err(format!("{} is still there", removal.path.display()));
            }
        }
        for (path, entry) in &before {
            let touched = planned.writes.iter().any(|w| &w.path == path)
                || planned.removals.iter().any(|r| &r.path == path);
            if !touched && look(path) != *entry {
                return Err(format!("{} changed", path.display()));
            }
        }
        let left: Vec<String> = fs::read_dir(&dir.0)
            .map_err(|e| e.to_string())?
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("overcoil-write"))
            .collect();
        if !left.is_empty() {
            return Err(format!("temporary files left: {left:?}"));
        }
        if fs::read_dir(&elsewhere.0).map_err(|e| e.to_string())?.count() != 0 {
            return Err("a row in another directory was acted on".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_path_that_changes_after_planning_is_left_alone() {
    let manifest = Manifest::load("export", "exports").unwrap();
    let world = World::of(&manifest);
    let dir = Dir::new("moved");
    let hello = world.shim("hello");
    let planned = plan(&dir.0, &[], std::slice::from_ref(&hello), look);
    let path = dir.0.join(&hello.file_name);
    fs::write(&path, "someone else's\n").unwrap();
    assert_eq!(apply(&planned).unwrap(), vec![path.clone()]);
    assert_eq!(fs::read(&path).unwrap(), b"someone else's\n");
}

/// A stand-in for the command-line tool in a disposable directory, which records its arguments,
/// writes the document the test asks for and exits with the code it asks for: never the real
/// tool, never Raycast.
#[cfg(test)]
mod stand_in {
    use super::*;

    pub struct Tool {
        pub dir: Dir,
        pub path: PathBuf,
        seen: PathBuf,
    }

    impl Tool {
        pub fn new(name: &str) -> Self {
            let dir = Dir::new(name);
            let path = dir.0.join("overcoil");
            let seen = dir.0.join("argv.txt");
            overcoil_fixtures::executable::write(
                &path,
                &format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s' \"$FAKE_OUT\"\nexit \"$FAKE_EXIT\"\n",
                    seen.display()
                ),
                0o755,
            )
            .unwrap();
            Self { dir, path, seen }
        }

        /// The fixture file's shim calling this tool, written beside it after `sh -n` passes.
        pub fn shim_of(&self, manifest: &Manifest, file: &str) -> (Shim, PathBuf) {
            let bytes = manifest.file(file).unwrap();
            let document = parse_document(&bytes).document.unwrap();
            let generated = shim(&document, &self.path.to_string_lossy()).unwrap();
            let script = self.dir.0.join(&generated.file_name);
            fs::write(&script, &generated.bytes).unwrap();
            let syntax = std::process::Command::new("/bin/sh")
                .arg("-n")
                .arg(&script)
                .status()
                .unwrap();
            assert!(syntax.success(), "the shim is valid sh");
            (generated, script)
        }

        /// Runs the shim with Raycast's arguments, the tool exiting with `exit`: the shim's own
        /// exit code, what it said and the arguments the tool saw, one per line.
        pub fn run(&self, script: &Path, arguments: &[&str], exit: i32) -> (i32, String, String) {
            self.run_writing(script, arguments, exit, "")
        }

        /// As [`Tool::run`], the tool writing `document` to its standard output first.
        pub fn run_writing(
            &self,
            script: &Path,
            arguments: &[&str],
            exit: i32,
            document: &str,
        ) -> (i32, String, String) {
            let output = std::process::Command::new("/bin/sh")
                .arg(script)
                .args(arguments)
                .env_clear()
                .env("FAKE_EXIT", exit.to_string())
                .env("FAKE_OUT", document)
                .output()
                .unwrap();
            (
                output.status.code().unwrap(),
                String::from_utf8_lossy(&output.stdout).into_owned(),
                fs::read_to_string(&self.seen).unwrap(),
            )
        }
    }

    pub fn lines(arguments: &[&str]) -> String {
        arguments.iter().map(|arg| format!("{arg}\n")).collect()
    }
}

/// The most characters a line the shim says may hold: Raycast's toast shows the last line a
/// script writes and cuts it short past about this many.
const TOAST_CHARACTERS: usize = 40;

/// A shim's tool call writes the CLI's one JSON document for a refusal with `code`, compact as
/// the tool writes it.
fn refusal_document(code: &str) -> String {
    serde_json::json!({
        "overcoil_cli": 1,
        "ok": false,
        "exit_code": 6,
        "error": {"code": code, "message": "Refused.", "details": {"reason": "never_approved"}},
        "result": null,
        "next_step": null,
        "state": "rejected"
    })
    .to_string()
}

/// A shim passes only the arguments the person gave, asks the app to open at a run that waits
/// for confirmation, and names each outcome by the tool's exit code, and a refusal by its error
/// code, in one line Raycast's toast shows whole.
#[test]
fn a_shim_passes_only_given_arguments_and_names_each_outcome() {
    let manifest = Manifest::load("export", "shims").unwrap();
    let tool = stand_in::Tool::new("run");
    let (generated, script) = tool.shim_of(&manifest, "files/archive-logs.md");

    for (exit, document, message) in [
        (0, String::new(), "Requested in Overcoil."),
        (3, String::new(), "An input is missing or invalid."),
        (4, String::new(), "Overcoil no longer has this command."),
        (5, String::new(), "Export out of date. Export it again."),
        (
            6,
            refusal_document("not_approved"),
            "Needs your approval in Overcoil.",
        ),
        (
            6,
            refusal_document("command_disabled"),
            "Turned off in Overcoil.",
        ),
        (
            6,
            refusal_document("capability_denied"),
            "Overcoil refused the run.",
        ),
        (6, String::new(), "Overcoil refused the run."),
        (7, String::new(), "Confirm the run in Overcoil."),
        (8, String::new(), "Overcoil is not running. Open Overcoil."),
        (9, String::new(), "The command file is invalid."),
        (
            12,
            String::new(),
            "Blocked. Run overcoil doctor to see why.",
        ),
        (13, String::new(), "Overcoil is busy. Try again shortly."),
        (42, String::new(), "Overcoil could not run it (exit 42)."),
    ] {
        let (code, said, argv) = tool.run_writing(
            &script,
            &["/tmp/logs", "warn \"loud\"", ""],
            exit,
            &document,
        );
        assert_eq!(code, exit);
        assert_eq!(said, format!("{message}\n"));
        assert!(
            message.chars().count() <= TOAST_CHARACTERS,
            "{message} fits Raycast's toast"
        );
        let expected = stand_in::lines(&[
            "--json",
            "--schema",
            "1",
            "--client",
            "raycast",
            "run",
            &generated.command_id,
            "--expect-schema-digest",
            &generated.schema_revision,
            "--open",
            "--param",
            "target=/tmp/logs",
            "--param",
            "level=warn \"loud\"",
        ]);
        assert_eq!(argv, expected, "a blank argument is never passed");
    }
}

/// A flow with a step that waits for the person asks the app to show the flow's run once it is
/// requested, and says the run started and waits for the person; a `json` argument reaches the
/// tool as the JSON text the person typed, and every other outcome reads as any shim's.
#[test]
fn a_flow_shim_shows_its_run_and_passes_json_text_as_typed() {
    let manifest = Manifest::load("export", "shims").unwrap();
    let tool = stand_in::Tool::new("flow");
    let (generated, script) = tool.shim_of(&manifest, "files/review-feedback.md");

    for (exit, message) in [
        (0, "Started. Answer its step in Overcoil."),
        (3, "An input is missing or invalid."),
        (7, "Confirm the run in Overcoil."),
    ] {
        assert!(message.chars().count() <= TOAST_CHARACTERS, "{message}");
        let (code, said, argv) = tool.run(&script, &["[\"general\", \"it's ok\"]", ""], exit);
        assert_eq!(code, exit);
        assert_eq!(said, format!("{message}\n"));
        let expected = stand_in::lines(&[
            "--json",
            "--schema",
            "1",
            "--client",
            "raycast",
            "run",
            &generated.command_id,
            "--expect-schema-digest",
            &generated.schema_revision,
            "--show",
            "--param",
            "channels=[\"general\", \"it's ok\"]",
        ]);
        assert_eq!(argv, expected, "the default applies to the blank argument");
    }
}

/// What the shim's request asks of the app follows the flow's own steps: a version 2 work
/// command, and a flow whose steps only offer to the person, request their run as any command
/// does, and a step that waits inside a scope counts as one of the flow's own. A service gives
/// no shim, and a flow's `json` parameter without a default that no argument can carry stops
/// the export.
#[test]
fn only_a_flows_own_waiting_step_makes_its_shim_show_the_run() {
    let valid = Manifest::load("format", "valid-2").unwrap();
    let cli = "/Users/example/.local/bin/overcoil";
    let shim_text = |bytes: &[u8]| {
        let parsed = parse_document(bytes);
        let document = parsed
            .document
            .unwrap_or_else(|| panic!("{:?}", parsed.diagnostics));
        String::from_utf8(shim(&document, cli).unwrap().bytes).unwrap()
    };
    let requests = |text: &str| {
        let open = text.contains(" --open\n");
        let show = text.contains(" --show\n");
        let started = text.contains("Started. Answer its step in Overcoil.");
        let requested = text.contains("Requested in Overcoil.");
        (open && requested && !show && !started) || (show && started && !open && !requested)
    };

    let work = shim_text(&valid.file("files/typed-command.md").unwrap());
    assert!(requests(&work) && work.contains(" --open\n"), "{work}");
    let flow = shim_text(&valid.file("files/flow-tidy.md").unwrap());
    assert!(requests(&flow) && flow.contains(" --open\n"), "{flow}");

    let flow_with = |steps: &str, params: &str| {
        format!(
            "---\novercoil: 2\nid: \"0c1d2e3f-4a5b-4c6d-8e7f-8091a2b3c4d5\"\nname: waits\n\
             title: Waits\nrisk: low\ntimeout_seconds: 60\n{params}---\n\n# Waits\n\n\
             Runs its steps.\n\n## Run\n\n```flow\nsteps:\n{steps}```\n"
        )
    };
    let call = |id: &str, person: &str| {
        format!(
            "  - id: {id}\n    command: {{id: \"1b2c3d4e-5f60-4718-9a2b-3c4d5e6f7a8b\"}}\n{person}"
        )
    };
    let scoped = flow_with(
        "  - id: scope\n    steps:\n      - id: inner\n        command: {id: \"1b2c3d4e-5f60-4718-9a2b-3c4d5e6f7a8b\"}\n        person: wait\n        wait_seconds: 600\n",
        "",
    );
    let scoped = shim_text(scoped.as_bytes());
    assert!(
        requests(&scoped) && scoped.contains(" --show\n"),
        "{scoped}"
    );

    let crowded = flow_with(
        &call("one", ""),
        "params:\n  - {name: a, type: text}\n  - {name: b, type: text}\n  - {name: c, type: text}\n  - {name: d, type: json, schema: {type: object}}\n",
    );
    let document = parse_document(crowded.as_bytes()).document.unwrap();
    assert_eq!(
        shim(&document, cli).unwrap_err(),
        overcoil_integrations::export::NotExportable::Inputs {
            names: vec!["d".to_owned()]
        }
    );
    let service = parse_document(&valid.file("files/service-command.md").unwrap())
        .document
        .unwrap();
    assert_eq!(
        shim(&service, cli).unwrap_err(),
        overcoil_integrations::export::NotExportable::Service
    );
}
