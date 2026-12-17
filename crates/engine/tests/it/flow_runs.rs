//! What a run of a version 2 command receives and reports beside its result file, against
//! `spec/results/fixtures/`: the version 2 bindings and a `json` parameter's file
//! (`bindings-2.json`), a service's readiness across its checks (`readiness.json`), and the
//! `dry_run` a verification binds (`example-2.json`, the cases about `effects`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use overcoil_engine::bind::Bound;
use overcoil_engine::environment::{
    self, Baseline, Grants, LoginUser, Placement, RunBindings, Version2Bindings,
};
use overcoil_engine::inputs;
use overcoil_engine::ready::{READY_FILE, Readiness};
use overcoil_engine::redact::Redaction;
use overcoil_engine::result;
use overcoil_engine::scratch;
use overcoil_engine::verify;
use overcoil_fixtures::{Case, Manifest, check_cases};
use overcoil_format::v2::{Command, Kind, Parameter};
use overcoil_format::{Document, parse_document};
use serde_json::{Value, json};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A private scratch directory, removed on drop.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("overcoil-flow-runs-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A version 2 command file a manifest gives in an input form, parsed with no error.
    pub fn command(manifest: &Manifest, input: &Value) -> Command {
        let bytes = manifest.input_bytes(input).unwrap();
        match parse_document(&bytes).document {
            Some(Document::V2(command)) => *command,
            other => panic!("{input} isn't a valid version 2 command: {other:?}"),
        }
    }

    pub fn json_input(case: &Case) -> Result<&Value, String> {
        case.input()
            .and_then(|input| input.get("json"))
            .ok_or_else(|| "no json input".to_owned())
    }

    /// Every regular file under `dir`, by its path relative to `dir`, with its bytes as text.
    pub fn files_under(dir: &Path) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(next) = pending.pop() {
            for entry in fs::read_dir(&next).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    pending.push(path);
                } else {
                    let relative = path.strip_prefix(dir).unwrap().to_str().unwrap().to_owned();
                    found.insert(relative, fs::read_to_string(&path).unwrap());
                }
            }
        }
        found
    }
}

use helpers::{Scratch, command, files_under, json_input};

/// `bindings-2.json`: each kind of run receives exactly the version 2 bindings the case names,
/// through the environment a run is built with, and a `json` parameter's file holds the value's
/// string form. The manifest's placeholders stand for the support directory and the run IDs.
#[test]
fn version_2_bindings_follow_the_kind_of_run() {
    let manifest = Manifest::load("results", "bindings-2").unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let expected = case.expected().ok_or("no expected")?;
        let scratch = Scratch::new(&case.name);
        let support = scratch.0.as_path();
        let run_dir = support.join("runs").join("<run>");
        fs::create_dir_all(&run_dir).map_err(|e| e.to_string())?;
        let values: BTreeMap<String, Value> = input["json_params"]
            .as_object()
            .ok_or("no json_params")?
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let declared: Vec<Parameter> = values
            .keys()
            .map(|name| {
                serde_json::from_value(
                    json!({"name": name, "type": "json", "schema": {"type": "object"}}),
                )
            })
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let written = inputs::write(&run_dir, &declared, &values).map_err(|e| e.to_string())?;
        let flow_dir = scratch::folder(support, "<root>").ok_or("no flow folder")?;
        let placement = match input["run"].as_str().ok_or("no run kind")? {
            "alone" | "taken_offer" => Placement::Alone,
            "step" | "sub_flow_step" => Placement::Step {
                parent: "<parent>",
                flow_dir: &flow_dir,
            },
            "service" => Placement::Service {
                parent: "<parent>",
                flow_dir: &flow_dir,
            },
            "detached" => Placement::Detached { parent: "<parent>" },
            other => return Err(format!("unknown run kind {other}")),
        };
        let bindings = RunBindings {
            run_id: "<run>".to_owned(),
            result: run_dir.join("result.json"),
            artifact_dir: run_dir.join("artifacts"),
            state_dir: support.join("state").join("command"),
            verify: None,
            version_2: Version2Bindings::of(&run_dir, placement, written),
        };
        let user = LoginUser {
            home: PathBuf::from("/Users/testuser"),
            name: "testuser".to_owned(),
        };
        let env = environment::build(
            &Baseline {
                user: &user,
                tmpdir: &run_dir.join("tmp"),
                bash_dir: None,
                bindings: &bindings,
            },
            &Grants::none(),
            &BTreeMap::new(),
            &Bound::new(),
        )
        .map_err(|e| e.to_string())?;
        let support_text = support.to_str().ok_or("support isn't UTF-8")?;
        let mut stated = BTreeSet::new();
        for (name, value) in expected["bindings"].as_object().ok_or("no bindings")? {
            stated.insert(name.clone());
            let got = env
                .get(name)
                .map(|value| value.replacen(support_text, "<support>", 1));
            if json!(got) != *value {
                return Err(format!("{name} is {got:?}, not {value}"));
            }
        }
        // No other `OC_` name than every run's own four and those the case states.
        for name in env.keys().filter(|name| name.starts_with("OC_")) {
            let own = ["OC_RUN_ID", "OC_RESULT", "OC_ARTIFACT_DIR", "OC_STATE_DIR"];
            if !own.contains(&name.as_str()) && !stated.contains(name) {
                return Err(format!("{name} isn't a binding this run receives"));
            }
        }
        let files = files_under(&run_dir);
        let want: BTreeMap<String, String> = expected["files"]
            .as_object()
            .ok_or("no files")?
            .iter()
            .map(|(path, text)| (path.clone(), text.as_str().unwrap_or_default().to_owned()))
            .collect();
        if files != want {
            return Err(format!("files {files:?} != {want:?}"));
        }
        if let Some(dir) = &bindings.version_2.inputs {
            let mode = |path: &Path| fs::metadata(path).map(|m| m.permissions().mode() & 0o777);
            if mode(&dir.dir).map_err(|e| e.to_string())? != 0o700 {
                return Err("the input directory isn't private".to_owned());
            }
            for path in dir.files.values() {
                if mode(path).map_err(|e| e.to_string())? != 0o600 {
                    return Err(format!("{} isn't private", path.display()));
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

/// `readiness.json`: each case's checks, in order, against `serve-site`'s `ready`, after
/// redaction of the case's known values: the readiness value, the check that found it, and the
/// diagnostic a service that never became ready carries.
#[test]
fn readiness_follows_the_checks() {
    let manifest = Manifest::load("results", "readiness").unwrap();
    let service = command(&manifest, &manifest.document["service"]);
    let ready = service.frontmatter.ready.clone().unwrap();
    check_cases(&manifest, |case| {
        let input = json_input(case)?;
        let known: Vec<&str> = input["known"]
            .as_array()
            .ok_or("no known values")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let redaction = Redaction::new(known.iter().copied());
        let mut readiness = Readiness::new();
        for check in input["checks"].as_array().ok_or("no checks")? {
            readiness.observe(check.as_str().map(str::as_bytes), &redaction, &ready);
        }
        let expected = case.expected().ok_or("no expected")?;
        if json!(readiness.value()) != expected["ready"] {
            return Err(format!("ready {:?}", readiness.value()));
        }
        if json!(readiness.found_at()) != expected["at_check"] {
            return Err(format!("found at {:?}", readiness.found_at()));
        }
        let diagnostics: Vec<Value> = readiness
            .diagnostic()
            .into_iter()
            .map(|d| json!({"code": d.code.as_str(), "severity": d.severity.as_str(), "field": d.field}))
            .collect();
        if Value::Array(diagnostics) != expected["diagnostics"] {
            return Err(format!("diagnostic {:?}", readiness.diagnostic()));
        }
        if known
            .iter()
            .any(|value| format!("{readiness:?}").contains(value))
        {
            return Err("a known value reached the readiness".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

/// The readiness path is read as a result path is: a regular file counts, and a link at the
/// path is nothing, so a service can't point the runtime at another file.
#[test]
fn readiness_reads_only_a_regular_file_at_its_path() {
    let manifest = Manifest::load("results", "readiness").unwrap();
    let service = command(&manifest, &manifest.document["service"]);
    let ready = service.frontmatter.ready.clone().unwrap();
    let scratch = Scratch::new("ready-file");
    let elsewhere = scratch.0.join("elsewhere.json");
    fs::write(&elsewhere, br#"{"port":5181}"#).unwrap();
    let path = scratch.0.join(READY_FILE);
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    let mut readiness = Readiness::new();
    let found = result::read_file(&path);
    assert_eq!(found, None);
    readiness.observe(found.as_deref(), &Redaction::none(), &ready);
    assert_eq!(readiness.value(), None);
    fs::remove_file(&path).unwrap();
    fs::write(&path, br#"{"port":5182}"#).unwrap();
    let found = result::read_file(&path);
    assert_eq!(
        readiness.observe(found.as_deref(), &Redaction::none(), &ready),
        Some(&json!({"port": 5182}))
    );
}

/// `example-2.json`: the cases for commands that run a process whose only possible diagnostic
/// is `verification_has_effects` decide what a verification binds `dry_run` to: a refusal at
/// the case's field, or binding `true` exactly when the command declares `dry_run`.
#[test]
fn verification_binds_dry_run_or_refuses_external_effects() {
    let manifest = Manifest::load("results", "example-2").unwrap();
    let catalogue: BTreeMap<String, Command> = manifest.document["catalogue"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| command(&manifest, file))
        .map(|command| (command.frontmatter.name.clone(), command))
        .collect();
    let mut decided = 0;
    let mut refused = 0;
    check_cases(&manifest, |case| {
        let command = case
            .member("command")
            .and_then(Value::as_str)
            .and_then(|name| catalogue.get(name))
            .ok_or("no command")?;
        let expected = case.expected().ok_or("no expected")?;
        let diagnostics = expected["diagnostics"].as_array().ok_or("no diagnostics")?;
        let effects_only = diagnostics
            .iter()
            .all(|d| d["code"] == "verification_has_effects");
        if command.kind == Kind::Flow || !effects_only {
            return Ok(());
        }
        decided += 1;
        let written: Value = serde_json::from_slice(
            &manifest
                .input_bytes(case.input().ok_or("no input")?)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let params = command.frontmatter.params.clone().unwrap_or_default();
        let declares = params.iter().any(|param| param.name() == verify::DRY_RUN);
        match (
            verify::dry_run(
                command.frontmatter.effects,
                &params,
                written["params"].get(verify::DRY_RUN),
            ),
            diagnostics.as_slice(),
        ) {
            (Ok(binds), []) if binds == declares => Ok(()),
            (Err(got), [want])
                if json!(got.field) == want["field"] && want["severity"] == "error" =>
            {
                refused += 1;
                Ok(())
            }
            (got, _) => Err(format!("{got:?} != {diagnostics:?}")),
        }
    })
    .unwrap();
    assert!(
        decided >= 3 && refused >= 2,
        "{decided} decided, {refused} refused"
    );
}
