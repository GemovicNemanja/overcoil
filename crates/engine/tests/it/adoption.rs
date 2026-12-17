//! Adopted scripts against `spec/format/fixtures/adoption.json`: the parameter mapping an adopted
//! command declares hands the script exactly what the person used to pass it (`ARCHITECTURE.md` §9.6).
//!
//! - A case with an `original` embeds that script: the Run block ends with the script after its
//!   `#!` line, byte for byte, and run as the runner starts a `bash` block, with no positional
//!   arguments and the inputs only as `OC_` variables, it prints what the original prints when
//!   given `arguments` and `environment`. The Bash comes from `overcoil_fixtures::bash::locate`;
//!   without one, that half prints `SKIPPED` and its reason.
//! - A case with a `command_line` calls the script where it stands: the `argv` block expands to
//!   that command line. Nothing runs.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use overcoil_engine::bash;
use overcoil_engine::bind::{self, Value};
use overcoil_engine::{argv, environment};
use overcoil_fixtures::bash::{Located, locate_or_skip};
use overcoil_fixtures::{Case, Manifest, check_cases};
use overcoil_format::{Creation, Runner, parse_creation};
use serde_json::Value as Json;

/// The ID each command is judged with, as the file adoption would write.
const ID: &str = "0d6f4c8e-3b1a-4e7d-9a52-7c1e8b4f2a90";

/// A scratch directory removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-engine-adoption-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn member<'a>(case: &'a Case, name: &str) -> Result<&'a Json, String> {
    case.member(name).ok_or_else(|| format!("no {name}"))
}

fn strings(value: &Json) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or("not an array")?
        .iter()
        .map(|item| item.as_str().map(str::to_owned).ok_or("not a string"))
        .collect::<Result<_, _>>()
        .map_err(str::to_owned)
}

fn string_map(value: &Json) -> Result<BTreeMap<String, String>, String> {
    value
        .as_object()
        .ok_or("not an object")?
        .iter()
        .map(|(key, item)| {
            item.as_str()
                .map(|text| (key.clone(), text.to_owned()))
                .ok_or_else(|| format!("{key} is not a string"))
        })
        .collect()
}

/// The case's `inputs` as the typed values a requester supplies.
fn supplied(case: &Case) -> Result<BTreeMap<String, Value>, String> {
    member(case, "inputs")?
        .as_object()
        .ok_or("inputs is not an object")?
        .iter()
        .map(|(name, value)| {
            let typed = match value {
                Json::String(text) => Value::Text(text.clone()),
                Json::Bool(flag) => Value::Boolean(*flag),
                Json::Number(number) => {
                    Value::Integer(number.as_i64().ok_or("an input is not an integer")?)
                }
                _ => return Err(format!("input {name} has no parameter type")),
            };
            Ok((name.clone(), typed))
        })
        .collect()
}

/// Runs `bash --noprofile --norc` with `args` after the flags, in `dir`, with exactly `env` plus
/// the system `PATH`, and returns its standard output, or why it failed.
fn run_bash(
    bash: &Located,
    dir: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
) -> Result<String, String> {
    let output = Command::new(&bash.path)
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", environment::SYSTEM_PATH.join(":"))
        .envs(env)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

#[test]
fn an_adopted_script_gets_what_the_person_used_to_pass_it() {
    let manifest = Manifest::load("format", "adoption").unwrap();
    let bash = locate_or_skip("an_adopted_script_gets_what_the_person_used_to_pass_it");
    check_cases(&manifest, |case| {
        let content = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let Creation::Parsed { parsed, .. } = parse_creation(&content, ID) else {
            return Err("the command already has an id, so it can't be adopted".to_owned());
        };
        let command = parsed
            .command
            .as_ref()
            .ok_or_else(|| format!("the command is invalid: {:?}", parsed.diagnostics))?;
        let bound = bind::bind(
            command.frontmatter.params.as_deref().unwrap_or_default(),
            &supplied(case)?,
        )
        .map_err(|e| e.to_string())?;

        if let Some(command_line) = case.member("command_line") {
            if command.run.runner != Runner::Argv {
                return Err("a called script is an argv block".to_owned());
            }
            let expanded = argv::arguments(&command.run.argv, &bound).map_err(|e| e.to_string())?;
            let mut found = vec![expanded.program];
            found.extend(expanded.args);
            let expected = strings(command_line)?;
            return if found == expected {
                Ok(())
            } else {
                Err(format!("expands to {found:?}, expected {expected:?}"))
            };
        }

        if command.run.runner != Runner::Bash {
            return Err("an embedded script is a bash block".to_owned());
        }
        let original = manifest
            .input_bytes(member(case, "original")?)
            .map_err(|e| e.to_string())?;
        let original = String::from_utf8(original).map_err(|e| e.to_string())?;
        let (shebang, body) = original
            .split_once('\n')
            .ok_or("the original is one line")?;
        if !shebang.starts_with("#!") {
            return Err("the original has no #! line".to_owned());
        }
        if !command.run.source.ends_with(body) {
            return Err("the Run block doesn't end with the original's body".to_owned());
        }

        let Some(bash) = bash.as_ref() else {
            return Ok(());
        };
        let scratch = Scratch::new(&case.name).map_err(|e| e.to_string())?;
        let original_path = scratch.0.join("original.sh");
        fs::write(&original_path, &original).map_err(|e| e.to_string())?;
        let mut original_args: Vec<String> =
            bash::FLAGS.iter().map(|flag| (*flag).to_owned()).collect();
        original_args.push(original_path.to_string_lossy().into_owned());
        original_args.extend(strings(member(case, "arguments")?)?);
        let before = run_bash(
            bash,
            &scratch.0,
            &original_args,
            &string_map(member(case, "environment")?)?,
        )
        .map_err(|e| format!("the original: {e}"))?;

        let script = scratch.0.join("script.bash");
        bash::write_script(&script, &command.run.source).map_err(|e| e.to_string())?;
        let bindings: BTreeMap<String, String> = bound
            .iter()
            .map(|(name, input)| (bind::binding_name(name), input.value.string_form()))
            .collect();
        let args = bash::arguments(&script).map_err(|e| e.to_string())?;
        let after = run_bash(bash, &scratch.0, &args, &bindings)
            .map_err(|e| format!("the adopted command: {e}"))?;

        let expected = member(case, "stdout")?
            .as_str()
            .ok_or("stdout is not a string")?;
        if before != expected {
            return Err(format!(
                "the original printed {before:?}, expected {expected:?}"
            ));
        }
        if after != before {
            return Err(format!(
                "the adopted command printed {after:?}, the original {before:?}"
            ));
        }
        Ok(())
    })
    .unwrap();
}
